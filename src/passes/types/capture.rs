//! The capture walk — AST in, flow graph out.
//!
//! Total by construction: every function here records, none decides. There is
//! no error path, no diagnostic, and no lattice. If the source says something
//! structural, it lands in the graph; if it does not, nothing is invented.
//!
//! Runs POST-desugar, and safely so: desugar is only the partial-application
//! pass -- it rewrites `?` into fns and `f _` into a no-arg call. It never
//! touches patterns, so spread structure, field order, and pattern shape all
//! survive intact. Export intent is read from scope visibility, not the AST.
//!
//! See `capture-model.md` for the model this implements.

use std::collections::HashMap;

use crate::passes::ast::{Ast, AstId, Exprs, NodeKind};
use crate::passes::scopes::{BindId, BindOrigin, ScopeResult, Visibility};

use super::ir::*;

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Walk the post-desugar AST and record the flow graph.
pub fn capture(ast: &Ast<'_>, scope: &ScopeResult) -> CaptureResult {
  // `resolution` maps a REFERENCE to its binding; a binding SITE is not a
  // reference to itself, so it has no entry. Index the reverse direction from
  // each BindInfo's origin so pattern targets resolve to their own hub.
  let mut def_sites: HashMap<u32, BindId> = HashMap::new();
  for i in 0..scope.binds.len() {
    let bid = BindId(i as u32);
    if let BindOrigin::Ast(ast_id) = scope.binds.get(bid).origin {
      def_sites.insert(ast_id.0, bid);
    }
  }

  let mut ctx = Ctx {
    ast,
    scope,
    def_sites,
    edges: Vec::new(),
    shapes: Vec::new(),
    exports: Vec::new(),
    declared: Vec::new(),
    anon_count: 0,
  };

  let root = ast.nodes.get(ast.root);
  if let NodeKind::Module { exprs, .. } = &root.kind {
    for &id in exprs.items.iter() {
      ctx.stmt(id);
    }
  }

  CaptureResult {
    edges: ctx.edges,
    shapes: ctx.shapes,
    exports: ctx.exports,
    declared: ctx.declared,
    anon_count: ctx.anon_count,
  }
}

// ---------------------------------------------------------------------------
// Walk context
// ---------------------------------------------------------------------------

struct Ctx<'a, 'src> {
  ast: &'a Ast<'src>,
  scope: &'a ScopeResult,
  /// AstId of a binding site → its BindId. The reverse of `resolution`.
  def_sites: HashMap<u32, BindId>,
  edges: Vec<Edge>,
  shapes: Vec<(NodeRef, Alt)>,
  exports: Vec<(String, NodeRef, Visibility)>,
  declared: Vec<(NodeRef, Vec<String>)>,
  anon_count: u32,
}

/// The scalar a type annotation names, if it names one. Reading a source name
/// into a typed kind is input parsing, the one place a string legitimately
/// becomes a type -- past here the kind is what travels.
fn scalar_kind(name: &str) -> Option<ScalarKind> {
  match name {
    "int" => Some(ScalarKind::Int),
    "float" => Some(ScalarKind::Float),
    "decimal" => Some(ScalarKind::Decimal),
    "str" => Some(ScalarKind::Str),
    "bool" => Some(ScalarKind::Bool),
    _ => None,
  }
}

/// If `id` is a `pub` marker wrapper `Apply(Ident "pub", [inner])`, return the
/// inner AstId; otherwise return `id`. A user-written `pub foo = ...` parses
/// with this wrapper on the bind LHS; it is transparent to capture (the export
/// intent it carries lives on scope visibility).
fn unwrap_modifier_lhs(ast: &Ast<'_>, id: AstId) -> AstId {
  if let NodeKind::Apply { func, args } = &ast.nodes.get(id).kind
    && args.items.len() == 1
    && matches!(&ast.nodes.get(*func).kind, NodeKind::Ident("pub"))
  {
    return args.items[0];
  }
  id
}

