//! Rendering the capture graph as normalised fink — a debug dump.
//!
//! This is a DEBUGGING artifact, not a test surface. The graph is an internal
//! whose shape churns on every rule tweak; what a user (or a test) should
//! observe is the narrowed types resolve publishes, not this. Read this when
//! resolve misbehaves and you need to see what capture actually recorded.
//!
//! The form is the graph written back as fink in normal form: **every node is a
//! binding**, named where the source named it and minted `·v_N` where it did
//! not. So
//!
//! ```text
//!   strip = fn r:
//!     {a, b: {c}, ..rest} = r
//!     rest
//! ```
//!
//! dumps as
//!
//! ```text
//!   strip = fn r:
//!     a = r.a
//!     ·v_0 = r.b
//!     c = ·v_0.c
//!     rest = rec_drop r, (symbols 'a', 'b')
//!     rest
//! ```
//!
//! Nothing here is new notation: a select is `r.a`, a symbolic remainder is an
//! ordinary call. The intermediates the source never named (`·v_0`) become
//! bindings like any other, which is the whole reason this form works where a
//! source reprint does not — a destructure's interior has no source text, but it
//! does have a node, and every node can be a binding.

use std::collections::HashMap;

use crate::passes::ast::Ast;
use crate::passes::scopes::{BindOrigin, ScopeResult, Visibility};

use super::ir::*;

pub fn render(result: &CaptureResult, ast: &Ast<'_>, scope: &ScopeResult, src: &str) -> String {
  let r = Renderer { result, ast, scope, src };
  r.run()
}

struct Renderer<'a, 'src> {
  result: &'a CaptureResult,
  ast: &'a Ast<'src>,
  scope: &'a ScopeResult,
  src: &'a str,
}

impl Renderer<'_, '_> {
  fn run(&self) -> String {
    let mut out = String::new();

    // Collapse one-hop carriers. An anon node whose only consumer is a plain
    // `flow` into a name exists solely to hand the value over; the name is the
    // better label, so the anon is aliased to it and its own binding line
    // disappears. (`v_2 = rec_drop ...` + `rest = v_2` becomes
    // `rest = rec_drop ...`.) Anons with a shape fact or several consumers are
    // NOT collapsed -- they are real nodes with facts of their own.
    let aliases = self.aliases();

    // One line per node that has an incoming edge — the edge says how the
    // node's value is derived, which is exactly a binding's RHS.
    //
    // CONSTRUCTION is the exception. A record/seq/call node is fed by N edges
    // (one per field, element, argument), but ANF wants ONE binding whose RHS
    // combines them -- and that RHS is just the source literal, which already
    // says it. So those edges are absorbed: the node gets a single binding from
    // its own source and its feeding edges emit nothing. Rendering them
    // per-edge would assign the same name repeatedly, which is why
    // construction cannot be edge-driven.
    let mut built: std::collections::HashSet<String> = std::collections::HashSet::new();
    for e in &self.result.edges {
      if matches!(e.kind, EdgeKind::Flow) && aliases.contains_key(&key(e.from)) {
        continue; // the carrier's own binding already renders under this name
      }
      if is_construction(&e.kind) {
        let k = key(e.to);
        if built.insert(k) {
          let to = aliases.get(&key(e.to)).cloned().unwrap_or_else(|| self.node(e.to));
          if let Some(lit) = self.source_of(e.to)
            && lit != to
          {
            out.push_str(&format!("{to} = {lit}\n"));
          }
        }
        continue;
      }
      if let Some(line) = self.binding(e, &aliases) {
        out.push_str(&line);
        out.push('\n');
      }
    }

    // Shapes are facts ABOUT nodes, not values, so they cannot be bindings.
    // They ride as trailing comments on their own lines.
    for (n, alt) in &self.result.shapes {
      if let Some(s) = self.shape_line(*n, alt) {
        out.push_str(&s);
        out.push('\n');
      }
    }

    for (name, _, vis) in &self.result.exports {
      let marker = if *vis == Visibility::Public { "pub " } else { "" };
      out.push_str(&format!("{marker}{name}\n"));
    }

    out
  }

