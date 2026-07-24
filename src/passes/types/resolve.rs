//! Resolve — narrowing the captured graph into published types.
//!
//! Capture records structure; resolve decides what it means. This is where all
//! policy lives, and it is deliberately separable from the walk: the graph can
//! be re-interpreted by swapping this pass without re-walking the AST.
//!
//! **Correctness never depends on resolve.** Every node starts wide and narrows
//! only as evidence accumulates; whatever stays wide falls back to the dynamic
//! runtime path, which is the always-sound floor. Resolve only lets codegen
//! SKIP work it can prove unnecessary — it never makes a program work that
//! would not have worked without it.
//!
//! FIRST SLICE: monomorphic concrete records. An export whose value is a record
//! literal with statically-known fields, each of a known scalar type, narrows to
//! a concrete record type. Everything else — functions, generics, open rows,
//! unions, unresolved sizes, imports — stays WIDE and publishes nothing. That is
//! not a gap to apologise for; it is the gradual-narrowing model working, and
//! the format grows case by case rather than being designed up front.

use std::collections::HashMap;

use crate::passes::scopes::Visibility;
use super::ir::*;

/// A resolved type, in the subset the interface can currently spell.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Type {
  Scalar(ScalarKind),
  /// A record with a statically-known field set, each field resolved.
  Rec(Vec<(String, Type)>),
  /// Several alternatives, none of which subsumes the others — the value is
  /// one of them, and which one is not statically known.
  ///
  /// This is where capture's no-join rule pays off. Capture records every
  /// alternative separately (two match arms, several call sites) precisely so
  /// this decision can be made here rather than being pre-empted by a meet.
  /// Widening to a common prefix would throw away everything the arms disagree
  /// on; falling back to dynamic would give up on a type that is perfectly
  /// expressible. A union loses nothing.
  Union(Vec<Type>),
  /// Not narrowed. Falls back to the dynamic path; publishes nothing.
  Wide,
}

/// What resolve produces: a type and visibility per exported name, in source
/// order.
pub struct ResolveResult {
  pub exports: Vec<(String, Type, Visibility)>,
}

pub fn resolve(graph: &CaptureResult) -> ResolveResult {
  let r = Resolver { graph, shapes: index_shapes(graph) };
  ResolveResult {
    exports: graph
      .exports
      .iter()
      .map(|(name, node, vis)| (name.clone(), r.type_of(*node, 0), *vis))
      .collect(),
  }
}

/// Every shape alternative per node, in capture order.
///
/// A node may carry several: two match arms constructing different shapes, or
/// several call sites. They are kept apart here for the same reason capture
/// kept them apart — the decision of what several alternatives MEAN belongs to
/// `type_of`, which unions them.
fn index_shapes(graph: &CaptureResult) -> HashMap<String, Vec<&Shape>> {
  let mut out: HashMap<String, Vec<&Shape>> = HashMap::new();
  for (n, alt) in &graph.shapes {
    out.entry(key(*n)).or_default().push(&alt.shape);
  }
  out
}

struct Resolver<'a> {
  graph: &'a CaptureResult,
  shapes: HashMap<String, Vec<&'a Shape>>,
}

/// Depth cap: a self-referential record would otherwise recurse forever. Real
/// recursive types need SCC detection (a later slice); until then, bail wide.
const MAX_DEPTH: u32 = 16;