impl<'src> Ctx<'_, 'src> {
  fn kind(&self, id: AstId) -> &NodeKind<'src> {
    &self.ast.nodes.get(id).kind
  }

  /// A type ANNOTATION (`int` in `a: int`) as a node carrying that type's
  /// shape. An annotation is explicit -- there is nothing to infer -- so a
  /// scalar name records the scalar shape directly, exactly as the literal
  /// would. A name referring to another declared type resolves through the
  /// normal use->def path, so its node is that type's node. Anything else
  /// (a nested `type:`, a generic param) gets a bare node and stays wide.
  fn annotation(&mut self, id: AstId) -> NodeRef {
    if let NodeKind::Ident(name) = self.kind(id)
      && let Some(k) = scalar_kind(name)
    {
      let me = NodeRef::Expr(id);
      self.shape(me, Shape::Scalar(k), id);
      return me;
    }
    self.expr(id)
  }

  /// The generic PARAMS of a `type:` / `enum:` / `union:` declaration, in
  /// source order, each recorded as a param shape on the node its name binds.
  ///
  /// Scopes already bound the params in the declaration's own child scope, so
  /// a reference to `T` inside the body resolves to the same hub this marks --
  /// which is the whole mechanism: the body needs no special reading, because
  /// `T` is an ordinary name that happens to carry a param shape. A param is
  /// scoped to the block that binds it, exactly like a fn's, so its source
  /// name identifies it with nothing to collide against.
  fn params(&mut self, params: AstId) -> Vec<String> {
    let NodeKind::Patterns(items) = self.kind(params).clone() else { return Vec::new() };
    let mut names = Vec::new();
    for item in items.items.to_vec() {
      let NodeKind::Ident(name) = self.kind(item) else { continue };
      let name = name.to_string();
      let Some(hub) = self.resolved(item) else { continue };
      self.shape(hub, Shape::Param(name.clone()), item);
      names.push(name);
    }
    names
  }

  /// A constant positional index written as `t.(i)`: the `(..)` group wraps an
  /// integer literal, which we parse to a signed index (negative counts from
  /// the end, like a destructure's back-anchored leaf). `None` for a computed
  /// or non-decimal index -- those are not a static position. Parsing a source
  /// literal into a typed index is input parsing, not stringly-typed logic.
  fn int_index(&self, rhs: AstId) -> Option<i32> {
    let inner = match self.kind(rhs) {
      NodeKind::Group { inner, .. } => *inner,
      _ => return None,
    };
    match self.kind(inner) {
      NodeKind::LitInt(s) => s.replace('_', "").parse::<i32>().ok(),
      _ => None,
    }
  }

  /// A constant range index written as `t.(a..b)` / `t.(a...b)` / `t.(a..)`:
  /// the `(..)` group wraps a range operator over integer literals. `None` for
  /// a computed bound -- those are not a static span. Reading the operator's
  /// spelling into a typed span is input parsing, the same step `int_index`
  /// takes on a literal, and past here the span is what travels.
  fn range_index(&self, rhs: AstId) -> Option<Span> {
    let inner = match self.kind(rhs) {
      NodeKind::Group { inner, .. } => *inner,
      _ => return None,
    };
    let int = |id: AstId| match self.kind(id) {
      NodeKind::LitInt(s) => s.replace('_', "").parse::<i32>().ok(),
      _ => None,
    };
    match self.kind(inner) {
      NodeKind::InfixOp { op, lhs, rhs } if matches!(op.src, ".." | "...") => Some(Span {
        start: int(*lhs)?,
        end: Some(int(*rhs)?),
        inclusive: op.src == "...",
      }),
      // `a..` -- open-ended, so the end is the source's, not the range's.
      NodeKind::PostfixOp { op, lhs } if matches!(op.src, ".." | "...") => {
        Some(Span { start: int(*lhs)?, end: None, inclusive: false })
      }
      _ => None,
    }
  }

  fn edge(&mut self, from: NodeRef, to: NodeRef, kind: EdgeKind, origin: AstId) {
    self.edges.push(Edge { from, to, kind, origin });
  }

  fn shape(&mut self, node: NodeRef, shape: Shape, origin: AstId) {
    self.shapes.push((node, Alt { shape, origin }));
  }

  fn anon(&mut self) -> NodeRef {
    let n = self.anon_count;
    self.anon_count += 1;
    NodeRef::Anon(n)
  }

  /// The hub node for a name at `id`, whether it is a USE or a DEFINITION.
  ///
  /// Uses resolve through `resolution` (scopes already did the work — reusing
  /// it is why capture needs no name resolution of its own). Definition sites
  /// have no `resolution` entry (a bind is not a reference to itself), so they
  /// resolve through the reverse index. Both land on the same `BindId`, which
  /// is what makes the name a single fan-in/fan-out hub.
  fn resolved(&self, id: AstId) -> Option<NodeRef> {
    if let Some(bid) = self.scope.resolution.try_get(id).copied().flatten() {
      return Some(NodeRef::Bind(bid));
    }
    self.def_sites.get(&id.0).copied().map(NodeRef::Bind)
  }

  // -------------------------------------------------------------------------
  // Statements
  // -------------------------------------------------------------------------

  fn stmt(&mut self, id: AstId) {
    match self.kind(id).clone() {
      NodeKind::Bind { lhs, rhs, .. } => self.bind(lhs, rhs, id),
      // `|=` is value-on-the-left; same relation, mirrored.
      NodeKind::BindRight { lhs, rhs, .. } => self.bind(rhs, lhs, id),
      _ => {
        self.expr(id);
      }
    }
  }

  /// `lhs = rhs`. The LHS is a plain name or a destructure pattern; whether
  /// each bound name is exported -- and how far it reaches -- is read from
  /// scope visibility, not the AST.
  fn bind(&mut self, lhs: AstId, rhs: AstId, origin: AstId) {
    // Peel a `pub` marker wrapper: a user-written `pub foo = ...` parses to
    // `Bind{lhs: Apply(pub,[foo]), rhs}`. The wrapper is transparent here --
    // the export intent it carries is already recorded on scope visibility --
    // so unwrap to the real LHS. Without this, `pub foo` would fail the
    // `Ident` match below and vanish from the interface.
    let lhs = unwrap_modifier_lhs(self.ast, lhs);
    let value = self.expr(rhs);

    // Every bound leaf that leaves the module is published -- a plain-Ident
    // LHS and each leaf of a destructure alike. `pattern` walks both and
    // records the export at each Ident leaf (see its `Ident` arm), so the
    // export set is populated there; `bind` only threads the value in.
    self.pattern(lhs, value, origin);
  }

  /// The visibility with which the binding at site `id` leaves the module,
  /// or `None` if it does not leave (module-local). Read from scope
  /// visibility -- the same signal CPS uses to decide exports. `Package` and
  /// `Public` both export; the interface renders the distinction (`pub` vs
  /// unmarked).
  fn export_vis(&self, id: AstId) -> Option<Visibility> {
    self
      .def_sites
      .get(&id.0)
      .map(|&bid| self.scope.binds.get(bid).vis)
      .filter(|&vis| vis != Visibility::Local)
  }

  /// Publish a bound leaf at `site` (named `name`, hub `target`) as an export
  /// if it leaves the module. One place so every binding form -- whole-Ident,
  /// rec/seq destructure leaf, spread rest -- publishes identically, each at
  /// the visibility scopes assigned it.
  fn export_leaf(&mut self, site: AstId, name: &str, target: NodeRef) {
    if let Some(vis) = self.export_vis(site) {
      self.exports.push((name.to_string(), target, vis));
    }
  }

  // -------------------------------------------------------------------------
  // Patterns — the demand side
  // -------------------------------------------------------------------------

  /// Record how `pat` carves up `value`.
  ///
  /// A destructure does two things at once and both must land: it DEMANDS
  /// structure of the source (a lower bound — "has at least these"), and it
  /// DEFINES each target as a slice of it. Only the second is a value flow;
  /// the first is what the slice label encodes.
  fn pattern(&mut self, pat: AstId, value: NodeRef, origin: AstId) {
    match self.kind(pat).clone() {
      NodeKind::Ident(name) => {
        if let Some(target) = self.resolved(pat) {
          self.edge(value, target, EdgeKind::Flow, origin);
          self.export_leaf(pat, name, target);
        }
      }

      NodeKind::SynthIdent(_) => {
        if let Some(target) = self.resolved(pat) {
          self.edge(value, target, EdgeKind::Flow, origin);
        }
      }

      // `_` binds nothing — no edge, deliberately.
      NodeKind::Wildcard => {}

      NodeKind::LitRec { items, .. } => self.rec_pattern(&items, value, pat),

      NodeKind::LitSeq { items, .. } => self.seq_pattern(&items, value, pat),

      // A guard (`int i`, `Foo f`) is a call in pattern position: the head is
      // the test, the args are the sub-patterns it guards. The subject flows
      // on to whatever the args bind, AND the head is recorded against the
      // subject — every guard is a call and every operator a protocol, so the
      // head IS the constraint. Dropping it would lose a source fact no later
      // phase can recover.
      NodeKind::Apply { func, args } => {
        let head = self.expr(func);
        self.edge(head, value, EdgeKind::Guard, pat);
        for &arg in args.items.iter() {
          self.pattern(arg, value, origin);
        }
      }

      _ => {}
    }
  }

  /// `{a, b}` / `{a, ..rest}` / `{name = key: pat}`.
  fn rec_pattern(&mut self, items: &Exprs<'src>, value: NodeRef, pat: AstId) {
    let mut selected: Vec<String> = Vec::new();
    let mut rest: Option<AstId> = None;

    for &item in items.items.iter() {
      match self.kind(item).clone() {
        // `{a}` — shorthand: select field `a`, bind name `a`.
        NodeKind::Ident(name) => {
          selected.push(name.to_string());
          if let Some(target) = self.resolved(item) {
            self.edge(
              value,
              target,
              EdgeKind::Slice(Slice::Select(Keys::Names(vec![name.to_string()]))),
              item,
            );
            self.export_leaf(item, name, target);
          }
        }

        // `{a: sub}` — select `a`, then destructure the result. The interior
        // is an anon node: it corresponds to no name, which is exactly why
        // the slice cannot be collapsed away.
        NodeKind::NamedValue { name, value: sub, .. } => {
          let NodeKind::Ident(field) = self.kind(name) else { continue };
          let field = field.to_string();
          selected.push(field.clone());

          let mid = self.anon();
          self.edge(
            value,
            mid,
            EdgeKind::Slice(Slice::Select(Keys::Names(vec![field]))),
            item,
          );
          self.pattern(sub, mid, item);
        }

        NodeKind::Spread { inner, .. } => rest = inner,

        _ => {}
      }
    }

    // `..rest` = source minus everything named. Symbolic: it needs the
    // source's exact key set, which may never arrive — and that deferral is
    // the design, not a gap.
    if let Some(rest_pat) = rest {
      let rest_node = self.anon();
      self.edge(
        value,
        rest_node,
        EdgeKind::Slice(Slice::Minus(Keys::Names(selected.clone()))),
        rest_pat,
      );
      self.pattern(rest_pat, rest_node, rest_pat);
    }

    // The demand itself: this pattern requires at least these fields, and — if
    // it spreads — permits any others. Keyed patterns match partially, so the
    // `Open` term is what keeps this a lower bound instead of an exact set.
    let mut terms = vec![KeyTerm::Known(selected)];
    if rest.is_some() {
      terms.push(KeyTerm::Open);
    }
    self.shape(value, Shape::Rec(KeyExpr { terms }), pat);
  }

  /// `[a, b]` / `[a, ..rest]` / `[a, b, .., c, d]`.
  ///
  /// Indices are assigned front-anchored before the spread and back-anchored
  /// after it. The negatives are what make a back-anchored destructure
  /// specifiable while the middle length is unknown — `[a, b, .., c, d]`
  /// gives c=-2, d=-1 without anyone knowing how long the middle is.
  fn seq_pattern(&mut self, items: &Exprs<'src>, value: NodeRef, pat: AstId) {
    let spread_at = items.items.iter().position(|&i| {
      matches!(self.kind(i), NodeKind::Spread { .. })
    });

    let (front, back): (Vec<AstId>, Vec<AstId>) = match spread_at {
      Some(n) => (
        items.items[..n].to_vec(),
        items.items[n + 1..].to_vec(),
      ),
      None => (items.items.to_vec(), Vec::new()),
    };

    let mut touched: Vec<i32> = Vec::new();

    for (i, &item) in front.iter().enumerate() {
      let idx = i as i32;
      touched.push(idx);
      let mid = self.anon();
      self.edge(
        value,
        mid,
        EdgeKind::Slice(Slice::Select(Keys::Indices(vec![idx]))),
        item,
      );
      self.pattern(item, mid, item);
    }

    let back_len = back.len() as i32;
    for (i, &item) in back.iter().enumerate() {
      let idx = i as i32 - back_len;
      touched.push(idx);
      let mid = self.anon();
      self.edge(
        value,
        mid,
        EdgeKind::Slice(Slice::Select(Keys::Indices(vec![idx]))),
        item,
      );
      self.pattern(item, mid, item);
    }

    if let Some(n) = spread_at
      && let NodeKind::Spread { inner: Some(rest_pat), .. } = self.kind(items.items[n]).clone()
    {
      let rest_node = self.anon();
      self.edge(
        value,
        rest_node,
        EdgeKind::Slice(Slice::Minus(Keys::Indices(touched.clone()))),
        rest_pat,
      );
      self.pattern(rest_pat, rest_node, rest_pat);
    }

    // Demand floor: this pattern needs at least this many elements, and — if
    // it spreads — says nothing about the total. The `Open` term is what makes
    // that "at least" legible: without it a 4-position spread pattern would
    // record `4`, exactly what the literal `[1,2,3,4]` records, and resolve
    // would pin the source to a 4-tuple. A pattern never supplies a ceiling;
    // only a construction does, and whether one ever arrives is the tuple/list
    // answer.
    let min = front.len() as u32 + back.len() as u32;
    let mut terms = vec![SizeTerm::Known(min)];
    if spread_at.is_some() {
      terms.push(SizeTerm::Open);
    }
    self.shape(value, Shape::Seq(SizeExpr { terms }), pat);
  }

  // -------------------------------------------------------------------------
  // Expressions — the supply side
  // -------------------------------------------------------------------------

  /// Record `id`'s structure and return the node that carries its value.
  fn expr(&mut self, id: AstId) -> NodeRef {
    let me = NodeRef::Expr(id);

    match self.kind(id).clone() {
      NodeKind::Ident(_) | NodeKind::SynthIdent(_) => {
        // A name use IS its binding — no intermediate node. This is the
        // fan-out hub working: every use reads the same node.
        self.resolved(id).unwrap_or(me)
      }

      NodeKind::LitInt(_) => { self.shape(me, Shape::Scalar(ScalarKind::Int), id); me }
      NodeKind::LitFloat(_) => { self.shape(me, Shape::Scalar(ScalarKind::Float), id); me }
      NodeKind::LitDecimal(_) => { self.shape(me, Shape::Scalar(ScalarKind::Decimal), id); me }
      NodeKind::LitBool(_) => { self.shape(me, Shape::Scalar(ScalarKind::Bool), id); me }
      NodeKind::LitStr { .. } => { self.shape(me, Shape::Scalar(ScalarKind::Str), id); me }

      NodeKind::StrTempl { children, .. } | NodeKind::StrRawTempl { children, .. } => {
        for &c in children.iter() {
          self.expr(c);
        }
        self.shape(me, Shape::Scalar(ScalarKind::Str), id);
        me
      }

      NodeKind::LitRec { items, .. } => { self.rec_literal(&items, me, id); me }

      NodeKind::LitSeq { items, .. } => { self.seq_literal(&items, me, id); me }

      NodeKind::Fn { params, body, .. } => {
        // A fn takes ONE positional argument -- `args` -- and its param list is
        // the DESTRUCTURING PATTERN of that positional, identical to a `[...]`
        // pattern (`fn a, ..b, c:` ≡ `[a, ..b, c] = args`). So capture the
        // params by running them through the same positional path a seq pattern
        // uses, over a single `args` node. A call constructs `args` (the arg
        // tuple, supply); the param pattern destructures it (demand) -- the
        // same slice algebra from opposite ends, which is where meet-over-
        // callers happens. (ctx is invisible substrate, not modelled here.)
        let args = self.anon();
        if let NodeKind::Patterns(ps) = self.kind(params).clone() {
          self.seq_pattern(&ps, args, params);
        }

        // The result node collects the body's value: its LAST expression flows
        // in (earlier statements are walked for their own binds/effects but
        // their value is discarded). So the result type is the body's type --
        // a scalar, record, tuple, or match union, all resolved already.
        let result = self.anon();
        let mut last = None;
        for &b in body.items.iter() {
          last = Some(self.stmt_value(b));
        }
        if let Some(v) = last {
          self.edge(v, result, EdgeKind::Flow, id);
        }

        self.shape(me, Shape::Fn { args, result }, id);
        me
      }

      NodeKind::Apply { func, args } => {
        let f = self.expr(func);
        // Args are read as ANNOTATIONS, not plain expressions: an application
        // whose head is a generic declaration supplies TYPES (`Box int`), and
        // in that position `int` names the scalar type. The reading is safe
        // for a value call too -- a bare `int` in argument position names the
        // type either way, since it is not a value -- so capture records the
        // fact without having to decide which kind of application this is.
        let arg_nodes: Vec<(NodeRef, AstId)> = args.items.iter()
          .map(|&a| (self.annotation(a), a))
          .collect();
        // An application whose head is a declared type is nominal
        // CONSTRUCTION -- `Foo{a: 1}` keyed, `Ni 1, 2` positional -- the dual
        // of the `Foo f` guard in pattern position. The head is recorded
        // against the site the same way, so the value's identity comes from
        // the declaration rather than its fields; that is what keeps it
        // distinct from a structural twin.
        //
        // Whether the head IS a declaration is not capture's to know (it may
        // not have been walked yet, and resolution is resolve's job anyway),
        // so the guard is recorded unconditionally alongside the call edge.
        // Capture never decides; resolve reads whichever fact applies -- a
        // declared head guards, any other head calls.
        self.edge(f, me, EdgeKind::Guard, id);
        self.call(f, &arg_nodes, me, id);
        me
      }

      // Every arm's value reaches the match result — as a separate
      // alternative. They are never met here; that is resolve's call, and
      // keeping them apart is what preserves both blame sites and leaves the
      // door open to per-arm conditions later.
      NodeKind::Match { subjects, arms, .. } => {
        let subject_nodes: Vec<NodeRef> = subjects.items.iter()
          .map(|&s| self.expr(s))
          .collect();

        for &arm in arms.items.iter() {
          let NodeKind::Arm { lhs, body, .. } = self.kind(arm).clone() else { continue };

          if let NodeKind::Patterns(ps) = self.kind(lhs).clone() {
            for (i, &p) in ps.items.iter().enumerate() {
              if let Some(&subj) = subject_nodes.get(i) {
                self.pattern(p, subj, p);
              }
            }
          }

          let mut last = None;
          for &b in body.items.iter() {
            last = Some(self.stmt_value(b));
          }
          if let Some(v) = last {
            self.edge(v, me, EdgeKind::Flow, arm);
          }
        }
        me
      }

      NodeKind::Group { inner, .. } => self.expr(inner),

      // A `type:` declaration IS its own type -- nothing to infer, the type is
      // written down. Capture records the declared structure directly: each
      // field's annotation becomes a node carrying that annotation's shape, so
      // a declared `a: int` produces exactly what an inferred `a: 1` would.
      // Everything downstream (record resolution, field select) then works on
      // a declared type without knowing it was declared rather than inferred.
      NodeKind::Type { params, body, .. } => {
        // Params first: a body reference to `T` resolves to the hub the param
        // binds, so that hub must already carry its param shape by the time
        // the body walks over it.
        let ps = self.params(params);
        let items: Vec<AstId> = body.items.to_vec();
        // The BODY decides the flavour, not the keyword: named entries make a
        // record, bare ones a tuple. A record is a named tuple -- same
        // primitive, names sugar over positions -- which is why one keyword
        // covers both.
        if items.iter().any(|&i| matches!(self.kind(i), NodeKind::Arm { .. })) {
          let mut fields: Vec<String> = Vec::new();
          for item in items {
            // `a: int` -- an Arm whose lhs is the field name and whose body is
            // the annotation.
            let NodeKind::Arm { lhs, body, .. } = self.kind(item).clone() else { continue };
            let NodeKind::Ident(field) = self.kind(lhs) else { continue };
            let field = field.to_string();
            let Some(&ann) = body.items.first() else { continue };
            let slot = self.annotation(ann);
            self.edge(slot, me, EdgeKind::Field(field.clone()), item);
            fields.push(field);
          }
          self.shape(me, Shape::Rec(KeyExpr { terms: vec![KeyTerm::Known(fields)] }), id);
        } else {
          // `type: int, str` -- each entry is one position's type.
          let n = items.len() as u32;
          for (pos, item) in items.into_iter().enumerate() {
            let slot = self.annotation(item);
            self.edge(slot, me, EdgeKind::Elem(pos as u32), item);
          }
          self.shape(me, Shape::Seq(SizeExpr { terms: vec![SizeTerm::Known(n)] }), id);
        }
        self.declared.push((me, ps));
        me
      }

      // A `union:` declaration is an OPEN structural union -- it references
      // existing types rather than minting anything. Each member flows into
      // the declaration exactly as the arms of a match do, so resolve's
      // existing "several inflows are a union" rule covers it: capture records
      // the alternatives and declines to join them, as ever.
      NodeKind::Union { params, body, .. } => {
        let ps = self.params(params);
        let items: Vec<AstId> = body.items.to_vec();
        for item in items {
          // A member is a type EXPRESSION, so a scalar name means the scalar
          // type -- the same reading a field annotation gets.
          let member = self.annotation(item);
          self.edge(member, me, EdgeKind::Flow, item);
        }
        self.declared.push((me, ps));
        me
      }

      // An `enum:` declaration is a CLOSED sum that MINTS a nominal type per
      // case. A case is a name plus the structure its payload carries:
      // nullary (`None` -- a singleton, nothing to construct), positional
      // (`Some int`), or keyed (`Bar {a: int}`). Membership is subtyping, so
      // the enum is the union of its cases; each case keeps its own identity
      // under the enum's namespace, which is what lets two enums both mint a
      // `Some`.
      NodeKind::Enum { params, body, .. } => {
        let ps = self.params(params);
        let items: Vec<AstId> = body.items.to_vec();
        for item in items {
          match self.kind(item).clone() {
            // `Some int` / `Ni int, str` / `Bar {a: int}` -- the head names
            // the case, the args are its payload.
            NodeKind::Apply { func, args } => {
              let NodeKind::Ident(name) = self.kind(func) else { continue };
              let name = name.to_string();
              let payload = self.case_payload(&args, item);
              self.edge(payload, me, EdgeKind::Case(name), item);
            }
            // `None` -- nullary, so there is no payload node to point at. The
            // case node stands for the singleton itself.
            NodeKind::Ident(name) => {
              let name = name.to_string();
              let case = NodeRef::Expr(item);
              self.edge(case, me, EdgeKind::Case(name), item);
            }
            _ => {}
          }
        }
        self.declared.push((me, ps));
        me
      }

      NodeKind::Member { lhs, rhs, .. } => {
        let src = self.expr(lhs);
        // `r.x` demands field x; `t.(i)` demands position i -- each a lower
        // bound on the source, recorded as a select slice (by name for a
        // record, by index for a positional). A signed literal index counts
        // from the end, mirroring a destructure's back-anchored leaves.
        match self.kind(rhs) {
          NodeKind::Ident(field) => {
            let field = field.to_string();
            self.edge(src, me, EdgeKind::Slice(Slice::Select(Keys::Names(vec![field]))), id);
          }
          _ if self.int_index(rhs).is_some() => {
            let idx = self.int_index(rhs).unwrap();
            self.edge(src, me, EdgeKind::Slice(Slice::Select(Keys::Indices(vec![idx]))), id);
          }
          // `t.(a..b)` takes a RUN of positions, so the target is a sub-tuple
          // rather than one element's type. The bounds are recorded as
          // written -- which positions they span depends on the source's size
          // when the range is open-ended, and that is resolve's to work out.
          _ if self.range_index(rhs).is_some() => {
            let span = self.range_index(rhs).unwrap();
            self.edge(src, me, EdgeKind::Slice(Slice::Span(span)), id);
          }
          _ => {
            self.expr(rhs);
            self.edge(src, me, EdgeKind::Flow, id);
          }
        }
        me
      }

      // An operator is a protocol dispatch, so its operands are ARGUMENTS to
      // an impl, not values that reach the result. They are recorded as args
      // -- which is what they are, and what a later impl-set query will need
      // -- and nothing flows into the result node.
      //
      // A `Flow` edge here would say the result IS one of the operands, and
      // resolve would union them: `a / 2` would type as "either operand's
      // type", which no division yields (fink's `/` on two ints is a float).
      // Nothing in a single file can say what the result is -- that needs the
      // impl, which lives in the preamble, which is multi-module -- so the
      // result stays WIDE, the honest answer, rather than a fabricated one.
      //
      // INCOMPLETE: the op's IDENTITY is dropped, and it should not be. The
      // result is a type-level application of the protocol to its operands
      // (`OpDiv T, int`), which says how the answer is found rather than only
      // that it is unknown -- and which is what lets `a / 2 / 3` chain and
      // what constrains T to implement the protocol at all. Recording it needs
      // a node for the protocol: an operator is a call whose callee is one,
      // but a protocol is not a value in scope for a `Callee` edge to reach.
      NodeKind::InfixOp { lhs, rhs, .. } => {
        let l = self.expr(lhs);
        let r = self.expr(rhs);
        self.edge(l, me, EdgeKind::Arg(0), id);
        self.edge(r, me, EdgeKind::Arg(1), id);
        me
      }

      NodeKind::UnaryOp { operand, .. } => {
        let v = self.expr(operand);
        self.edge(v, me, EdgeKind::Arg(0), id);
        me
      }

      NodeKind::PostfixOp { lhs, .. } => {
        let v = self.expr(lhs);
        self.edge(v, me, EdgeKind::Arg(0), id);
        me
      }

      // `a > b > c` — every operand reaches the result through a chain of
      // protocol dispatches. Not recursing here would silently swallow real
      // uses: `fn a: 1 < a < 3` would record no reference to `a` at all.
      NodeKind::ChainedCmp(parts) => {
        for p in parts.iter() {
          if let crate::passes::ast::CmpPart::Operand(n) = p {
            let v = self.expr(*n);
            self.edge(v, me, EdgeKind::Flow, id);
          }
        }
        me
      }

      // `x?` — the value passes through; the failure path is a control-flow
      // fact, not a flow one.
      NodeKind::Try(inner) => {
        let v = self.expr(inner);
        self.edge(v, me, EdgeKind::Flow, id);
        me
      }

      // `a | b | c` means `c(b(a))` — each segment after the first is a CALL
      // taking the previous segment's value as its argument. Recording it as a
      // plain flow would say the value BECOMES the function, losing the call
      // relation entirely, so it goes through the same construct as Apply.
      NodeKind::Pipe(exprs) => {
        let mut prev: Option<NodeRef> = None;
        for (i, &seg) in exprs.items.iter().enumerate() {
          match prev {
            None => prev = Some(self.expr(seg)),
            Some(arg) => {
              let f = self.expr(seg);
              // Each stage's result is its own node — the last one is the
              // pipe's value.
              let out = if i == exprs.items.len() - 1 { me } else { self.anon() };
              self.call(f, &[(arg, seg)], out, seg);
              prev = Some(out);
            }
          }
        }
        me
      }

      // Inert here, each for its own reason:
      //   Wildcard  — binds nothing.
      //   Partial   — desugar has already rewritten every `?` into a fn.
      //   Token     — punctuation, not a value.
      //   Spread    — only meaningful inside a literal or pattern, whose
      //               walker reads it directly rather than recursing here.
      //   Block     — `ƒink:`/`ƒtok:` bodies are opaque source text.
      //   Patterns  — reached only via Fn/Arm, which walk their items.
      //   NamedValue / KeyValue / Arm — reached only via their container.
      //   Bind / BindRight — statements; `stmt` owns them.
      // Listing these explicitly rather than using `_` means a NEW node kind
      // fails to compile here instead of being silently dropped forever.
      NodeKind::Wildcard
      | NodeKind::Partial
      | NodeKind::Token(_)
      | NodeKind::Spread { .. }
      | NodeKind::Block { .. }
      | NodeKind::Patterns(_)
      | NodeKind::NamedValue { .. }
      | NodeKind::KeyValue { .. }
      | NodeKind::Arm { .. }
      | NodeKind::Bind { .. }
      | NodeKind::BindRight { .. }
      | NodeKind::Module { .. } => me,
    }
  }

  /// Record a call: `callee` applied to `args`, producing `site`.
  ///
  /// The call SITE is the node everything attaches to, never the callee's hub.
  /// A call constructs an arg-tuple (supply) and the callee's param list
  /// destructures it (demand) — the same slice algebra, from opposite ends —
  /// so each arg attaches by POSITION and the callee is named separately.
  ///
  /// This is what keeps call sites as alternatives. Every site is its own node
  /// reaching the same params, unjoined and individually blamed, which is what
  /// meet-over-callers reads and what makes an arity conflict detectable with
  /// both ends. Flowing args into the callee instead would lose their
  /// position, lose which site they came from, and conflate the arguments with
  /// the function itself — a join, and by the rule, unrecoverable.
  fn call(&mut self, callee: NodeRef, args: &[(NodeRef, AstId)], site: NodeRef, origin: AstId) {
    self.edge(callee, site, EdgeKind::Callee, origin);
    for (i, &(arg, arg_origin)) in args.iter().enumerate() {
      self.edge(arg, site, EdgeKind::Arg(i as u32), arg_origin);
    }
  }

  /// A statement in value position (an arm/fn body's last expression).
  fn stmt_value(&mut self, id: AstId) -> NodeRef {
    match self.kind(id).clone() {
      NodeKind::Bind { lhs, rhs, .. } => {
        self.bind(lhs, rhs, id);
        NodeRef::Expr(id)
      }
      NodeKind::BindRight { lhs, rhs, .. } => {
        self.bind(rhs, lhs, id);
        NodeRef::Expr(id)
      }
      _ => self.expr(id),
    }
  }

  /// `{a: 1, b: 2}` / `{..r, c: 3}` / `{c: 3, ..r}`.
  ///
  /// Terms are recorded IN SOURCE ORDER. Order is not layout — layout is a
  /// property of the resolved key set. Order is UPDATE PRECEDENCE: later
  /// wins. `{..r, c: 3}` where r has c is the update form (same key set, only
  /// a value moves); `{c: 3, ..r}` writes c and then spreads r over it, so
  /// the write is dead if r has c. Keeping the order is what lets resolve say
  /// so.
  fn rec_literal(&mut self, items: &Exprs<'src>, me: NodeRef, id: AstId) {
    let mut terms: Vec<KeyTerm> = Vec::new();
    let mut pending: Vec<String> = Vec::new();

    for &item in items.items.iter() {
      match self.kind(item).clone() {
        // `{foo}` — shorthand for `{foo: foo}`.
        NodeKind::Ident(name) => {
          let v = self.expr(item);
          self.edge(v, me, EdgeKind::Field(name.to_string()), item);
          pending.push(name.to_string());
        }

        NodeKind::NamedValue { name, value, .. } => {
          let NodeKind::Ident(field) = self.kind(name) else { continue };
          let field = field.to_string();
          let v = self.expr(value);
          self.edge(v, me, EdgeKind::Field(field.clone()), item);
          pending.push(field);
        }

        // A computed key supplies a field whose name nobody can read here, so
        // the key set is genuinely open — recording nothing would leave it
        // looking closed, and resolve would reject an access the computed key
        // may well supply.
        NodeKind::KeyValue { key, value, .. } => {
          self.expr(key);
          let v = self.expr(value);
          self.edge(v, me, EdgeKind::Flow, item);
          if !pending.is_empty() {
            terms.push(KeyTerm::Known(std::mem::take(&mut pending)));
          }
          terms.push(KeyTerm::Open);
        }

        NodeKind::Spread { inner: Some(src), .. } => {
          if !pending.is_empty() {
            terms.push(KeyTerm::Known(std::mem::take(&mut pending)));
          }
          let s = self.expr(src);
          self.edge(s, me, EdgeKind::Spread, item);
          terms.push(KeyTerm::KeysOf(s));
        }

        _ => {}
      }
    }

    if !pending.is_empty() {
      terms.push(KeyTerm::Known(pending));
    }

    self.shape(me, Shape::Rec(KeyExpr { terms }), id);
  }

  /// `[1, 2]` / `[1, 2, ..xs]`.
  ///
  /// The size is a symbolic sum, never a count-with-a-verdict. Whether this
  /// is a tuple or a list is not asked here: it is whether the expression
  /// pins, which is resolve's read. `[1,2]` pins trivially (one Known term);
  /// `[1,2,..xs]` pins iff xs does, and xs may itself spread — so it chains.
  /// The payload of an enum case, as a node carrying its structure. A case
  /// reuses the whole product body grammar, so its payload is read the way a
  /// `type:` body is: a lone record is keyed (`Bar {a: int}`), anything else
  /// is positional (`Some int`, `Ni int, str`) -- a 1-tuple being just the
  /// one-element case of that, not a special form.
  fn case_payload(&mut self, args: &Exprs<'src>, item: AstId) -> NodeRef {
    if let [arg] = *args.items.as_ref()
      && let NodeKind::LitRec { items, .. } = self.kind(arg).clone()
    {
      // A keyed payload is a TYPE body wearing rec-literal syntax: `a: int`
      // names a field and its type, not a field and a value, so each entry is
      // read as an annotation the way a `type:` field is.
      let me = NodeRef::Expr(arg);
      let entries: Vec<AstId> = items.items.to_vec();
      let mut fields: Vec<String> = Vec::new();
      for entry in entries {
        let NodeKind::NamedValue { name, value, .. } = self.kind(entry).clone() else { continue };
        let NodeKind::Ident(field) = self.kind(name) else { continue };
        let field = field.to_string();
        let slot = self.annotation(value);
        self.edge(slot, me, EdgeKind::Field(field.clone()), entry);
        fields.push(field);
      }
      self.shape(me, Shape::Rec(KeyExpr { terms: vec![KeyTerm::Known(fields)] }), arg);
      return me;
    }

    let me = NodeRef::Expr(item);
    let elems: Vec<AstId> = args.items.to_vec();
    for (pos, elem) in elems.into_iter().enumerate() {
      let v = self.annotation(elem);
      self.edge(v, me, EdgeKind::Elem(pos as u32), elem);
    }
    let n = args.items.len() as u32;
    self.shape(me, Shape::Seq(SizeExpr { terms: vec![SizeTerm::Known(n)] }), item);
    me
  }

  fn seq_literal(&mut self, items: &Exprs<'src>, me: NodeRef, id: AstId) {
    let mut terms: Vec<SizeTerm> = Vec::new();
    let mut known: u32 = 0;
    let mut pos: u32 = 0;

    for &item in items.items.iter() {
      match self.kind(item).clone() {
        NodeKind::Spread { inner: Some(src), .. } => {
          if known > 0 {
            terms.push(SizeTerm::Known(known));
            known = 0;
          }
          let s = self.expr(src);
          self.edge(s, me, EdgeKind::Spread, item);
          terms.push(SizeTerm::SizeOf(s));
        }
        _ => {
          let v = self.expr(item);
          self.edge(v, me, EdgeKind::Elem(pos), item);
          pos += 1;
          known += 1;
        }
      }
    }

    if known > 0 {
      terms.push(SizeTerm::Known(known));
    }

    self.shape(me, Shape::Seq(SizeExpr { terms }), id);
  }
}
