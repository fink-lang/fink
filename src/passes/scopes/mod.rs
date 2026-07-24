//! Scope analysis pass — AST-level name resolution.
//!
//! Walks the AST and builds a scope graph:
//! - Each scope has a parent link, kind, and ordered bindings.
//! - Every identifier reference resolves to the AstId of its binding.
//! - Module-level bindings are mutually recursive (forward refs allowed).
//! - Fn body bindings are sequential (visible to subsequent siblings only).
//!
//! The scope graph survives as `PropGraph`s for use by the CPS transform,
//! lifting, and codegen. The CPS transform uses it to emit
//! `Ref::Synth(target_cps_id)` instead of `Ref::Name`, so lifting can
//! rearrange the tree without breaking scope resolution.
//!
//! See `name-resolution-design.md` next to this module for the full design.

use crate::ast::{Ast, AstId, NodeKind};
use crate::propgraph::PropGraph;

// ---------------------------------------------------------------------------
// Typed IDs
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScopeId(pub u32);

impl std::fmt::Debug for ScopeId {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(f, "S{}", self.0)
  }
}

impl From<ScopeId> for usize { fn from(id: ScopeId) -> usize { id.0 as usize } }
impl From<usize> for ScopeId { fn from(n: usize) -> ScopeId { ScopeId(n as u32) } }

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct BindId(pub u32);

impl std::fmt::Debug for BindId {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(f, "B{}", self.0)
  }
}

impl From<BindId> for usize { fn from(id: BindId) -> usize { id.0 as usize } }
impl From<usize> for BindId { fn from(n: usize) -> BindId { BindId(n as u32) } }

// ---------------------------------------------------------------------------
// Scope kinds
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeKind {
  /// Module level — all bindings mutually recursive.
  Module,
  /// Function body — sequential bindings.
  Fn,
  /// Match arm — pattern bindings visible in arm body.
  Arm,
  /// Type-declaration body — generic params bind, body resolves type
  /// references. The keyword ("type"/"enum"/"union") is carried for display.
  Type(&'static str),
}

// ---------------------------------------------------------------------------
// Scope graph data
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ScopeInfo {
  pub kind: ScopeKind,
  pub parent: Option<ScopeId>,
  /// AstId of the node that created this scope (Fn node, Module node, Arm node).
  pub ast_id: AstId,
}

/// Where a binding comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindOrigin {
  Ast(AstId),
  Builtin(u32),
}

#[derive(Clone, Debug)]
pub struct BindInfo {
  pub scope: ScopeId,
  pub name: String,
  pub origin: BindOrigin,
  pub vis: Visibility,
}

/// How far a binding's name reaches.
///
/// Scoping and module visibility are one axis, not two: a name is reachable
/// from its own body, from its module, from its package, or from anywhere.
/// The first two are lexical and answered by the scope tree; the last two are
/// the module boundary, and are what `pub` selects between.
///
/// The package boundary is read off the importer's path spelling — a relative
/// import (`./set.fnk`) can only name a file inside the same package, an
/// absolute one (`std/set.fnk`) always crosses out of one — so nothing needs
/// declaring for this to be decidable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Visibility {
  /// Below module level. Never leaves the module.
  #[default]
  Local,
  /// Module level. Reachable by a relative import, i.e. from inside the
  /// same package. The default for a top-level binding.
  Package,
  /// Marked `pub`. Reachable by an absolute import, i.e. from anywhere.
  Public,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefKind {
  /// Normal reference — binding already in scope.
  Ref,
  /// Forward reference — binding later in same module scope (mutual recursion).
  FwdRef,
  /// Self-reference — fn references its own binding.
  SelfRef,
  /// Unresolved — no binding found in any scope.
  Unresolved,
}

#[derive(Clone, Debug)]
pub struct RefInfo {
  pub kind: RefKind,
  pub name: String,
  pub bind_id: BindId,
  /// How many scope levels up the binding is (0 = same scope).
  pub depth: u32,
  pub ast_id: AstId,
}

// ---------------------------------------------------------------------------
// Result of scope analysis
// ---------------------------------------------------------------------------

/// An event in a scope — binding, reference, or child scope, in source order.
#[derive(Clone, Debug)]
pub enum ScopeEvent {
  Bind(BindId),
  Ref(RefInfo),
  ChildScope(ScopeId),
}

pub struct ScopeResult {
  pub scopes: PropGraph<ScopeId, ScopeInfo>,
  pub binds: PropGraph<BindId, BindInfo>,
  /// For each AST node that is a reference, which BindId does it resolve to.
  pub resolution: PropGraph<AstId, Option<BindId>>,
  /// Events per scope in source order — bindings, refs, and child scopes interleaved.
  pub scope_events: PropGraph<ScopeId, Vec<ScopeEvent>>,
}

// ---------------------------------------------------------------------------
// Analysis context (mutable during walk)
// ---------------------------------------------------------------------------

struct Ctx<'src> {
  scopes: PropGraph<ScopeId, ScopeInfo>,
  binds: PropGraph<BindId, BindInfo>,
  resolution: PropGraph<AstId, Option<BindId>>,
  scope_events: PropGraph<ScopeId, Vec<ScopeEvent>>,
  /// Name → BindId lookup stack. Each scope pushes its bindings; pop on exit.
  /// For module scopes, all bindings are pre-registered before walking bodies.
  name_stack: Vec<(String, BindId, ScopeId)>,
  /// Track which AstId is being defined (for self_ref detection).
  current_bind_ast_id: Option<AstId>,
  /// Prelude names — always available, checked as fallback in resolve.
  builtins: Vec<String>,
  _src: std::marker::PhantomData<&'src ()>,
}

impl<'src> Ctx<'src> {
  fn new(node_count: usize) -> Self {
    Self {
      scopes: PropGraph::new(),
      binds: PropGraph::new(),
      resolution: PropGraph::with_size(node_count, None),
      scope_events: PropGraph::new(),
      name_stack: Vec::new(),
      current_bind_ast_id: None,
      builtins: Vec::new(),
      _src: std::marker::PhantomData,
    }
  }

  fn push_scope(&mut self, kind: ScopeKind, parent: Option<ScopeId>, ast_id: AstId) -> ScopeId {
    let id = self.scopes.push(ScopeInfo { kind, parent, ast_id });
    self.scope_events.push(Vec::new());
    if let Some(pid) = parent {
      self.scope_events.get_mut(pid).push(ScopeEvent::ChildScope(id));
    }
    id
  }