  /// A node's source text, if it has any and it reads inline.
  fn source_of(&self, n: NodeRef) -> Option<String> {
    let NodeRef::Expr(id) = n else { return None };
    let node = self.ast.nodes.get(id);
    let (s, e) = (node.loc.start.idx as usize, node.loc.end.idx as usize);
    if e > s && e <= self.src.len() {
      let slice = self.src[s..e].trim();
      if !slice.contains('\n') {
        return Some(slice.to_string());
      }
    }
    None
  }

  /// Which anon nodes are one-hop carriers, and the name each hands off to.
  fn aliases(&self) -> HashMap<String, String> {
    let mut consumers: HashMap<String, usize> = HashMap::new();
    for e in &self.result.edges {
      *consumers.entry(key(e.from)).or_insert(0) += 1;
    }
    let has_shape: std::collections::HashSet<String> =
      self.result.shapes.iter().map(|(n, _)| key(*n)).collect();

    let mut out = HashMap::new();
    for e in &self.result.edges {
      if !matches!(e.kind, EdgeKind::Flow) {
        continue;
      }
      let k = key(e.from);
      let carrier = matches!(e.from, NodeRef::Anon(_))
        && consumers.get(&k) == Some(&1)
        && !has_shape.contains(&k);
      if carrier {
        out.insert(k, self.node(e.to));
      }
    }
    out
  }

  /// The binding for an edge's target, if the edge derives a value.
  fn binding(&self, e: &Edge, aliases: &HashMap<String, String>) -> Option<String> {
    let to = aliases.get(&key(e.to)).cloned().unwrap_or_else(|| self.node(e.to));
    let from = self.node(e.from);

    let rhs = match &e.kind {
      EdgeKind::Flow => from,
      EdgeKind::Field(name) => return Some(format!("{to} = {{{name}: {from}}}")),
      EdgeKind::Elem(i) => return Some(format!("{to} = elem {i}, {from}")),
      EdgeKind::Arg(i) => return Some(format!("{to} = arg {i}, {from}")),
      EdgeKind::Callee => return Some(format!("{to} = call {from}")),
      EdgeKind::Spread => return Some(format!("{to} = spread {from}")),
      EdgeKind::Guard => return Some(format!("{to} = guard {from}")),
      EdgeKind::Case(name) => return Some(format!("{to} = case '{name}', {from}")),
      EdgeKind::Slice(Slice::Select(k)) => match k {
        // A named select IS field access -- fink already says this.
        Keys::Names(ns) if ns.len() == 1 => format!("{from}.{}", ns[0]),
        Keys::Names(ns) => format!("select {from}, (symbols {})", quoted(ns)),
        Keys::Indices(is) if is.len() == 1 => format!("{from}.({})", is[0]),
        Keys::Indices(is) => format!("select {from}, [{}]", joined(is)),
      },
      // A span is range syntax, so it dumps as the range it was written as.
      EdgeKind::Slice(Slice::Span(s)) => {
        let op = if s.inclusive { "..." } else { ".." };
        let end = s.end.map(|e| e.to_string()).unwrap_or_default();
        format!("{from}.({}{op}{end})", s.start)
      }
      // The symbolic remainder: an ordinary call, resolved when the source pins.
      EdgeKind::Slice(Slice::Minus(k)) => match k {
        Keys::Names(ns) => format!("rec_drop {from}, (symbols {})", quoted(ns)),
        Keys::Indices(is) => format!("seq_drop {from}, [{}]", joined(is)),
      },
    };

    // A node named by its own source assigned from itself says nothing.
    if to == rhs {
      return None;
    }
    Some(format!("{to} = {rhs}"))
  }

  fn shape_line(&self, n: NodeRef, alt: &Alt) -> Option<String> {
    Some(format!("# {} : {}", self.node(n), render_shape(&alt.shape)))
  }

