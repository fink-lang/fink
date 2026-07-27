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
  /// A tuple: a positional value of statically-KNOWN size, each position
  /// resolved. Size (not homogeneity) is what makes a `[...]` a tuple -- an
  /// all-int `[1, 2, 3]` is a 3-tuple. An unbounded `[...]` is a list, not a
  /// tuple.
  Tuple(Vec<Type>),
  /// A function: its single positional argument `args` (a tuple when the
  /// param list is fixed, a list when variadic) and its result. The surface
  /// param list is the destructuring pattern of `args`, so the fn's shape is
  /// just `args`'s positional type and the result's type.
  Fn { args: Box<Type>, result: Box<Type> },
  /// A type VARIABLE: an unknown type that is nonetheless TRACKED, so the same
  /// variable appearing twice means "the same type". Distinct from `Wide`,
  /// which is untracked (inference gave up). Identity is `(origin node, slot)`
  /// -- e.g. a fn's node with slot `0..arity` for params and `arity` for the
  /// result -- so two params yield two variables. A later narrowing that links
  /// a result to a param will hand back that PARAM's identity, collapsing them
  /// to one variable. Published as `·T_N = type _`.
  Var(NodeRef, u32),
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
  /// A userland `type:` DECLARATION -- its own type, not an inferred shape.
  /// It publishes verbatim under its own name and never merges with a
  /// structural twin, which is what makes it nominal: two declarations with
  /// identical fields are still two types.
  ///
  /// The name is what a USE site is spelled by: a value constructed as
  /// `Foo{..}` publishes as `Foo`, not as its structure. The structure is
  /// written once, at the declaration's own binding.
  ///
  /// `params` are the generic parameters the declaration binds, in source
  /// order -- empty for a plain declaration. A declaration WITH params is a
  /// type CONSTRUCTOR rather than a type: `Box` alone names a function from
  /// types to types, and only `Box int` names a type.
  Decl(String, Vec<String>, Box<Type>),
  /// A generic PARAMETER, standing for the type supplied when its declaration
  /// is applied. It is a name bound in the declaration's own scope, exactly
  /// like a fn's param, so it travels as written -- there is nothing to mint
  /// an identity against and nothing for it to collide with.
  Param(String),
  /// A generic declaration APPLIED to arguments -- `Box int`. This is what
  /// names a type, where the bare declaration named only a constructor.
  ///
  /// The arguments are kept rather than substituted into the body: the
  /// interface says what a value IS, and `Box int` is what it is. Printing the
  /// substituted structure instead would render nominal types structurally,
  /// which is the thing declarations exist to avoid.
  ///
  /// `Reach` says which side of the type/value line the reference falls on,
  /// for the same reason a qualified case carries one: applying the
  /// CONSTRUCTOR names a type (`BoxInt = Box int` -- an alias), while applying
  /// that type constructs a value of it (`BoxInt{v: 1}` -- a guard). Both
  /// spell `Box int`; only the relation differs.
  Applied(Box<Type>, Vec<Type>, Reach),
  /// One case of an `enum:` -- a minted nominal type, named under the enum's
  /// namespace, carrying the structure of its payload. A nullary case has no
  /// payload to carry: it is a singleton, and the type IS its value.
  ///
  /// The name is unqualified: the enum it belongs to is known from where the
  /// case appears (inside its own declaration's block) or supplied by the
  /// access that reached it (`Opt.Some`). Members do not leak into lexical
  /// scope, so a case is never spelled bare outside its declaration -- two
  /// enums may each mint a `Some`, and only the qualifier tells them apart.
  Case(String, Option<Box<Type>>),
  /// A case reached from OUTSIDE its declaration, carrying the enum name that
  /// qualifies it. `Opt.Some` is how such a case is spelled, and the only way
  /// it can be: bare `Some` names nothing in lexical scope.
  ///
  /// `Reach` says which side of the type/value line the reference falls on.
  /// Both spell `Opt.Some`; only the relation differs, and conflating them is
  /// what made a constructor and an instance read identically.
  Qualified(String, Box<Type>, Reach),
  /// Not narrowed. Falls back to the dynamic path; publishes nothing.
  Wide,
}

/// Whether a reference names a TYPE or a value OF that type. Reaching into a
/// namespace (`{Some} = Opt`) names the case type itself, so the binding is an
/// alias; constructing one (`Opt.Some 1`) yields a value of it, so the binding
/// is guarded.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reach {
  /// The reference IS the type -- reached by naming it.
  Type,
  /// The reference is a value of the type -- reached by constructing one.
  Value,
}