  /// A binding's default reach, from the scope it lands in. Module-level
  /// bindings are `Package`; everything nested is `Local`. `pub` overrides
  /// this to `Public` — nothing else does.
  fn default_vis(&self, scope: ScopeId) -> Visibility {
    match self.scopes.get(scope).kind {
      ScopeKind::Module => Visibility::Package,
      _ => Visibility::Local,
    }
  }

  fn push_bind(&mut self, scope: ScopeId, name: &str, origin: BindOrigin, vis: Visibility) -> BindId {
    let id = self.binds.push(BindInfo {
      scope,
      name: name.to_string(),
      origin,
      vis,
    });
    self.scope_events.get_mut(scope).push(ScopeEvent::Bind(id));
    self.name_stack.push((name.to_string(), id, scope));
    id
  }

  /// Pre-register a binding for mutual recursion (module scope).
  /// Adds to name_stack for resolution but does NOT emit a bind event —
  /// the event is emitted later when the binding is encountered during walk.
  fn pre_register_bind(&mut self, scope: ScopeId, name: &str, origin: BindOrigin, vis: Visibility) -> BindId {
    let id = self.binds.push(BindInfo {
      scope,
      name: name.to_string(),
      origin,
      vis,
    });
    self.name_stack.push((name.to_string(), id, scope));
    id
  }

  /// Check whether a binding with the given AstId origin has already been
  /// registered (via pre_register_bind or push_bind). Used by walk_stmts'
  /// up-front mutual-rec pre-register to avoid double-registering when
  /// walk_node later visits the Bind node.
  fn bind_pre_registered(&self, ast_id: AstId) -> bool {
    for i in 0..self.binds.len() {
      let bid = BindId(i as u32);
      if self.binds.get(bid).origin == BindOrigin::Ast(ast_id) {
        return true;
      }
    }
    false
  }

  /// Emit a bind event for a pre-registered binding (found by AstId).
  /// Returns true if the binding was found (pre-registered), false otherwise.
  fn emit_bind_event(&mut self, scope: ScopeId, ast_id: AstId) -> bool {
    for i in 0..self.binds.len() {
      let bid = BindId(i as u32);
      if self.binds.get(bid).origin == BindOrigin::Ast(ast_id) {
        self.scope_events.get_mut(scope).push(ScopeEvent::Bind(bid));
        return true;
      }
    }
    false
  }

  /// Resolve a name reference. Walk the name stack from top (innermost) to bottom.
  fn resolve(&mut self, name: &str, ref_ast_id: AstId, current_scope: ScopeId) {
    // Search from most recent binding backward.
    for i in (0..self.name_stack.len()).rev() {
      let (bind_name, bind_id, bind_scope) = &self.name_stack[i];
      if bind_name == name {
        let bind_id = *bind_id;
        let bind_scope = *bind_scope;

        // Compute depth (how many scope levels up).
        let depth = self.scope_depth(current_scope, bind_scope);

        // Determine ref kind.
        let is_module_fwd = self.scopes.get(bind_scope).kind == ScopeKind::Module
          && self.is_forward_ref(bind_id, ref_ast_id, bind_scope);

        let kind = if is_module_fwd && depth == 0 {
          // Forward ref at module level (depth 0) — value not yet available.
          // Only fn bodies (depth > 0) can forward-ref module bindings.
          break; // fall through to unresolved
        } else if self.current_bind_ast_id.is_some_and(|id| self.binds.get(bind_id).origin == BindOrigin::Ast(id)) {
          RefKind::SelfRef
        } else if is_module_fwd {
          RefKind::FwdRef
        } else {
          RefKind::Ref
        };

        self.resolution.set(ref_ast_id, Some(bind_id));
        self.scope_events.get_mut(current_scope).push(ScopeEvent::Ref(RefInfo {
          kind,
          name: name.to_string(),
          bind_id,
          depth,
          ast_id: ref_ast_id,
        }));
        return;
      }
    }
    // Check builtins.
    if self.builtins.iter().any(|n| n == name) {
      // Find or create the BindId for this builtin.
      let bind_id = self.find_or_create_builtin_bind(name, current_scope);
      self.resolution.set(ref_ast_id, Some(bind_id));
      self.scope_events.get_mut(current_scope).push(ScopeEvent::Ref(RefInfo {
        kind: RefKind::Ref,
        name: name.to_string(),
        bind_id,
        depth: 0,
        ast_id: ref_ast_id,
      }));
      return;
    }
    // Unresolved.
    self.scope_events.get_mut(current_scope).push(ScopeEvent::Ref(RefInfo {
      kind: RefKind::Unresolved,
      name: name.to_string(),
      bind_id: BindId(u32::MAX),
      depth: 0,
      ast_id: ref_ast_id,
    }));
  }

  /// Raise the visibility of an already-bound module-level name to `Public`.
  /// Backs a standalone `pub foo` statement: `foo` must already be bound
  /// (a prior binding or an import) at module scope. Emits an `Unresolved`
  /// ref event if no such binding exists, matching how a value reference to
  /// an unbound name surfaces. Emits no `Ref` event -- `pub foo` is a
  /// visibility directive, not a value use.
  fn raise_vis_to_public(&mut self, name: &str, ast_id: AstId, scope: ScopeId) {
    for i in (0..self.name_stack.len()).rev() {
      let (bind_name, bind_id, bind_scope) = &self.name_stack[i];
      if bind_name == name && self.scopes.get(*bind_scope).kind == ScopeKind::Module {
        let bind_id = *bind_id;
        self.binds.get_mut(bind_id).vis = Visibility::Public;
        self.resolution.set(ast_id, Some(bind_id));
        return;
      }
    }
    self.scope_events.get_mut(scope).push(ScopeEvent::Ref(RefInfo {
      kind: RefKind::Unresolved,
      name: name.to_string(),
      bind_id: BindId(u32::MAX),
      depth: 0,
      ast_id,
    }));
  }

  /// Count how many scope levels from `from` up to `to`.
  fn scope_depth(&self, from: ScopeId, to: ScopeId) -> u32 {
    let mut depth = 0;
    let mut cur = from;
    while cur != to {
      if let Some(parent) = self.scopes.get(cur).parent {
        cur = parent;
        depth += 1;
      } else {
        break;
      }
    }
    depth
  }

  /// Check if a reference is a forward reference (ref appears before bind in source).
  /// For module scopes, we pre-register all bindings, so we check source position.
  fn is_forward_ref(&self, bind_id: BindId, ref_ast_id: AstId, _scope: ScopeId) -> bool {
    match self.binds.get(bind_id).origin {
      BindOrigin::Ast(bind_ast_id) => ref_ast_id.0 < bind_ast_id.0,
      BindOrigin::Builtin(_) => false,
    }
  }