  /// A node's name: the source name where it has one, its source slice for a
  /// literal, and a minted `·v_N` otherwise. The `·` sigil marks a synthesised
  /// name (as CPS does) so it cannot clash with a name the user wrote.
  fn node(&self, n: NodeRef) -> String {
    match n {
      NodeRef::Bind(id) => self.scope.binds.get(id).name.clone(),
      NodeRef::Anon(i) => format!("·v_{i}"),
      NodeRef::Expr(id) => {
        // A name beats a slice: if this expression is a binding site, the name
        // is what the reader recognises.
        for i in 0..self.scope.binds.len() {
          let bid = crate::passes::scopes::BindId(i as u32);
          if self.scope.binds.get(bid).origin == BindOrigin::Ast(id) {
            return self.scope.binds.get(bid).name.clone();
          }
        }
        // Otherwise the source slice, when it is short enough to read inline.
        let node = self.ast.nodes.get(id);
        let (s, e) = (node.loc.start.idx as usize, node.loc.end.idx as usize);
        if e > s && e <= self.src.len() {
          let slice = &self.src[s..e];
          if !slice.contains('\n') && slice.len() <= 24 {
            return slice.trim().to_string();
          }
        }
        // A multi-line expression (a fn body) has no readable slice, but it may
        // still be what a binding holds -- find the name that flows from it.
        for edge in &self.result.edges {
          if edge.from == n
            && matches!(edge.kind, EdgeKind::Flow)
            && let NodeRef::Bind(bid) = edge.to
          {
            return self.scope.binds.get(bid).name.clone();
          }
        }
        format!("·e_{}", id.0)
      }
    }
  }
}

/// A stable string key for a node -- used to index the alias/consumer maps.
fn key(n: NodeRef) -> String {
  format!("{n:?}")
}

/// Does this edge feed a CONSTRUCTION (a record field, a seq element, a call
/// argument or callee)? Those are absorbed into the built node's own binding
/// rather than emitted per-edge -- see `run`.
fn is_construction(k: &EdgeKind) -> bool {
  matches!(
    k,
    EdgeKind::Field(_) | EdgeKind::Elem(_) | EdgeKind::Arg(_) | EdgeKind::Callee | EdgeKind::Spread
  )
}

fn quoted(ns: &[String]) -> String {
  ns.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ")
}

fn joined(is: &[i32]) -> String {
  is.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(", ")
}

fn render_shape(s: &Shape) -> String {
  match s {
    Shape::Rec(k) => format!("rec {}", render_key_expr(k)),
    Shape::Seq(sz) => format!("seq {}", render_size_expr(sz)),
    Shape::Scalar(k) => format!("{k:?}").to_lowercase(),
    Shape::Fn { args, result } => format!("fn {args:?} -> {result:?}"),
    Shape::Param(name) => format!("param {name}"),
  }
}

fn render_key_expr(k: &KeyExpr) -> String {
  if k.terms.is_empty() {
    return "{}".to_string();
  }
  k.terms.iter().map(render_key_term).collect::<Vec<_>>().join(" + ")
}

fn render_key_term(t: &KeyTerm) -> String {
  match t {
    KeyTerm::Known(ns) => format!("{{{}}}", ns.join(", ")),
    KeyTerm::KeysOf(n) => format!("keys({n:?})"),
    KeyTerm::Open => "..".to_string(),
  }
}

fn render_size_expr(s: &SizeExpr) -> String {
  if s.terms.is_empty() {
    return "0".to_string();
  }
  s.terms.iter().map(render_size_term).collect::<Vec<_>>().join(" + ")
}

fn render_size_term(t: &SizeTerm) -> String {
  match t {
    SizeTerm::Known(n) => n.to_string(),
    SizeTerm::SizeOf(n) => format!("size({n:?})"),
    SizeTerm::Open => "..".to_string(),
  }
}