/// What resolve produces: a type and visibility per exported name, in source
/// order.
pub struct ResolveResult {
  pub exports: Vec<(String, Type, Visibility)>,
}

pub fn resolve(graph: &CaptureResult) -> ResolveResult {
  let r = Resolver { graph, shapes: index_shapes(graph), decl_names: decl_names(graph) };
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

/// The name each declared type is bound to. A declaration's identity IS its
/// name, so a use site can be spelled by it. The map is built from the exports
/// because that is where a node's name lives -- but an export names the
/// BINDING, which the declaration flows into, so each is followed back to the
/// declaration it carries.
///
/// A name bound to an APPLIED generic (`BoxInt = Box int`) is recorded the same
/// way. The application is not a declaration -- it mints nothing -- but the
/// name still names a type, and once the interface has declared that name, a
/// use site should be spelled by it rather than by re-applying the constructor.
///
/// Only a name bound to the application ITSELF counts. A name bound to a
/// CONSTRUCTION whose head is an application is a value, not a type, and the
/// walk never reaches the application: it follows flow edges, and a
/// construction reaches its head through a GUARD.
fn decl_names(graph: &CaptureResult) -> HashMap<String, String> {
  let mut out = HashMap::new();
  for (name, node, _) in &graph.exports {
    let mut at = *node;
    loop {
      if graph.declared.iter().any(|(n, _)| *n == at) {
        out.insert(key(at), name.clone());
        break;
      }
      // An application site: the name binds the applied type, so it names it.
      // Recorded, but the walk continues -- the site also flows from the
      // declaration, which needs its own name.
      if graph.edges.iter().any(|e| e.to == at && matches!(e.kind, EdgeKind::Arg(_))) {
        out.insert(key(at), name.clone());
      }
      let ins: Vec<NodeRef> = graph
        .edges
        .iter()
        .filter(|e| e.to == at && matches!(e.kind, EdgeKind::Flow))
        .map(|e| e.from)
        .collect();
      match ins[..] {
        [sole] => at = sole,
        _ => break,
      }
    }
  }
  out
}

struct Resolver<'a> {
  graph: &'a CaptureResult,
  shapes: HashMap<String, Vec<&'a Shape>>,
  decl_names: HashMap<String, String>,
}

/// Depth cap: a self-referential record would otherwise recurse forever. Real
/// recursive types need SCC detection (a later slice); until then, bail wide.
const MAX_DEPTH: u32 = 16;