  /// Remove bindings from name_stack that belong to the given scope.
  fn find_or_create_builtin_bind(&mut self, name: &str, scope: ScopeId) -> BindId {
    // Check if already created.
    for i in 0..self.binds.len() {
      let bid = BindId(i as u32);
      let info = self.binds.get(bid);
      if info.name == name && matches!(info.origin, BindOrigin::Builtin(_)) {
        return bid;
      }
    }
    // Create new.
    let idx = self.builtins.iter().position(|n| n == name).unwrap_or(0) as u32;
    // Prelude names are not module bindings — they are never exported, so
    // they carry no reach of their own regardless of the scope they surface in.
    self.binds.push(BindInfo {
      scope,
      name: name.to_string(),
      origin: BindOrigin::Builtin(idx),
      vis: Visibility::Local,
    })
  }

  fn pop_scope_binds(&mut self, scope: ScopeId) {
    self.name_stack.retain(|(_, _, s)| *s != scope);
  }

}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

/// Walk the scope events and collect every `RefKind::Unresolved` entry
/// as `(name, ast_id)`. Use the AstId to look up the Loc in the AST
/// for diagnostic rendering. Sorted by AstId order (which corresponds
/// roughly to source order), so callers can pick the earliest one if
/// they want a single error.
pub fn unresolved_refs(result: &ScopeResult) -> Vec<(String, crate::ast::AstId)> {
  let mut out: Vec<(String, crate::ast::AstId)> = Vec::new();
  // PropGraph indexes by scope id; walk all scopes.
  for scope_id in 0..result.scopes.len() {
    let sid = ScopeId(scope_id as u32);
    if let Some(events) = result.scope_events.try_get(sid) {
      for ev in events {
        if let ScopeEvent::Ref(r) = ev
          && r.kind == RefKind::Unresolved
        {
          out.push((r.name.clone(), r.ast_id));
        }
      }
    }
  }
  out.sort_by_key(|(_, ast_id)| ast_id.0);
  out
}

pub fn analyse<'src>(ast: &Ast<'src>, builtins: &[&str]) -> ScopeResult {
  let mut ctx = Ctx::new(ast.nodes.len());
  let module_scope = ctx.push_scope(ScopeKind::Module, None, ast.root);

  // Language builtins (always in scope) + caller-provided extras.
  ctx.builtins = ["import"].iter().chain(builtins.iter()).map(|s| s.to_string()).collect();

  // Phase 1: pre-register all module-level bindings (for mutual recursion).
  if let NodeKind::Module { exprs: items, .. } = &ast.nodes.get(ast.root).kind {
    let items: Vec<AstId> = items.items.to_vec();
    pre_register_binds(ast, &items, module_scope, &mut ctx);
  }

  // Phase 2: walk the tree and resolve references.
  if let NodeKind::Module { exprs: items, .. } = &ast.nodes.get(ast.root).kind {
    let items: Vec<AstId> = items.items.to_vec();
    walk_stmts(ast, &items, module_scope, &mut ctx);
  }

  ScopeResult {
    scopes: ctx.scopes,
    binds: ctx.binds,
    resolution: ctx.resolution,
    scope_events: ctx.scope_events,
  }
}

// ---------------------------------------------------------------------------
// Phase 1: pre-register module-level bindings
// ---------------------------------------------------------------------------

fn pre_register_binds<'src>(ast: &Ast<'src>, stmts: &[AstId], scope: ScopeId, ctx: &mut Ctx<'src>) {
  for &stmt_id in stmts {
    match &ast.nodes.get(stmt_id).kind {
      NodeKind::Bind { lhs, .. } => {
        let lhs = *lhs;
        pre_register_pattern_binds(ast, lhs, scope, ctx);
      }
      NodeKind::BindRight { rhs, .. } => {
        // `expr |= pat` at statement top — RHS is the binding pattern.
        let rhs = *rhs;
        pre_register_pattern_binds(ast, rhs, scope, ctx);
      }
      _ => {}
    }
  }
}

/// Find the binding Ident id from a simple bind LHS.
/// For `Ident` → returns the id itself.
/// For `InfixOp { lhs, .. }` (guard pattern like `a > 0`) → recurses into lhs.
/// For `Apply { func: Ident "pub", args: [inner] }` (modifier wrapper like
///   `pub foo = ...`) → recurses into the inner arg.
/// For complex patterns (LitSeq, LitRec, etc.) → returns None (handled separately).
fn binding_ident<'src>(ast: &Ast<'src>, id: AstId) -> Option<AstId> {
  match &ast.nodes.get(id).kind {
    NodeKind::Ident(_) => Some(id),
    NodeKind::InfixOp { lhs, .. } => {
      let lhs = *lhs;
      binding_ident(ast, lhs)
    }
    NodeKind::Apply { func, args } if args.items.len() == 1
      && matches!(ast.nodes.get(*func).kind, NodeKind::Ident("pub")) =>
    {
      let inner = args.items[0];
      binding_ident(ast, inner)
    }
    _ => None,
  }
}

/// Register bindings from the LHS of a bind pattern.
fn register_pattern_binds<'src>(ast: &Ast<'src>, id: AstId, scope: ScopeId, ctx: &mut Ctx<'src>) {
  register_pattern_binds_inner(ast, id, scope, ctx, false);
}

/// Emit bind events for the binding sites of an already-pre-registered pattern.
///
/// Module-scope bindings are pre-registered in phase 1 (no event); phase 2
/// emits the event once the RHS is walked. The Bind arm does this directly for
/// a single-Ident LHS, but a pattern LHS whose head is not an Ident -- an
/// application guard / nominal-pattern bind like `Foo a = ...` -- pre-registers
/// its args without a matching emit. This walks such a pattern and emits the
/// event for each binding-site Ident, mirroring the shapes
/// `register_pattern_binds_inner` treats as binds.
fn emit_pattern_bind_events<'src>(ast: &Ast<'src>, id: AstId, scope: ScopeId, ctx: &mut Ctx<'src>) {
  match &ast.nodes.get(id).kind {
    NodeKind::Ident(_) | NodeKind::SynthIdent(_) => {
      ctx.emit_bind_event(scope, id);
    }
    NodeKind::Apply { args, .. } => {
      for &arg_id in args.items.iter() {
        emit_pattern_bind_events(ast, arg_id, scope, ctx);
      }
    }
    NodeKind::InfixOp { lhs, .. } => emit_pattern_bind_events(ast, *lhs, scope, ctx),
    NodeKind::Group { inner, .. } => emit_pattern_bind_events(ast, *inner, scope, ctx),
    _ => {}
  }
}