impl Resolver<'_> {
  fn type_of(&self, node: NodeRef, depth: u32) -> Type {
    if depth > MAX_DEPTH {
      return Type::Wide;
    }

    // A name carries no shape of its own — it is a hub. Follow what flows into
    // it: one source means the value is unambiguous, several (the arms of a
    // match, say) mean it is one of them, which is a union.
    let inflows = self.inflows(node);
    if !inflows.is_empty() {
      let ts: Vec<Type> = inflows.iter().map(|&s| self.type_of(s, depth + 1)).collect();
      return union_of(ts);
    }

    // A node carved out of another resolves by narrowing the SOURCE and
    // applying the slice. This is where a symbolic remainder finally pins:
    // `rest = r minus {a}` is unresolvable while `r` is open, but the moment
    // `r` is a closed record the subtraction is just arithmetic on its fields.
    if let Some((src, slice)) = self.sole_slice(node) {
      return self.slice_type(src, slice, depth);
    }

    let Some(shapes) = self.shapes.get(&key(node)) else {
      return Type::Wide;
    };
    let ts: Vec<Type> = shapes
      .iter()
      .map(|s| match s {
        Shape::Scalar(k) => Type::Scalar(*k),
        Shape::Rec(keys) => self.rec_type(node, keys, depth),
        // Seqs, fns: not in this slice.
        _ => Type::Wide,
      })
      .collect();
    union_of(ts)
  }

  /// Every node flowing into `node`.
  fn inflows(&self, node: NodeRef) -> Vec<NodeRef> {
    self
      .graph
      .edges
      .iter()
      .filter(|e| e.to == node && matches!(e.kind, EdgeKind::Flow))
      .map(|e| e.from)
      .collect()
  }

  /// The single slice edge carving `node` out of a source, if there is one.
  fn sole_slice(&self, node: NodeRef) -> Option<(NodeRef, &Slice)> {
    let mut found = None;
    for e in &self.graph.edges {
      if e.to == node
        && let EdgeKind::Slice(s) = &e.kind
      {
        if found.is_some() {
          return None; // carved more than one way — ambiguous, decline
        }
        found = Some((e.from, s));
      }
    }
    found
  }

  /// Narrow a slice of an already-narrowed source.
  ///
  /// Only meaningful once the source is a CLOSED record: selecting from or
  /// subtracting from an open row cannot say what is left. Positional slices
  /// need seq types, which are a later slice.
  fn slice_type(&self, src: NodeRef, slice: &Slice, depth: u32) -> Type {
    let Type::Rec(fields) = self.type_of(src, depth + 1) else {
      return Type::Wide;
    };
    match slice {
      Slice::Select(Keys::Names(ns)) => {
        // A single-name select yields the FIELD's type, not a record: `r.a` is
        // an int, not `{a: int}`.
        if ns.len() == 1 {
          return fields
            .iter()
            .find(|(n, _)| n == &ns[0])
            .map(|(_, t)| t.clone())
            .unwrap_or(Type::Wide);
        }
        let kept: Vec<_> = fields.into_iter().filter(|(n, _)| ns.contains(n)).collect();
        if kept.len() == ns.len() { Type::Rec(kept) } else { Type::Wide }
      }
      Slice::Minus(Keys::Names(ns)) => {
        Type::Rec(fields.into_iter().filter(|(n, _)| !ns.contains(n)).collect())
      }
      // Positional slices need seq types.
      Slice::Select(Keys::Indices(_)) | Slice::Minus(Keys::Indices(_)) => Type::Wide,
    }
  }

  /// A record narrows only when its key set is statically CLOSED and every
  /// field resolves. An open tail (`{a} + ..`, from a partial destructure or a
  /// computed key) or a symbolic term (`keys(r)`, from a spread of something
  /// unpinned) means the field set is not known here, so the whole record
  /// stays wide.
  fn rec_type(&self, node: NodeRef, keys: &KeyExpr, depth: u32) -> Type {
    let values = self.field_values(node);
    let mut fields: Vec<(String, Type)> = Vec::new();

    // Terms are applied IN SOURCE ORDER, because order is update precedence:
    // a later term overwrites an earlier one's field rather than adding a
    // second. `{..foo, b: 3}` where foo has `b` leaves the key set untouched
    // and only changes b's value — invisible to the type unless the type
    // differs.
    for term in &keys.terms {
      match term {
        KeyTerm::Known(ns) => {
          for n in ns {
            let Some(&v) = values.get(n) else { return Type::Wide };
            let t = self.type_of(v, depth + 1);
            if t == Type::Wide {
              return Type::Wide;
            }
            upsert(&mut fields, n.clone(), t);
          }
        }
        // A spread of an already-narrowed source is FLATTENED into this type.
        // The interface publishes what a value IS, not how it was built, so a
        // derivation that can be evaluated is evaluated. (An inheritance view
        // is derivable later from field-set containment; it does not need to
        // be recorded here.)
        KeyTerm::KeysOf(src) => {
          let Type::Rec(src_fields) = self.type_of(*src, depth + 1) else {
            return Type::Wide;
          };
          for (n, t) in src_fields {
            upsert(&mut fields, n, t);
          }
        }
        // Genuinely open: a computed key or a partial destructure's tail. No
        // amount of resolving the source closes it.
        KeyTerm::Open => return Type::Wide,
      }
    }
    Type::Rec(fields)
  }

  /// Field name -> the node supplying it, from this record's inbound `Field`
  /// edges.
  fn field_values(&self, node: NodeRef) -> HashMap<String, NodeRef> {
    let mut out = HashMap::new();
    for e in &self.graph.edges {
      if e.to == node
        && let EdgeKind::Field(name) = &e.kind
      {
        out.insert(name.clone(), e.from);
      }
    }
    out
  }
}

fn key(n: NodeRef) -> String {
  format!("{n:?}")
}

/// Set a field, replacing an existing one of the same name IN PLACE.
///
/// Position matters: a field's slot is where it was first introduced, so
/// updating it via a later spread does not move it to the end. `{..foo, b: 3}`
/// keeps b where foo had it, which is what makes the result structurally
/// identical to foo rather than a reordered twin.
fn upsert(fields: &mut Vec<(String, Type)>, name: String, t: Type) {
  if let Some(slot) = fields.iter_mut().find(|(n, _)| n == &name) {
    slot.1 = t;
  } else {
    fields.push((name, t));
  }
}

/// Combine alternatives into one type.
///
/// Duplicates collapse — structural identity again, so two arms yielding the
/// same type are one alternative, not two. If ANY alternative is wide the whole
/// thing is: a union is only as known as its least-known member, and claiming
/// `A | B` when one side is unknown would assert the value cannot be anything
/// else.
fn union_of(mut ts: Vec<Type>) -> Type {
  if ts.iter().any(|t| t == &Type::Wide) {
    return Type::Wide;
  }
  ts.dedup();
  let mut uniq: Vec<Type> = Vec::with_capacity(ts.len());
  for t in ts {
    if !uniq.contains(&t) {
      uniq.push(t);
    }
  }
  match uniq.len() {
    0 => Type::Wide,
    1 => uniq.pop().unwrap(),
    _ => Type::Union(uniq),
  }
}