impl Resolver<'_> {
  fn type_of(&self, node: NodeRef, depth: u32) -> Type {
    if depth > MAX_DEPTH {
      return Type::Wide;
    }

    // A `type:` / `union:` declaration is its own type: resolve its structure,
    // but mark it declared so the interface lists it verbatim under its own
    // name rather than hoisting it into the anonymous structural pool. A
    // `type:` carries its structure as a shape; a `union:` carries it as
    // inflows, one per member -- so the declaration resolves through the same
    // path any other node does.
    if let Some(params) = self.declared_params(node) {
      let params = params.to_vec();
      let inner = self.structure_of(node, depth);
      let name = self.decl_names.get(&key(node)).cloned().unwrap_or_default();
      return Type::Decl(name, params, Box::new(inner));
    }

    // A value guarded by a declared type IS that type. `Foo{a: 1}` constructs a
    // `Foo` nominally: the fields are checked against the declaration, but the
    // value's identity comes from the declaration, not from its structure --
    // which is exactly what keeps it distinct from a structural twin.
    if let Some(g) = self.guard(node) {
      // Applying an ALREADY-APPLIED generic constructs a value of it:
      // `BoxInt{v: 1}` where `BoxInt = Box int`. The head is not a declaration
      // node -- it is a name bound to an applied one -- so it is recognised by
      // what it resolves TO, the same way a qualified case constructor is. A
      // named application wears the alias's declaration, and the value is of
      // THAT name, so the wrapper is kept and only its reach flips.
      match self.type_of(g, depth + 1) {
        Type::Applied(head, args, _) => return Type::Applied(head, args, Reach::Value),
        Type::Decl(name, params, inner)
          if params.is_empty() && matches!(*inner, Type::Applied(..)) =>
        {
          let Type::Applied(head, args, _) = *inner else { unreachable!() };
          let applied = Type::Applied(head, args, Reach::Value);
          return Type::Decl(name, Vec::new(), Box::new(applied));
        }
        _ => {}
      }

      if let Some(d) = self.declaration_behind(g) {
        let decl = self.type_of(d, depth + 1);
        // A GENERIC declaration is a type constructor, so naming it is not yet
        // naming a type -- applying it is. The arguments at this site are what
        // supply its params, and they are read off the site's own arg edges:
        // the application is an ordinary call whose head happens to be a
        // declaration, which is why nothing beyond reading the args is needed.
        //
        // Applying the CONSTRUCTOR names a type; it does not produce a value
        // of one -- which is why this reaches as a Type and `BoxInt = Box int`
        // publishes as an alias rather than a guard.
        if let Type::Decl(_, params, _) = &decl
          && !params.is_empty()
        {
          let args = self.args(node, depth);
          if !args.is_empty() {
            let applied = Type::Applied(Box::new(decl), args, Reach::Type);
            // When the application is BOUND to a name, that name is what the
            // interface declares it as, so a use site spells it by the name
            // rather than re-applying the constructor. Wrapping it in a
            // declaration is how any other nominal type says the same thing --
            // the applied form stays inside as the structure the alias names.
            return match self.decl_names.get(&key(node)) {
              Some(n) => Type::Decl(n.clone(), Vec::new(), Box::new(applied)),
              None => applied,
            };
          }
        }
        return decl;
      }
      // A case constructor is the same story one level in: `Opt.Some 1` is an
      // `Opt.Some`. The head is not a declaration node -- it is a case reached
      // through one -- so it is recognised by what it resolves TO. Applying it
      // produces a VALUE of the case, where naming it gave the type.
      if let Type::Qualified(e, c, _) = self.type_of(g, depth + 1)
        && matches!(*c, Type::Case(..))
      {
        return Type::Qualified(e, c, Reach::Value);
      }
    }

    self.structure_of(node, depth)
  }

  /// A node's type from its structure alone -- flow, slices, calls, shapes --
  /// with no regard for whether it is a declaration or what guards it. This is
  /// what a declaration wraps and what an ordinary node resolves to.
  fn structure_of(&self, node: NodeRef, depth: u32) -> Type {
    // An enum is the union of the cases it mints -- membership is subtyping,
    // so a value of the enum is a value of exactly one case. Each case keeps
    // its name, because that is its identity; the payload is its structure.
    let cases = self.cases(node);
    if !cases.is_empty() {
      let ts: Vec<Type> = cases
        .into_iter()
        .map(|(name, payload)| {
          // A nullary case has no payload node, so it carries no structure --
          // there is nothing to construct and the type is its own value.
          let p = match payload {
            Some(p) => Some(Box::new(self.type_of(p, depth + 1))),
            None => None,
          };
          Type::Case(name, p)
        })
        .collect();
      return union_of(ts);
    }

    // A name carries no shape of its own — it is a hub. Follow what flows into
    // it: one source means the value is unambiguous, several (the arms of a
    // match, or the members of a union declaration) mean it is one of them.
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

    // A call site's type is its callee's RESULT: `r = f 5` is whatever `f`
    // returns. Follow the `Callee` edge to the function, resolve it, and take
    // its result. (The arg-tuple the site constructs meets the callee's params
    // -- meet-over-callers -- but that narrows the PARAMS, a later slice; the
    // site's own type is the result.)
    if let Some(callee) = self.callee(node)
      && let Type::Fn { args, result } = self.type_of(callee, depth + 1)
    {
      // A call INSTANTIATES the callee: its params are variables, and this
      // site's arguments are what they stand for here. Substituting them is
      // the whole of what makes `r = f 42` an int rather than the variable the
      // signature published -- and the variable would be doubly wrong, since
      // it is bound inside the callee's own declaration and names nothing at
      // this site.
      //
      // Identical to applying a generic (`Box int`): a fn's params are its
      // type params, and a call supplies them.
      // A supplied type that did not narrow still SUBSTITUTES -- as a variable
      // belonging to this SITE. Leaving the callee's own variable in place
      // would publish a name scoped to the callee's declaration, and the two
      // are not the same unknown: the callee's param and whatever this caller
      // passed are different things that merely happen both to be unresolved.
      let supplied: Vec<Type> = self
        .arg_nodes(node)
        .into_iter()
        .map(|n| self.type_or_var(n, depth))
        .collect();
      let params = match args.as_ref() {
        Type::Tuple(ps) => ps.clone(),
        _ => Vec::new(),
      };
      return instantiate(&result, &params, &supplied);
    }

    self.shape_type(node, depth)
  }

  /// The type from `node`'s own shape alternatives, ignoring flow and slices.
  /// Several alternatives mean the value is one of them -- a union.
  ///
  /// A DEMAND is not an alternative to a supply. A destructure records what it
  /// needs onto the node it reads, which for a named source is the name's hub
  /// but for a literal is the literal's own node -- so `[a, ..rest] = [1,2,3]`
  /// leaves "exactly 3" and "at least 1" on one node. They do not disagree:
  /// the construction is the authority on what the value IS, and the demand is
  /// a lower bound that construction already satisfies. Unioning them would
  /// turn a known tuple into an unresolvable pair of alternatives.
  fn shape_type(&self, node: NodeRef, depth: u32) -> Type {
    let Some(shapes) = self.shapes.get(&key(node)) else {
      return Type::Wide;
    };
    let supplied: Vec<&&Shape> = shapes.iter().filter(|s| !is_demand(s)).collect();
    let shapes: Vec<&&Shape> =
      if supplied.is_empty() { shapes.iter().collect() } else { supplied };
    let ts: Vec<Type> = shapes
      .into_iter()
      .map(|s| match s {
        Shape::Scalar(k) => Type::Scalar(*k),
        Shape::Rec(keys) => self.rec_type(node, keys, depth),
        Shape::Seq(size) => self.tuple_type(node, size, depth),
        Shape::Fn { args, result } => self.fn_type(*args, *result, depth),
        // A param stands for itself: the name is the type, until the
        // declaration binding it is applied.
        Shape::Param(name) => Type::Param(name.clone()),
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

  /// The function called at `node` (a call site), from its `Callee` edge.
  fn callee(&self, node: NodeRef) -> Option<NodeRef> {
    self
      .graph
      .edges
      .iter()
      .find(|e| e.to == node && matches!(e.kind, EdgeKind::Callee))
      .map(|e| e.from)
  }

  /// The cases an enum node mints, in declaration order, each with its
  /// payload node. A nullary case's edge points at the case's own node, which
  /// carries no structure -- there is nothing to construct -- so it is
  /// reported as payload-less rather than as an empty one.
  fn cases(&self, node: NodeRef) -> Vec<(String, Option<NodeRef>)> {
    self
      .graph
      .edges
      .iter()
      .filter(|e| e.to == node)
      .filter_map(|e| match &e.kind {
        EdgeKind::Case(name) => {
          let payload = self.shapes.contains_key(&key(e.from)).then_some(e.from);
          Some((name.clone(), payload))
        }
        _ => None,
      })
      .collect()
  }

  /// The arguments supplied at the call site `node`, in position order, each
  /// resolved. A site with no arg edges yields none -- which is how a bare
  /// reference to a generic is told apart from an application of it.
  fn args(&self, node: NodeRef, depth: u32) -> Vec<Type> {
    self.arg_nodes(node).into_iter().map(|n| self.type_of(n, depth + 1)).collect()
  }

  /// The nodes supplying `node`'s arguments, in position order.
  fn arg_nodes(&self, node: NodeRef) -> Vec<NodeRef> {
    let mut args: Vec<(u32, NodeRef)> = self
      .graph
      .edges
      .iter()
      .filter(|e| e.to == node)
      .filter_map(|e| match e.kind {
        EdgeKind::Arg(i) => Some((i, e.from)),
        _ => None,
      })
      .collect();
    args.sort_by_key(|(i, _)| *i);
    args.into_iter().map(|(_, n)| n).collect()
  }

  /// The generic params `node` declares, if `node` is a declaration at all.
  /// An empty slice is a plain (non-generic) declaration; `None` means the
  /// node is not a declaration.
  fn declared_params(&self, node: NodeRef) -> Option<&[String]> {
    self
      .graph
      .declared
      .iter()
      .find(|(n, _)| *n == node)
      .map(|(_, ps)| ps.as_slice())
  }

  /// The declaration a guard head refers to, if any. The head is a NAME, so
  /// the declaration is found by following what flows into it; a head that is
  /// not a declared type (an ordinary fn, a builtin) yields nothing and the
  /// site resolves as the call it is.
  fn declaration_behind(&self, node: NodeRef) -> Option<NodeRef> {
    if self.declared_params(node).is_some() {
      return Some(node);
    }
    let inflows = self.inflows(node);
    if let [sole] = inflows[..] {
      return self.declaration_behind(sole);
    }
    None
  }

  /// The type guarding `node`, from its `Guard` edge -- the declared type a
  /// value is constructed as, or matched against.
  fn guard(&self, node: NodeRef) -> Option<NodeRef> {
    self
      .graph
      .edges
      .iter()
      .find(|e| e.to == node && matches!(e.kind, EdgeKind::Guard))
      .map(|e| e.from)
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
  /// Keyed slices (`Names`) narrow a CLOSED record; positional slices
  /// (`Indices`) narrow a KNOWN-SIZE tuple. Either way, an unpinned source
  /// (an open row, or a positional value whose size is still symbolic) cannot
  /// say what the slice leaves, so it stays wide.
  fn slice_type(&self, src: NodeRef, slice: &Slice, depth: u32) -> Type {
    // A slice sees a declared type's STRUCTURE, and what it carves out is
    // anonymous. A `Foo` minus a field is not a `Foo` -- there is no
    // declaration for the remainder to be, and inventing a nominal identity
    // for it would claim a type the user never declared. Nominal identity is
    // what construction confers and what slicing gives up; a select is the
    // same story one level down (`foo.a` is an int, not a `Foo`'s int).
    // A slice off a fn's ARGS node is a param being read in the body. The
    // params are tracked variables -- that is what the signature publishes --
    // so reading one has to yield the SAME variable, not a fresh nothing.
    // Otherwise a record built over params would render `_` where the
    // signature says `·T_1`, losing the link that says the field holds that
    // param.
    if self.is_args_node(src) {
      return apply_slice(self.positional_or_var(src, depth), slice);
    }

    let declared = self.type_of(src, depth + 1);

    // An enum is a NAMESPACE, not a structure: a keyed select reaches a CASE,
    // the way it reaches a module's export. That is why members do not leak
    // into lexical scope -- two enums may each mint a `Some`, and the
    // namespace is what tells them apart.
    if let Some(cases) = enum_cases(&declared) {
      if let Slice::Select(Keys::Names(ns)) = slice
        && let [name] = &ns[..]
        && let Some(case) = cases.iter().find(|c| case_name(c) == Some(name.as_str()))
      {
        // Reached from outside the declaration, so it carries the qualifier
        // that names it -- the enum is known here and nowhere downstream.
        // Reaching into the namespace NAMES the case type; it does not
        // produce a value of it.
        let Type::Decl(enum_name, _, _) = &declared else { return Type::Wide };
        return Type::Qualified(enum_name.clone(), Box::new(case.clone()), Reach::Type);
      }
      return Type::Wide;
    }

    // Slicing an APPLIED generic is where its arguments finally arrive. The
    // interface renders `Box int` without substituting -- what a value IS is
    // its name -- but a slice reads INTO the structure, and there the params
    // must be the types the application supplied: `{v} = BoxInt{v: 1}` gives
    // an int, not a `T`. Substitution happens at the point of use, so the
    // declaration keeps its own spelling and only what is carved out of it is
    // made concrete.
    let src_ty = match strip_decl(declared) {
      Type::Applied(head, args, _) => {
        let Type::Decl(_, params, inner) = *head else { return Type::Wide };
        substitute(&inner, &params, &args)
      }
      t => t,
    };
    apply_slice(src_ty, slice)
  }

  /// Whether `node` is a fn's ARGS node -- the single positional a param list
  /// destructures. Read off the `Fn` shapes, which is where capture names it.
  fn is_args_node(&self, node: NodeRef) -> bool {
    self
      .graph
      .shapes
      .iter()
      .any(|(_, alt)| matches!(alt.shape, Shape::Fn { args, .. } if args == node))
  }
}

/// Carve `src_ty` up per `slice`.
///
/// Keyed slices (`Names`) narrow a CLOSED record; positional slices
/// (`Indices`) narrow a KNOWN-SIZE tuple. Either way, a source that did not
/// pin cannot say what the slice leaves, so it stays wide.
fn apply_slice(src_ty: Type, slice: &Slice) -> Type {
  {
    match slice {
      // Keyed slices narrow only a closed record.
      Slice::Select(Keys::Names(ns)) => {
        let Type::Rec(fields) = src_ty else { return Type::Wide };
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
        let Type::Rec(fields) = src_ty else { return Type::Wide };
        Type::Rec(fields.into_iter().filter(|(n, _)| !ns.contains(n)).collect())
      }
      // Positional slices narrow only a known-size tuple.
      Slice::Select(Keys::Indices(idxs)) => {
        let Type::Tuple(elems) = src_ty else { return Type::Wide };
        // A single-index select yields that POSITION's type, not a 1-tuple:
        // `[a, b] = t` binds `a` to `t`'s first element type. Indices are
        // signed -- negative counts from the end (a back-anchored leaf).
        if idxs.len() == 1 {
          return tuple_at(&elems, idxs[0]).cloned().unwrap_or(Type::Wide);
        }
        let kept: Option<Vec<Type>> = idxs.iter().map(|&i| tuple_at(&elems, i).cloned()).collect();
        kept.map(Type::Tuple).unwrap_or(Type::Wide)
      }
      // A span (`t.(a..b)`) takes a contiguous RUN, so the result is a
      // sub-tuple -- several positions, unlike a single index which yields one
      // element's type. This is where an open-ended range finally pins: its
      // end is the source's length, which is known precisely because the
      // source narrowed to a fixed-size tuple.
      Slice::Span(span) => {
        let Type::Tuple(elems) = src_ty else { return Type::Wide };
        let n = elems.len() as i32;
        let abs = |i: i32| if i < 0 { n + i } else { i };
        let start = abs(span.start);
        // An absent end runs to the source's last position; an inclusive one
        // takes the position it names, an exclusive one stops before it.
        let end = match span.end {
          Some(e) if span.inclusive => abs(e) + 1,
          Some(e) => abs(e),
          None => n,
        };
        if start < 0 || end > n || start > end {
          return Type::Wide;
        }
        Type::Tuple(elems[start as usize..end as usize].to_vec())
      }
      // A positional Minus (`[a, ..rest]`) keeps the elements the touched
      // leaves did NOT take, in order. On a known-size tuple the dropped
      // positions are concrete, so the remainder is itself a tuple: `[a,
      // ..rest] = [int, str, bool]` gives `rest = [str, bool]`. (Signed
      // indices resolve against the known length -- a back-anchored `-1` in a
      // `[a, ..mid, z]` pattern drops the last position.)
      Slice::Minus(Keys::Indices(idxs)) => {
        let Type::Tuple(elems) = src_ty else { return Type::Wide };
        let n = elems.len() as i32;
        let dropped: Vec<i32> = idxs.iter().map(|&i| if i < 0 { n + i } else { i }).collect();
        let kept: Vec<Type> = elems
          .into_iter()
          .enumerate()
          .filter(|(i, _)| !dropped.contains(&(*i as i32)))
          .map(|(_, t)| t)
          .collect();
        Type::Tuple(kept)
      }
    }
  }
}

impl Resolver<'_> {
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
        // A field whose value does not narrow leaves that field wide -- it
        // does not widen the record. The KEY SET is what makes this a type:
        // `{a, b}` has exactly two fields whatever flows into them, so a
        // fn returning it returns a known record shape even when its params
        // are still unconstrained. Discarding the whole record would throw
        // away the part that was never in doubt.
        KeyTerm::Known(ns) => {
          for n in ns {
            let Some(&v) = values.get(n) else { return Type::Wide };
            let t = self.type_of(v, depth + 1);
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

  /// A positional value narrows to a TUPLE when its size PINS to a concrete
  /// count, and stays wide (a list -- deferred) when it does not. Size is a
  /// deferred expression, not a capture-time decision: the `SizeExpr` terms
  /// are walked in source order, each contributing its element types:
  ///
  /// - `Known(n)`: the next `n` directly-written elements, read by position
  ///   from the `Elem(i)` edges.
  /// - `SizeOf(src)`: a spread. It pins iff `src` itself resolves to a tuple;
  ///   then that tuple's element types splice in, in order (chained -- `src`
  ///   may itself be a spread). If `src` is not a bounded tuple the size stays
  ///   symbolic -> the whole value is a list -> wide.
  /// - `Open`: a pattern remainder; never pins -> wide.
  ///
  /// A wide element leaves that POSITION wide rather than widening the whole
  /// tuple, mirroring a record with an unresolved field. `Elem` positions
  /// count only the directly-written
  /// elements (capture assigns them a spread-independent index), so a running
  /// cursor tracks which `Elem` slot each `Known` run consumes.
  fn tuple_type(&self, node: NodeRef, size: &SizeExpr, depth: u32) -> Type {
    let values = self.elem_values(node);
    let mut elems: Vec<Type> = Vec::new();
    let mut pos: u32 = 0; // next Elem index to read

    for term in &size.terms {
      match term {
        // An element that does not narrow leaves that POSITION wide, for the
        // same reason a record field does: the size is what makes this a
        // tuple, and it is known whatever flows into the positions.
        SizeTerm::Known(k) => {
          for _ in 0..*k {
            let Some(&v) = values.get(&pos) else { return Type::Wide };
            let t = self.type_of(v, depth + 1);
            elems.push(t);
            pos += 1;
          }
        }
        SizeTerm::SizeOf(src) => {
          // A spread pins iff its source is a bounded tuple; splice its
          // elements. Anything else (a list, an open row, wide) keeps the
          // size symbolic -> this value is a list.
          let Type::Tuple(src_elems) = self.type_of(*src, depth + 1) else {
            return Type::Wide;
          };
          elems.extend(src_elems);
        }
        SizeTerm::Open => return Type::Wide,
      }
    }
    Type::Tuple(elems)
  }

  /// A function type: its single positional argument `args` and its result.
  /// The param list destructures `args`, so its type is `args`'s positional
  /// type (a tuple when fixed) and the result is the body's type. Each is an
  /// untethered slot until it narrows -- a param from a caller (meet-over-
  /// callers), the result from the body (both later slices) -- so it resolves
  /// to a fresh type VARIABLE (keyed on its node) rather than `Wide`: it is
  /// unknown but TRACKED, which is what lets a later slice link or narrow it.
  fn fn_type(&self, args: NodeRef, result: NodeRef, depth: u32) -> Type {
    let args_ty = self.positional_or_var(args, depth);
    let result_ty = self.type_or_var(result, depth);
    Type::Fn { args: Box::new(args_ty), result: Box::new(result_ty) }
  }

  /// The positional type of `args`: a tuple whose elements resolve, but with
  /// each untethered element (an unconstrained parameter) becoming a fresh
  /// variable rather than `Wide`. A variadic `args` (open size) is a list --
  /// a later slice -- so for now it stays wide.
  fn positional_or_var(&self, args: NodeRef, depth: u32) -> Type {
    let Some(shapes) = self.shapes.get(&key(args)) else {
      return self.type_or_var(args, depth);
    };
    let Some(Shape::Seq(size)) = shapes.first() else {
      return self.type_or_var(args, depth);
    };
    // Fixed size only: an open (variadic) positional is a list, deferred.
    if !size.terms.iter().all(|t| matches!(t, SizeTerm::Known(_))) {
      return Type::Wide;
    }
    let n: u32 = size.terms.iter().map(|t| if let SizeTerm::Known(k) = t { *k } else { 0 }).sum();
    let slots = self.elem_values(args);
    let elems: Vec<Type> = (0..n)
      .map(|i| match slots.get(&i) {
        Some(&v) => self.type_or_var(v, depth),
        None => Type::Var(args, i),
      })
      .collect();
    Type::Tuple(elems)
  }

  /// Resolve `node`, but yield a fresh type VARIABLE (keyed on the node)
  /// instead of `Wide` when it does not narrow: an untethered node in a fn is
  /// an unconstrained-but-tracked type, not an absence of information.
  fn type_or_var(&self, node: NodeRef, depth: u32) -> Type {
    match self.type_of(node, depth + 1) {
      Type::Wide => Type::Var(node, 0),
      t => t,
    }
  }

  /// Position -> the node supplying it, from this value's inbound `Elem`
  /// edges.
  fn elem_values(&self, node: NodeRef) -> HashMap<u32, NodeRef> {
    let mut out = HashMap::new();
    for e in &self.graph.edges {
      if e.to == node
        && let EdgeKind::Elem(i) = &e.kind
      {
        out.insert(*i, e.from);
      }
    }
    out
  }
}

fn key(n: NodeRef) -> String {
  format!("{n:?}")
}

/// Index a tuple's elements with a SIGNED position: `i >= 0` counts from the
/// front, `i < 0` from the end (`-1` is the last). Mirrors how `seq_pattern`
/// assigns back-anchored indices to leaves after a spread. `None` if out of
/// range.
fn tuple_at(elems: &[Type], i: i32) -> Option<&Type> {
  let n = elems.len() as i32;
  let idx = if i < 0 { n + i } else { i };
  if idx < 0 || idx >= n { return None; }
  elems.get(idx as usize)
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
/// Whether a shape is a DEMAND rather than a supply -- what a destructure
/// needs, not what a construction provides. A spread pattern is the only shape
/// that states a floor without a ceiling, and the `Open` term is exactly that
/// claim: "at least this many, total unknown".
fn is_demand(shape: &Shape) -> bool {
  match shape {
    Shape::Seq(size) => size.terms.iter().any(|t| matches!(t, SizeTerm::Open)),
    _ => false,
  }
}

/// Replace a callee's param VARIABLES with the types supplied at a call site.
///
/// The sibling of `substitute`, which keys on a declared generic's param
/// NAMES; here the params are inferred variables, so they are matched by
/// identity. An argument that did not narrow leaves its param as it stands --
/// the call says nothing about that position, which is not an error, only an
/// absence of information.
fn instantiate(ty: &Type, params: &[Type], args: &[Type]) -> Type {
  let sub = |t: &Type| instantiate(t, params, args);
  // A param that is not a variable (already concrete) constrains nothing here.
  // An argument is substituted whatever it resolved to: callers hand in a
  // variable of their OWN when they could not narrow, so there is no case
  // where keeping the callee's variable is right.
  let bound = |v: &Type| params.iter().position(|p| p == v).and_then(|i| args.get(i)).cloned();
  match ty {
    Type::Var(..) => bound(ty).unwrap_or_else(|| ty.clone()),
    Type::Rec(fields) => Type::Rec(fields.iter().map(|(n, t)| (n.clone(), sub(t))).collect()),
    Type::Tuple(elems) => Type::Tuple(elems.iter().map(sub).collect()),
    // RE-JOIN rather than rebuild: substitution can make two members equal
    // that were distinct variables before it, and a union of a type with
    // itself is that type. Join is idempotent, so an alternative set has to be
    // re-formed through `union_of` whenever its members change.
    Type::Union(ms) => union_of(ms.iter().map(sub).collect()),
    Type::Fn { args: a, result } => {
      Type::Fn { args: Box::new(sub(a)), result: Box::new(sub(result)) }
    }
    Type::Case(name, payload) => {
      Type::Case(name.clone(), payload.as_ref().map(|p| Box::new(sub(p))))
    }
    Type::Applied(head, as_, reach) => {
      Type::Applied(head.clone(), as_.iter().map(sub).collect(), *reach)
    }
    Type::Decl(..) | Type::Qualified(..) | Type::Scalar(_) | Type::Param(_) | Type::Wide => {
      ty.clone()
    }
  }
}

/// Peel a declaration's wrapper to the structure it carries. A named
/// application (`BoxInt = Box int`) wears one so use sites spell it by name;
/// reading INTO it has to see past that to the application itself.
fn strip_decl(ty: Type) -> Type {
  match ty {
    Type::Decl(_, params, inner) if params.is_empty() && matches!(*inner, Type::Applied(..)) => {
      *inner
    }
    Type::Decl(_, _, inner) => *inner,
    t => t,
  }
}

/// Replace each generic param with the argument the application supplied,
/// throughout a declaration's structure.
///
/// A param is matched by NAME, which is sound because it is scoped to the
/// declaration that binds it -- the same reason it needs no minted identity.
/// A param with no corresponding argument is left as it stands: an
/// under-applied generic is not an error this pass reports, it simply has not
/// narrowed, and what stays wide falls back to the dynamic path.
fn substitute(ty: &Type, params: &[String], args: &[Type]) -> Type {
  let sub = |t: &Type| substitute(t, params, args);
  match ty {
    Type::Param(name) => match params.iter().position(|p| p == name) {
      Some(i) => args.get(i).cloned().unwrap_or_else(|| ty.clone()),
      None => ty.clone(),
    },
    Type::Rec(fields) => {
      Type::Rec(fields.iter().map(|(n, t)| (n.clone(), sub(t))).collect())
    }
    Type::Tuple(elems) => Type::Tuple(elems.iter().map(sub).collect()),
    // Re-joined, not rebuilt: substitution can collapse two members to one,
    // and join is idempotent.
    Type::Union(ms) => union_of(ms.iter().map(sub).collect()),
    Type::Fn { args: a, result } => {
      Type::Fn { args: Box::new(sub(a)), result: Box::new(sub(result)) }
    }
    Type::Case(name, payload) => {
      Type::Case(name.clone(), payload.as_ref().map(|p| Box::new(sub(p))))
    }
    // A nested application's own arguments may themselves mention a param
    // (`Box (Pair T, int)`), so they are substituted; its head is a
    // declaration, whose structure belongs to that declaration.
    Type::Applied(head, as_, reach) => {
      Type::Applied(head.clone(), as_.iter().map(sub).collect(), *reach)
    }
    t => t.clone(),
  }
}

/// The cases of an enum declaration, or `None` if this is not one. A
/// single-case enum resolves to the bare case rather than a union of one, so
/// both spellings count.
fn enum_cases(ty: &Type) -> Option<Vec<Type>> {
  let Type::Decl(_, _, inner) = ty else { return None };
  match inner.as_ref() {
    Type::Union(ms) if ms.iter().all(|m| matches!(m, Type::Case(..))) => Some(ms.clone()),
    c @ Type::Case(..) => Some(vec![c.clone()]),
    _ => None,
  }
}

/// The name a case is minted under.
fn case_name(ty: &Type) -> Option<&str> {
  match ty {
    Type::Case(name, _) => Some(name.as_str()),
    _ => None,
  }
}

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