fn pre_register_pattern_binds<'src>(ast: &Ast<'src>, id: AstId, scope: ScopeId, ctx: &mut Ctx<'src>) {
  register_pattern_binds_inner(ast, id, scope, ctx, true);
}

fn register_pattern_binds_inner<'src>(ast: &Ast<'src>, id: AstId, scope: ScopeId, ctx: &mut Ctx<'src>, pre_register: bool) {
  let vis = ctx.default_vis(scope);
  register_pattern_binds_vis(ast, id, scope, ctx, pre_register, vis);
}

/// As `register_pattern_binds_inner`, but with an explicit leaf visibility --
/// used to propagate `Public` down from a `pub` marker. Every recursive arm
/// carries `vis` forward unchanged; only the `pub` head raises it.
fn register_pattern_binds_vis<'src>(
  ast: &Ast<'src>,
  id: AstId,
  scope: ScopeId,
  ctx: &mut Ctx<'src>,
  pre_register: bool,
  vis: Visibility,
) {
  // Clone the kind for match to avoid holding a borrow of `ast` across recursive calls.
  let kind = ast.nodes.get(id).kind.clone();
  match kind {
    NodeKind::Ident(name) => {
      let origin = BindOrigin::Ast(id);
      if pre_register {
        ctx.pre_register_bind(scope, name, origin, vis);
      } else {
        ctx.push_bind(scope, name, origin, vis);
      }
    }
    NodeKind::SynthIdent(n) => {
      let name = format!("·$_{n}");
      let origin = BindOrigin::Ast(id);
      if pre_register {
        ctx.pre_register_bind(scope, &name, origin, vis);
      } else {
        ctx.push_bind(scope, &name, origin, vis);
      }
    }
    // Destructuring patterns: [a, b] = ..., {x, y} = ...
    //
    // Leaves register through the EMITTING (`pre_register = false`) path
    // regardless of the incoming flag -- a destructure's binds emit their
    // event during the phase-1 walk, not phase 2. Preserve that, carrying vis.
    NodeKind::LitSeq { items, .. } | NodeKind::LitRec { items, .. }
    | NodeKind::Patterns(items) => {
      for &item_id in items.items.iter() {
        register_pattern_binds_vis(ast, item_id, scope, ctx, false, vis);
      }
    }
    NodeKind::Spread { inner: Some(inner_id), .. } => {
      register_pattern_binds_vis(ast, inner_id, scope, ctx, false, vis);
    }
    NodeKind::Bind { lhs, rhs, .. } => {
      // Substructure-bind in pattern: `{foo = spam: {bar}}` / `[foo = [bar]]` —
      // lhs binds the matched value, rhs is the sub-pattern (which introduces its
      // own binds). Left-mirror of BindRight.
      register_pattern_binds_vis(ast, lhs, scope, ctx, pre_register, vis);
      register_pattern_binds_vis(ast, rhs, scope, ctx, pre_register, vis);
    }
    NodeKind::BindRight { lhs, rhs, .. } => {
      // `foo |= [bar, spam]` — lhs binds the whole value, rhs destructures it.
      register_pattern_binds_vis(ast, lhs, scope, ctx, pre_register, vis);
      register_pattern_binds_vis(ast, rhs, scope, ctx, pre_register, vis);
    }
    NodeKind::InfixOp { lhs, .. } => {
      // Guard pattern: `a > 0` — lhs holds the binding Ident; rhs is the guard value.
      // Only the lhs side introduces a binding.
      register_pattern_binds_vis(ast, lhs, scope, ctx, pre_register, vis);
    }
    // `pub <pattern>` — the userland marker that a binding is part of the
    // package's public API. It wraps the whole pattern; its leaves bind with
    // `Public` visibility. Distinguished from a guard / nominal pattern (below)
    // by the `pub` head.
    NodeKind::Apply { func, args }
      if matches!(ast.nodes.get(func).kind, NodeKind::Ident("pub"))
        && args.items.len() == 1 =>
    {
      register_pattern_binds_vis(ast, args.items[0], scope, ctx, pre_register, Visibility::Public);
    }
    NodeKind::Apply { args, .. } => {
      // Predicate/constructor pattern: `is_even y`, `Ok b`, `Foo{bar}` — func is
      // a reference, args are bindings.
      for &arg_id in args.items.iter() {
        register_pattern_binds_vis(ast, arg_id, scope, ctx, pre_register, vis);
      }
    }
    NodeKind::Group { inner, .. } => {
      // Parenthesized pattern: `(bool v) = x` / `(Foo bar) = x` — the parens
      // are the escape hatch keeping a typed destructure a bind; transparent
      // to binding registration, so recurse on the inner pattern.
      register_pattern_binds_vis(ast, inner, scope, ctx, pre_register, vis);
    }
    NodeKind::Arm { body, .. } => {
      // Record field rename pattern in a LitRec: `y: z` — lhs is the field key (a ref),
      // body items are the binding targets.
      for &item_id in body.items.iter() {
        register_pattern_binds_vis(ast, item_id, scope, ctx, pre_register, vis);
      }
    }
    NodeKind::NamedValue { value, .. } | NodeKind::KeyValue { value, .. } => {
      // Field rename pattern `{key: target}` / `{key = target}` — the key names
      // a field (not a bind); the value is the binding target.
      register_pattern_binds_vis(ast, value, scope, ctx, pre_register, vis);
    }
    NodeKind::StrTempl { children, .. } => {
      // String template pattern: `'prefix${capture}suffix'` — register binds from
      // non-LitStr children (the interpolation expressions).
      for &child_id in children.iter() {
        if !matches!(ast.nodes.get(child_id).kind, NodeKind::LitStr { .. }) {
          register_pattern_binds_vis(ast, child_id, scope, ctx, pre_register, vis);
        }
      }
    }
    _ => {}
  }
}

/// Walk guard expressions inside patterns for reference resolution.
/// Called after `register_pattern_binds` so that bindings are visible to guards.
///
/// Pattern nodes contain both binding sites (Ident) and guard expressions
/// (InfixOp rhs, Apply func). This function walks only the guard/expression
/// parts, skipping binding idents which are already registered.
fn walk_pattern_refs<'src>(ast: &Ast<'src>, id: AstId, scope: ScopeId, ctx: &mut Ctx<'src>) {
  let kind = ast.nodes.get(id).kind.clone();
  match kind {
    NodeKind::InfixOp { lhs, rhs, .. } => {
      // Guard pattern: `a > 0` or `a > 0 or a < 9`.
      // Both sides are expressions — walk them for ref resolution.
      // The binding ident (lhs leaf) resolves to itself (already registered).
      walk_node(ast, lhs, scope, ctx);
      walk_node(ast, rhs, scope, ctx);
    }
    NodeKind::Apply { func, args, .. } => {
      // Synthetic modifier wrapper from ast_desugar: `pub foo` is
      // `Apply(Ident "pub", [Ident foo])` — the head is a marker, not a
      // ref. Skip it; recurse only into the inner pattern.
      if matches!(ast.nodes.get(func).kind, NodeKind::Ident("pub"))
        && args.items.len() == 1
      {
        walk_pattern_refs(ast, args.items[0], scope, ctx);
        return;
      }
      // Predicate guard: `is_even y` — func is a reference.
      walk_node(ast, func, scope, ctx);
      // args contain bindings — recurse for nested guards.
      for &arg_id in args.items.iter() {
        walk_pattern_refs(ast, arg_id, scope, ctx);
      }
    }
    NodeKind::LitSeq { items, .. } | NodeKind::LitRec { items, .. }
    | NodeKind::Patterns(items) => {
      for &item_id in items.items.iter() {
        walk_pattern_refs(ast, item_id, scope, ctx);
      }
    }
    NodeKind::Bind { lhs, .. } => {
      walk_pattern_refs(ast, lhs, scope, ctx);
    }
    NodeKind::Arm { lhs, body, .. } => {
      // For rec-field-style Arms in destructure patterns:
      //   {key: pat}      -- lhs is Ident, the literal field name
      //   {(expr): pat}   -- lhs is computed (Group/etc), needs ref resolution
      // Plain idents in pattern position are field names, not refs.
      // Anything else is an expression to resolve normally.
      if matches!(ast.nodes.get(lhs).kind, NodeKind::Ident(_)) {
        walk_pattern_refs(ast, lhs, scope, ctx);
      } else {
        walk_node(ast, lhs, scope, ctx);
      }
      for &item_id in body.items.iter() {
        walk_pattern_refs(ast, item_id, scope, ctx);
      }
    }
    NodeKind::NamedValue { value, .. } => {
      // `{key: pat}` / `{key = pat}` rename — the ident key is a field name
      // (not a ref); the value is a pattern.
      walk_pattern_refs(ast, value, scope, ctx);
    }
    NodeKind::KeyValue { key, value, .. } => {
      // `{'s': pat}` / `{(expr): pat}` — the string/computed key needs ref
      // resolution; the value is a pattern.
      walk_node(ast, key, scope, ctx);
      walk_pattern_refs(ast, value, scope, ctx);
    }
    NodeKind::Spread { inner: Some(inner_id), .. } => {
      walk_pattern_refs(ast, inner_id, scope, ctx);
    }
    NodeKind::Group { inner, .. } => {
      // Parenthesized pattern: recurse so the inner type-head ref resolves.
      walk_pattern_refs(ast, inner, scope, ctx);
    }
    // Ident, Wildcard, literals — these are binding sites or values, not guard refs.
    _ => {}
  }
}

// ---------------------------------------------------------------------------
// Phase 2: walk and resolve
// ---------------------------------------------------------------------------

fn walk_stmts<'src>(ast: &Ast<'src>, stmts: &[AstId], scope: ScopeId, ctx: &mut Ctx<'src>) {
  // Pre-register simple-Ident bindings in non-module scopes so sibling fns
  // can forward-reference each other (mutual recursion at non-module scope).
  // Today fn-body bindings are otherwise sequential — the per-binding
  // pre-register in walk_node's Bind arm only covers self-reference, not
  // sibling references. Pre-registering up-front extends the same mutual-rec
  // semantics modules have to nested scopes.
  //
  // Restrictions:
  //   - non-module scopes only (module bindings are pre-registered in phase 1)
  //   - simple Ident LHS only (matches what self-ref pre-register does today)
  //   - bindings to fn-literal RHS only (avoid surprising people with eager
  //     pre-registration of `x = some_complex_expr; x = x + 1`-style code,
  //     and avoid breaking ordering semantics for value bindings)
  if ctx.scopes.get(scope).kind != ScopeKind::Module {
    for &stmt_id in stmts {
      if let NodeKind::Bind { lhs, rhs, .. } = &ast.nodes.get(stmt_id).kind {
        let (lhs, rhs) = (*lhs, *rhs);
        let is_fn_rhs = matches!(&ast.nodes.get(rhs).kind, NodeKind::Fn { .. });
        let is_ident_lhs = matches!(&ast.nodes.get(lhs).kind, NodeKind::Ident(_));
        if is_fn_rhs && is_ident_lhs {
          pre_register_pattern_binds(ast, lhs, scope, ctx);
        }
      }
    }
  }
  for &stmt_id in stmts {
    walk_node(ast, stmt_id, scope, ctx);
  }
}

/// Walk one member/field line of a `type` / `enum` / `union` body.
///
/// `is_enum` selects the constructor-minting semantics: in an `enum`, the
/// leading name of a member is a *declaration* (a minted constructor) that does
/// NOT leak as a lexical binding -- it is reached via `Enum.Some` / destructure
/// (a type-system concern), so the lexical-scopes pass treats it like a record
/// field name: not bound, not resolved. Only the payload is resolved as type
/// references. In `type`/`union`, field-label names are likewise declarations
/// (not resolved); everything else is a type reference.
fn walk_type_member<'src>(ast: &Ast<'src>, id: AstId, scope: ScopeId, ctx: &mut Ctx<'src>, is_enum: bool) {
  let kind = ast.nodes.get(id).kind.clone();
  match kind {
    // `..Foo` -- references the extended type.
    NodeKind::Spread { inner: Some(inner_id), .. } => walk_node(ast, inner_id, scope, ctx),
    NodeKind::Spread { inner: None, .. } => {}

    // Record field `name: T` -- `name` is a field label (a declaration, not a
    // reference); resolve only the type expression(s) in the body.
    NodeKind::Arm { lhs, body, .. } => {
      // A computed key (Group/expr) still needs resolution; a plain Ident
      // field name does not (mirrors LitRec key handling).
      if !matches!(ast.nodes.get(lhs).kind, NodeKind::Ident(_)) {
        walk_node(ast, lhs, scope, ctx);
      }
      for &stmt_id in body.items.iter() {
        walk_node(ast, stmt_id, scope, ctx);
      }
    }
    // Rec-payload field `Bar {a: T}` — the ident name is a field label (a
    // declaration, not resolved); resolve the type expression value.
    NodeKind::NamedValue { value, .. } => walk_node(ast, value, scope, ctx),
    NodeKind::KeyValue { key, value, .. } => {
      walk_node(ast, key, scope, ctx);
      walk_node(ast, value, scope, ctx);
    }

    // Enum constructor with a payload: `Some T`. The constructor name (func) is
    // a declaration that does not leak lexically -- skip it; resolve only the
    // payload args as type references.
    NodeKind::Apply { args, .. } if is_enum => {
      for &arg_id in args.items.iter() {
        walk_node(ast, arg_id, scope, ctx);
      }
    }

    // Nullary enum constructor `None`: a declaration, neither bound nor
    // resolved at the lexical-scopes level.
    NodeKind::Ident(_) | NodeKind::SynthIdent(_) if is_enum => {}

    // Function type `fn A, ...: R`. In type position the params are NOT binding
    // sites (as they are for a fn value) -- each is a type REFERENCE, same as the
    // result. Resolve params and result in the current type scope; do not create
    // a fn scope or register param binds.
    NodeKind::Fn { params, body, .. } => {
      // Params/result are type references regardless of enum context (a bare
      // ident here is a type name, never a nullary-constructor declaration), so
      // resolve with is_enum = false.
      if let NodeKind::Patterns(pat_items) = &ast.nodes.get(params).kind {
        let param_ids: Vec<AstId> = pat_items.items.to_vec();
        for param_id in param_ids {
          walk_type_member(ast, param_id, scope, ctx, false);
        }
      }
      for &stmt_id in body.items.iter() {
        walk_type_member(ast, stmt_id, scope, ctx, false);
      }
    }

    // type tuple positional / union member: a type reference (or
    // sub-expression to resolve).
    _ => walk_node(ast, id, scope, ctx),
  }
}

fn walk_node<'src>(ast: &Ast<'src>, id: AstId, scope: ScopeId, ctx: &mut Ctx<'src>) {
  // Clone the kind up front so we can freely call methods on ctx that would
  // otherwise conflict with a borrow of `ast`. NodeKind clone is cheap —
  // children are AstId (Copy), tokens are Copy, and only LitStr's String
  // and Module's url are owned heap data.
  let kind = ast.nodes.get(id).kind.clone();
  match kind {
    NodeKind::Bind { lhs, rhs, .. } => {
      // Track which binding we're defining (for self_ref detection).
      // `current_bind_ast_id` must point at the canonical inner Ident
      // (the bind's origin AstId) so wrappers (`pub`, guards, future
      // modifiers) don't hide it from the self-ref comparator.
      let prev_bind = ctx.current_bind_ast_id;
      if let Some(ident_id) = binding_ident(ast, lhs) {
        ctx.current_bind_ast_id = Some(ident_id);
      }
      // `is_ident_lhs` here is a syntactic check (used to decide whether
      // to pre-register for non-module mutual rec). Guards and `pub`-wrapped
      // LHS keep the existing behaviour: not pre-registered, registered
      // sequentially after RHS.
      let is_ident_lhs = matches!(&ast.nodes.get(lhs).kind, NodeKind::Ident(_));
      // Pre-register simple Ident LHS bindings in non-module scopes so the
      // RHS can self-reference (e.g. `inner = fn n: ...inner...`). Module
      // scope already pre-registers in phase 1.
      let pre_registered_non_module = if !is_ident_lhs
        || ctx.scopes.get(scope).kind == ScopeKind::Module
      {
        false
      } else if ctx.bind_pre_registered(lhs) {
        // walk_stmts already pre-registered this Ident-LHS / fn-RHS binding
        // for mutual recursion across siblings. Don't duplicate.
        true
      } else {
        pre_register_pattern_binds(ast, lhs, scope, ctx);
        true
      };
      // Walk RHS (evaluate the value expression).
      walk_node(ast, rhs, scope, ctx);
      ctx.current_bind_ast_id = prev_bind;
      if ctx.scopes.get(scope).kind == ScopeKind::Module || pre_registered_non_module {
        // Binding was pre-registered. Emit the event now (after RHS).
        // For Ident LHS: if not pre-registered (e.g. a nested Bind inside a RHS expression),
        // fall back to sequential registration.
        // For InfixOp LHS (guard pattern): emit event for the Ident inside.
        match binding_ident(ast, lhs) {
          // Single-Ident (or InfixOp / pub-wrapped) LHS: emit its one event,
          // falling back to sequential registration if it was not pre-registered
          // (e.g. a nested Bind inside a RHS expression).
          Some(ident_id) => {
            if !ctx.emit_bind_event(scope, ident_id) {
              register_pattern_binds(ast, lhs, scope, ctx);
            }
          }
          // Pattern LHS (destructure, or application guard / nominal-pattern
          // bind like `Foo a = ...`): its binding sites were pre-registered in
          // phase 1; emit their events now.
          None => emit_pattern_bind_events(ast, lhs, scope, ctx),
        }
      } else {
        // Non-module scope, non-Ident LHS (destructure pattern): register
        // sequentially after RHS evaluation.
        register_pattern_binds(ast, lhs, scope, ctx);
      }
      // Walk guard expressions in patterns for reference resolution.
      walk_pattern_refs(ast, lhs, scope, ctx);
    }

    NodeKind::Ident(name) => {
      // This is a reference — resolve it.
      ctx.resolve(name, id, scope);
    }

    NodeKind::SynthIdent(n) => {
      // Synthetic identifier reference — resolve by its synthetic name.
      let name = format!("·$_{n}");
      ctx.resolve(&name, id, scope);
    }

    NodeKind::Fn { params, body, .. } => {
      // Create a new fn scope.
      let fn_scope = ctx.push_scope(ScopeKind::Fn, Some(scope), id);

      // Register params as bindings in the fn scope, then resolve any
      // refs inside them — type tags (`fn Foo a:`) and predicate/guard
      // heads (`fn is_even a:`) are references, not binding sites, and
      // must resolve against the enclosing scopes (mirrors the
      // destructure-bind path which walks both).
      if let NodeKind::Patterns(pat_items) = &ast.nodes.get(params).kind {
        let param_ids: Vec<AstId> = pat_items.items.to_vec();
        for &param_id in param_ids.iter() {
          register_pattern_binds(ast, param_id, fn_scope, ctx);
        }
        for &param_id in param_ids.iter() {
          walk_pattern_refs(ast, param_id, fn_scope, ctx);
        }
      }

      // Walk body statements.
      let body_items: Vec<AstId> = body.items.to_vec();
      walk_stmts(ast, &body_items, fn_scope, ctx);

      // Pop fn scope bindings.
      ctx.pop_scope_binds(fn_scope);
    }

    NodeKind::Apply { func, args } => {
      // Standalone `pub foo` statement -- a module-level visibility directive
      // raising an already-bound name to `Public`. Only valid at module
      // scope; `foo` must be bound beforehand (a prior binding or an import).
      // Handled here (not the pattern path) because it stands as a whole
      // statement, not a bind LHS.
      if ctx.scopes.get(scope).kind == ScopeKind::Module
        && matches!(ast.nodes.get(func).kind, NodeKind::Ident("pub"))
        && args.items.len() == 1
        && let NodeKind::Ident(name) = ast.nodes.get(args.items[0]).kind
      {
        ctx.raise_vis_to_public(name, args.items[0], scope);
        return;
      }
      walk_node(ast, func, scope, ctx);
      for &arg_id in args.items.iter() {
        walk_node(ast, arg_id, scope, ctx);
      }
    }

    NodeKind::Module { exprs: items, .. } => {
      let items: Vec<AstId> = items.items.to_vec();
      walk_stmts(ast, &items, scope, ctx);
    }

    NodeKind::InfixOp { lhs, rhs, .. } => {
      walk_node(ast, lhs, scope, ctx);
      walk_node(ast, rhs, scope, ctx);
    }

    NodeKind::PostfixOp { lhs, .. } => {
      walk_node(ast, lhs, scope, ctx);
    }

    NodeKind::UnaryOp { operand, .. } => {
      walk_node(ast, operand, scope, ctx);
    }

    NodeKind::Match { subjects, arms, .. } => {
      for &subj_id in subjects.items.iter() {
        walk_node(ast, subj_id, scope, ctx);
      }
      for &arm_id in arms.items.iter() {
        walk_node(ast, arm_id, scope, ctx);
      }
    }

    NodeKind::Arm { lhs, body, .. } => {
      let arm_scope = ctx.push_scope(ScopeKind::Arm, Some(scope), id);
      // Register pattern bindings from the arm LHS.
      register_pattern_binds(ast, lhs, arm_scope, ctx);
      // Walk guard expressions in patterns for reference resolution.
      walk_pattern_refs(ast, lhs, arm_scope, ctx);
      // Walk body in arm scope.
      let body_items: Vec<AstId> = body.items.to_vec();
      walk_stmts(ast, &body_items, arm_scope, ctx);
      ctx.pop_scope_binds(arm_scope);
    }

    NodeKind::Pipe(items) => {
      for &item_id in items.items.iter() {
        walk_node(ast, item_id, scope, ctx);
      }
    }

    NodeKind::Group { inner, .. } => walk_node(ast, inner, scope, ctx),
    NodeKind::Try(inner) => walk_node(ast, inner, scope, ctx),
    NodeKind::Member { lhs, rhs, .. } => {
      walk_node(ast, lhs, scope, ctx);
      // Only walk rhs when it is not a plain Ident — an Ident rhs is a literal
      // field name key, not a binding reference.
      if !matches!(ast.nodes.get(rhs).kind, NodeKind::Ident(_)) {
        walk_node(ast, rhs, scope, ctx);
      }
    }
    NodeKind::Spread { inner: Some(inner_id), .. } => walk_node(ast, inner_id, scope, ctx),
    NodeKind::Spread { inner: None, .. } => {}
    NodeKind::ChainedCmp(parts) => {
      for part in parts.iter() {
        if let crate::ast::CmpPart::Operand(n) = part { walk_node(ast, *n, scope, ctx); }
      }
    }

    NodeKind::LitSeq { items, .. } => {
      for &item_id in items.items.iter() {
        walk_node(ast, item_id, scope, ctx);
      }
    }

    NodeKind::LitRec { items, .. } => {
      // Record-literal fields are NamedValue (ident key) / KeyValue (computed
      // or string key). These are value expressions, not pattern matches -- no
      // arm scope. The ident field name is a literal, not a reference; a
      // computed/string key and the value are resolved.
      for &item_id in items.items.iter() {
        match &ast.nodes.get(item_id).kind {
          NodeKind::NamedValue { value, .. } => walk_node(ast, *value, scope, ctx),
          NodeKind::KeyValue { key, value, .. } => {
            let (key, value) = (*key, *value);
            walk_node(ast, key, scope, ctx);
            walk_node(ast, value, scope, ctx);
          }
          _ => walk_node(ast, item_id, scope, ctx),
        }
      }
    }

    // A field node reached standalone (normally handled inside LitRec /
    // apply-args): the ident name is a literal key; resolve computed key + value.
    NodeKind::NamedValue { value, .. } => walk_node(ast, value, scope, ctx),
    NodeKind::KeyValue { key, value, .. } => {
      walk_node(ast, key, scope, ctx);
      walk_node(ast, value, scope, ctx);
    }

    NodeKind::Block { name, params, body, .. } => {
      walk_node(ast, name, scope, ctx);
      walk_node(ast, params, scope, ctx);
      // A `ƒink:` block's body is opaque source text (lowered to a string
      // literal of its verbatim source), not live code. Free names inside it
      // are part of the quoted source, not references to resolve -- so don't
      // walk the body, or they'd surface as bogus `unbound name` diagnostics.
      if matches!(ast.nodes.get(name).kind, NodeKind::Ident("ƒink")) {
        return;
      }
      let body_items: Vec<AstId> = body.items.to_vec();
      walk_stmts(ast, &body_items, scope, ctx);
    }

    // Type declarations. Generic params bind in a child scope so the body's
    // type expressions resolve against them. Body handling differs by keyword:
    //
    //   type:  fields. A record field `name: T` (Arm) declares `name` (not a
    //          reference) and references its type `T`. A tuple positional `T`
    //          is a type reference. `..Foo` references `Foo`.
    //   union: members are references to existing types.
    //   enum:  members MINT constructors -- the constructor name is a binding,
    //          its payload types are references.
    NodeKind::Type { params, body, .. }
    | NodeKind::Enum { params, body, .. }
    | NodeKind::Union { params, body, .. } => {
      let kw = match ast.nodes.get(id).kind {
        NodeKind::Type { .. } => "type",
        NodeKind::Enum { .. } => "enum",
        _ => "union",
      };
      let is_enum = kw == "enum";
      let type_scope = ctx.push_scope(ScopeKind::Type(kw), Some(scope), id);
      if let NodeKind::Patterns(pat_items) = &ast.nodes.get(params).kind {
        let param_ids: Vec<AstId> = pat_items.items.to_vec();
        for param_id in param_ids {
          register_pattern_binds(ast, param_id, type_scope, ctx);
        }
      }
      let body_items: Vec<AstId> = body.items.to_vec();
      for item_id in body_items {
        walk_type_member(ast, item_id, type_scope, ctx, is_enum);
      }
      ctx.pop_scope_binds(type_scope);
    }

    NodeKind::StrTempl { children, .. } | NodeKind::StrRawTempl { children, .. } => {
      for &child_id in children.iter() { walk_node(ast, child_id, scope, ctx); }
    }

    // Leaves — no children to walk.
    NodeKind::LitBool(_) | NodeKind::LitInt(_) | NodeKind::LitFloat(_)
    | NodeKind::LitDecimal(_) | NodeKind::LitStr { .. }
    | NodeKind::Partial | NodeKind::Wildcard | NodeKind::Token(_) | NodeKind::Patterns(_) => {}

    NodeKind::BindRight { lhs, rhs, .. } => {
      // Statement-level `expr |= pat`: lhs is the value expression, rhs is
      // the binding pattern. Mirrors the Bind arm with lhs/rhs swapped.
      let prev_bind = ctx.current_bind_ast_id;
      if let NodeKind::Ident(_) = &ast.nodes.get(rhs).kind {
        ctx.current_bind_ast_id = Some(rhs);
      }
      walk_node(ast, lhs, scope, ctx);
      ctx.current_bind_ast_id = prev_bind;
      if ctx.scopes.get(scope).kind == ScopeKind::Module {
        let needs_register = match binding_ident(ast, rhs) {
          Some(ident_id) => !ctx.emit_bind_event(scope, ident_id),
          None => false,
        };
        if needs_register {
          register_pattern_binds(ast, rhs, scope, ctx);
        }
      } else {
        register_pattern_binds(ast, rhs, scope, ctx);
      }
      walk_pattern_refs(ast, rhs, scope, ctx);
    }

  }
}

// ---------------------------------------------------------------------------
// Formatter — produces nested scope output for tests
// ---------------------------------------------------------------------------

/// Render the scope-analysis output for a source string. Backs the
/// `scope` host service (`fink/compile.fnk`) and the native scope test
/// files. Parses with the `test_block` AST-mode trigger (mirroring
/// `ast_debug` / `desugar_debug`), desugars, runs scope analysis, and
/// renders the nested scope tree via `format_result`.
pub fn scope_debug(src: &str) -> String {
  use crate::ast::parser::{parse_with_blocks, BlockMode};
  let ast = match parse_with_blocks(src, "test.fnk", &[("test_block", BlockMode::Ast)]) {
    Ok(ast) => ast,
    Err(e) => return format!("PARSE ERROR: {}", e.message),
  };
  match crate::passes::ast_desugar::apply(ast) {
    Ok(desugared) => format_result(&analyse(&desugared, &[])),
    Err(e) => format!("ERROR: {}", e.message),
  }
}

pub fn format_result(result: &ScopeResult) -> String {
  let mut out = String::new();
  if !result.scopes.is_empty() {
    format_scope(ScopeId(0), result, &mut out, 0);
  }
  // Trim trailing newline.
  while out.ends_with('\n') { out.pop(); }
  out
}

fn format_scope(scope_id: ScopeId, result: &ScopeResult, out: &mut String, indent: usize) {
  let info = result.scopes.get(scope_id);
  let kind_str = match info.kind {
    ScopeKind::Module => "module".to_string(),
    ScopeKind::Fn => "fn".to_string(),
    ScopeKind::Arm => "arm".to_string(),
    ScopeKind::Type(kw) => kw.to_string(),
  };

  write_indent(out, indent);
  // Empty scopes omit the trailing comma so the output re-parses as valid
  // fink syntax (a trailing comma with no following items is a parse error).
  let events = result.scope_events.get(scope_id);
  if events.is_empty() {
    out.push_str(&format!("scope {}, '{}'\n", info.ast_id.0, kind_str));
  } else {
    out.push_str(&format!("scope {}, '{}',\n", info.ast_id.0, kind_str));
  }
  // Events in source order — bindings, refs, and child scopes interleaved.
  for event in events {
    match event {
      ScopeEvent::Bind(bind_id) => {
        let bind = result.binds.get(*bind_id);
        write_indent(out, indent + 1);
        // Reach is rendered only when the name leaves the module. `local` is
        // the overwhelming majority and says nothing a reader cannot see from
        // the nesting, so printing it would bury the cases that matter.
        let vis = match bind.vis {
          Visibility::Local => "",
          Visibility::Package => ", pkg",
          Visibility::Public => ", pub",
        };
        match bind.origin {
          BindOrigin::Ast(ast_id) => {
            out.push_str(&format!("bind {}, '{}'{}\n", ast_id.0, bind.name, vis))
          }
          BindOrigin::Builtin(idx) => out.push_str(&format!("builtin {}, '{}'\n", idx, bind.name)),
        }
      }
      ScopeEvent::Ref(r) => {
        write_indent(out, indent + 1);
        if r.kind == RefKind::Unresolved {
          out.push_str(&format!("unresolved '{}'\n", r.name));
          continue;
        }
        let bind_origin = &result.binds.get(r.bind_id).origin;
        let kind_prefix = match r.kind {
          RefKind::Ref => "ref",
          RefKind::FwdRef => "fwd_ref",
          RefKind::SelfRef => "self_ref",
          RefKind::Unresolved => unreachable!(),
        };
        let origin_str = match bind_origin {
          BindOrigin::Ast(ast_id) => format!("{}", ast_id.0),
          BindOrigin::Builtin(idx) => format!("builtin {}", idx),
        };
        if r.depth > 0 {
          out.push_str(&format!("{} '{}', {}, depth {}\n", kind_prefix, r.name, origin_str, r.depth));
        } else {
          out.push_str(&format!("{} '{}', {}\n", kind_prefix, r.name, origin_str));
        }
      }
      ScopeEvent::ChildScope(child_id) => {
        out.push('\n');
        format_scope(*child_id, result, out, indent + 1);
      }
    }
  }
}

fn write_indent(out: &mut String, level: usize) {
  for _ in 0..level {
    out.push_str("  ");
  }
}
