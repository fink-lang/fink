//! Interface emission — resolved types as an `.ifnk` file.
//!
//! The interface is ORDINARY FINK: `type:` declarations and bindings. There is
//! no bespoke interface grammar, and that is a discipline, not a convenience —
//! if inference ever infers something `type:` cannot spell, the
//! type-declaration surface has to grow to cover it, which keeps the inferred
//! and surface type languages unified.
//!
//! **A MODULE IS A RECORD, so its type is a record type and its bindings are
//! its FIELDS.** That is the whole shape of an interface: the declarations a
//! module makes, then one `·Module` type whose fields are what it binds.
//!
//! ```text
//!   Point = type:              Point = type:
//!     x: int                     x: int
//!     y: int          emits      y: int
//!
//!   origin = {x: 0, y: 0}      ·T_1 = type:
//!   foo = {bar: 'spam'}          bar: str
//!   n = 42
//!                              ·Module = type:
//!                                origin: Point
//!                                foo: ·T_1
//!                                n: int
//! ```
//!
//! A FIELD says "of this type" directly, with no positional pattern to peel --
//! which is why there is no guard form and no whole-value spread. A type
//! DECLARATION stays a declaration, because a declaration is a type; only
//! values become fields.
//!
//! A type over VARIABLES is a family, not one type -- `fn a, b: {a, b}` returns
//! a different record per pair of argument types -- so it hoists as a GENERIC
//! binding those variables, and a use site APPLIES it:
//!
//! ```text
//!   f = fn a: a          ·T_1 = type ·T_3:
//!                          fn ·T_3: ·T_3
//!                emits
//!                        ·Module ·T_2 = type:
//!                          f: ·T_1 ·T_2
//! ```
//!
//! **Each binder owns its params**, exactly as a fn owns its own. `·T_3` is
//! `·T_1`'s; `·T_2` is the module's; the application connects them, and that
//! application is the only thing carrying identity across a scope boundary.
//! One name therefore means one thing in one scope — a variable is never bound
//! twice, and never free.
//!
//! The module type binds what nothing else does: those are its params, and
//! they are what an importer supplies.
//!
//! VISIBILITY IS NOT A TYPE. `pub f = ...` and `f = ...` bind identical types;
//! `pub` says who may reach the name, which is a fact about the binding rather
//! than about the value. It has no place in the module type.
//!
//! Anonymous record types are hoisted to named declarations because a record
//! type has to be referable from the binding that carries it (and, later, from
//! itself — recursive types cannot be inlined structurally without being
//! infinite).
//!
//! The `·` sigil marks a compiler-synthesised name, matching CPS's `·v_<id>` /
//! `·foo_<id>`. It is not writable in user source, so a generated type name can
//! never collide with a user's own — `T0001` could.
//!
//! NUMBERING IS PROVISIONAL: Nth anon type in emission order. A real scheme must
//! be content-derived so that an unrelated edit does not renumber every type in
//! the file (which matters for incremental builds). Deliberately deferred — it
//! is orthogonal to whether the model works.

use std::collections::HashMap;

use super::ir::{NodeRef, ScalarKind};
use super::resolve::{Reach, ResolveResult, Type};

/// How an unnarrowed type is spelled INSIDE a type expression -- a record
/// field, a tuple position, a fn param. `_` is fink's existing wildcard and
/// already means "infer this" in a `type:` body, so a hole nested in a type
/// keeps that spelling.
const WIDE: &str = "_";

/// The module type's name. FIXED, not synthesised per file: it is the one name
/// a consumer refers to, so it must not move when an unrelated binding is added
/// above it -- unlike `·T_N`, whose numbering is emission order and provisional.
/// Two interfaces never share a scope, so one name serves every file.
const MODULE: &str = "·Module";

/// What makes two hoisted declarations the SAME declaration.
///
/// Identity lives in the model, never in the rendered text: rendering is a
/// view, and two spellings of one type must collapse whatever they look like.
/// A generic mints fresh param names per binder, so `fn ·T_3: ·T_3` and
/// `fn ·T_6: ·T_6` are the identity function twice -- equal as TYPES, unequal
/// as strings.
#[derive(PartialEq, Eq, Hash)]
enum Key {
  /// A type, canonicalised so it compares up to renaming.
  Ty(Type),
  /// A spelling with no type behind it -- the empty forms (`type: {}`), which
  /// are written directly rather than resolved from a `Type`.
  Spelling(String),
}

pub fn emit(result: &ResolveResult) -> String {
  let mut e = Emitter {
    decls: Vec::new(),
    interned: HashMap::new(),
    vars: HashMap::new(),
    next: 0,
    reserved: Vec::new(),
    families: HashMap::new(),
    var_order: HashMap::new(),
    renames: Vec::new(),
  };

  // A module IS a record, so its type is a record type and its bindings are
  // FIELDS. Two kinds of export are told apart here, and only two:
  //
  //   a TYPE declaration is a type, so it stays a declaration in its own right
  //   -- `Foo = type:` says what Foo IS, and a field could only say what some
  //   value of it is.
  //
  //   everything else is a VALUE, so it is a field of the module type.
  //
  // A field needs no name for its type and no positional pattern, which is why
  // this replaces the guard form: `f: ·T_1` asserts a type directly, where
  // `·T_1 ..f = _` had to dodge the arity trap with a spread.
  let mut fields: Vec<(String, String)> = Vec::new();
  let mut used: std::collections::HashSet<(NodeRef, u32)> = std::collections::HashSet::new();
  for (name, ty, _vis) in &result.exports {
    match ty {
      // A declared type publishes verbatim at its own name.
      Type::Decl(decl, params, inner) if decl == name => {
        if let Some(body) = e.decl_body(params, inner) {
          e.decls.push(format!("{name} = {body}\n"));
          continue;
        }
      }
      // A name bound to a case TYPE (`{Some, None} = Opt`) or to an APPLIED
      // generic (`BoxInt = Box int`) names a type too, so it aliases rather
      // than becoming a field.
      Type::Qualified(_, _, Reach::Type) | Type::Applied(_, _, Reach::Type) => {
        if let Some(t) = e.type_expr(ty) {
          e.decls.push(format!("{name} = {t}\n"));
          continue;
        }
      }
      _ => {}
    }
    // A wide field is LISTED as `_`, not dropped. Omitting it would say the
    // module does not have that binding, when in truth it does and only its
    // type is unknown -- and a consumer needs the name in order to fall back
    // to the dynamic path for it.
    let t = e.type_expr(ty).unwrap_or_else(|| WIDE.to_string());
    let (t, kept) = e.field_type(t, ty);
    used.extend(kept);
    fields.push((name.clone(), t));
  }

  let mut out = String::new();
  for d in &e.decls {
    out.push_str(d);
    out.push('\n');
  }

  // The module type itself, last: it refers to the declarations above it, and
  // a type must be declared before the one that mentions it.
  //
  // Its PARAMS are the variables its fields mention and nothing else binds --
  // the module is a generic like any other, and these are what an importer
  // supplies. An empty body is spelled `type: {}`, the bracket form the block
  // is sugar for, since an empty block is not valid fink.
  // The module binds only what its FIELDS still mention. A variable a field
  // hands back to its own family (`f: ·T_1`, polymorphic per call) is not the
  // module's to quantify -- only one genuinely shared between fields, or left
  // in a partial instantiation, reaches here.
  let head = match e.free_params_in(&used) {
    ps if ps.is_empty() => MODULE.to_string(),
    ps => format!("{MODULE} {}", ps.join(", ")),
  };
  if fields.is_empty() {
    out.push_str(&format!("{head} = type: {{}}"));
  } else {
    out.push_str(&format!("{head} = type:\n"));
    for (name, t) in &fields {
      out.push_str(&format!("  {name}: {t}\n"));
    }
  }
  // No trailing newline: it is not part of the interface, and a block-string
  // expectation cannot carry one.
  out.truncate(out.trim_end().len());
  out
}

struct Emitter {
  decls: Vec<String>,
  /// Declared record types, keyed by their BODY. An anonymous record type is
  /// structural — it has no declared name to be nominal about — so two records
  /// with the same fields and field types ARE the same type and share one
  /// declaration. (A user-declared `type Foo:` is a different matter: it mints
  /// its own identity and must never be merged with a structural twin.)
  interned: HashMap<Key, String>,
  /// Declared type variables, keyed by their IDENTITY (the source node), not
  /// their body. A variable is a `type _` with no structure, so two distinct
  /// variables have identical bodies and would collapse under `interned` —
  /// but they are DIFFERENT types. Identity keeps them apart, and lets the
  /// same variable (a linked result) reuse its one `·T_N`.
  vars: HashMap<(NodeRef, u32), String>,
  /// The last `·T_N` number handed out. Declarations and variables share the
  /// sequence so a generic and its own params never collide.
  next: u32,
  /// Numbers claimed by declarations not yet emitted, innermost last. A
  /// generic reserves its number before rendering the body that names its
  /// params, so it reads lower than they do.
  reserved: Vec<u32>,
  /// Applied-generic spelling -> the family it applies. A guard names the
  /// family, and this is how it finds it without inspecting printed text.
  families: HashMap<Type, String>,
  /// The number each variable was allocated. Params are ordered by it so one
  /// family binds them the same way however the walk reached it.
  var_order: HashMap<(NodeRef, u32), u32>,
  /// The rename in force while a declaration's BODY is being rendered. Each
  /// binder owns its params, so a variable is spelled by the binder's own
  /// fresh name inside it and by the caller's name outside -- one name cannot
  /// do both, which is what made the same `·T_N` appear in several binders.
  renames: Vec<HashMap<(NodeRef, u32), String>>,
}

/// A body keyed up to RENAMING: each of this declaration's own params replaced
/// by its position, so two declarations of the same type key alike however
/// their params were numbered.
///
/// Substituting on the rendered text is sound HERE and nowhere else: `ps` are
/// names this emitter minted moments ago, not names read from source, and the
/// `·T_` prefix cannot occur in user code. Positions are wrapped so `·T_1`
/// cannot match inside `·T_10` -- the params are replaced longest-first for
/// the same reason.
fn canonical(ty: &Type) -> Type {
  let mut vars = Vec::new();
  vars_in(ty, &mut vars);
  rename_vars(ty, &vars)
}

/// Rewrite each variable to `Param("<position in `vars`>")`, so two types that
/// differ only in which variables they were built from become equal.
///
/// `Param` is reused as the canonical slot rather than a new variant: it is
/// already "a name bound by the enclosing declaration", which is exactly what
/// a canonicalised variable is. The result is never rendered -- it exists only
/// to be compared.
fn rename_vars(ty: &Type, vars: &[(NodeRef, u32)]) -> Type {
  let go = |t: &Type| rename_vars(t, vars);
  match ty {
    Type::Var(n, s) => match vars.iter().position(|v| v == &(*n, *s)) {
      Some(i) => Type::Param(i.to_string()),
      None => ty.clone(),
    },
    Type::Rec(fields) => Type::Rec(fields.iter().map(|(n, t)| (n.clone(), go(t))).collect()),
    Type::Tuple(elems) => Type::Tuple(elems.iter().map(go).collect()),
    Type::Union(ms) => Type::Union(ms.iter().map(go).collect()),
    Type::Fn { args, result } => {
      Type::Fn { args: Box::new(go(args)), result: Box::new(go(result)) }
    }
    Type::Decl(name, ps, inner) => {
      Type::Decl(name.clone(), ps.clone(), Box::new(go(inner)))
    }
    Type::Case(name, payload) => {
      Type::Case(name.clone(), payload.as_ref().map(|p| Box::new(go(p))))
    }
    Type::Qualified(e, c, r) => Type::Qualified(e.clone(), Box::new(go(c)), *r),
    Type::Applied(head, args, r) => {
      Type::Applied(Box::new(go(head)), args.iter().map(go).collect(), *r)
    }
    Type::Scalar(_) | Type::Param(_) | Type::Wide => ty.clone(),
  }
}

/// Every distinct type VARIABLE `ty` mentions, in first-appearance order.
/// Order is what makes the params stable: a generic's argument list has to
/// line up with the same list at every use site.
fn vars_in(ty: &Type, out: &mut Vec<(NodeRef, u32)>) {
  match ty {
    Type::Var(n, s) => {
      if !out.contains(&(*n, *s)) {
        out.push((*n, *s));
      }
    }
    Type::Rec(fields) => fields.iter().for_each(|(_, t)| vars_in(t, out)),
    Type::Tuple(elems) | Type::Union(elems) => elems.iter().for_each(|t| vars_in(t, out)),
    Type::Fn { args, result } => {
      vars_in(args, out);
      vars_in(result, out);
    }
    Type::Decl(_, _, inner) => vars_in(inner, out),
    Type::Case(_, payload) => {
      if let Some(p) = payload {
        vars_in(p, out);
      }
    }
    Type::Qualified(_, c, _) => vars_in(c, out),
    Type::Applied(head, args, _) => {
      vars_in(head, out);
      args.iter().for_each(|t| vars_in(t, out));
    }
    Type::Scalar(_) | Type::Param(_) | Type::Wide => {}
  }
}

impl Emitter {
  /// The type expression to write at a use site. `None` for a wide type: it
  /// publishes nothing rather than claiming a type it does not have.
  fn type_expr(&mut self, ty: &Type) -> Option<String> {
    match ty {
      Type::Wide => None,
      Type::Scalar(k) => Some(scalar_name(*k).to_string()),
      // The empty record has no fields to indent under a block, and an empty
      // `type:` block is not valid fink. It is spelled with the explicit
      // bracket form the block is sugar for: `type: {}`.
      Type::Rec(fields) if fields.is_empty() => self.declare_inline("type: {}"),
      Type::Rec(fields) => {
        self.reserve(ty);
        // Resolve field types FIRST: a nested record hoists its own
        // declaration, and it must be declared before the one referring to it.
        //
        // A field whose type did not narrow is `_`, not a reason to discard
        // the record. The KEY SET is the record's type -- `{a, b}` has exactly
        // two fields whatever flows into them -- so publishing nothing because
        // a field is unknown would throw away the part that was never in
        // doubt. `_` is fink's existing "infer this" and says precisely what
        // is known: this field exists, its type does not narrow yet.
        let ps = self.open_rename(ty);
        let mut rendered = Vec::with_capacity(fields.len());
        for (name, t) in fields {
          rendered.push((name.clone(), self.type_expr(t).unwrap_or_else(|| WIDE.to_string())));
        }
        let mut body = String::new();
        for (name, t) in rendered {
          body.push_str(&format!("  {name}: {t}\n"));
        }
        self.renames.pop();
        // Field types are resolved before interning, so structurally equal
        // types produce an identical body and collapse to one declaration.
        self.declare_bound(ty, "type", body, ps)
      }
      // The empty tuple, likewise, is spelled `type: []` -- the bracket form
      // the positional block is sugar for.
      Type::Tuple(elems) if elems.is_empty() => self.declare_inline("type: []"),
      Type::Tuple(elems) => {
        self.reserve(ty);
        // A tuple is a positional `type:` -- one element type per line, in
        // order, no field names (a record has names, a tuple has positions).
        // Elements resolve first: each may hoist its own declaration, which
        // must precede this one. Structurally equal tuples (same positions,
        // same types) produce an identical body and collapse to one decl.
        //
        // An element that did not narrow is `_`, for the same reason a record
        // field is: the SIZE is the tuple's type, and it is known whatever
        // flows into the positions.
        let ps = self.open_rename(ty);
        let mut body = String::new();
        for e in elems {
          body.push_str(&format!("  {}\n", self.type_expr(e).unwrap_or_else(|| WIDE.to_string())));
        }
        self.renames.pop();
        self.declare_bound(ty, "type", body, ps)
      }
      // A declared type at a USE site is spelled by its NAME -- its structure
      // is written once, at its own export line. That is the whole of what
      // makes it nominal in the interface: a consumer sees `foo = Foo`, not a
      // second copy of Foo's fields that would be indistinguishable from a
      // structural twin.
      Type::Decl(name, _, inner) => {
        if name.is_empty() { self.type_expr(inner) } else { Some(name.clone()) }
      }
      // A param is spelled by the name its declaration bound it under -- it is
      // scoped to that block, so the name is unambiguous within the only place
      // it can appear.
      Type::Param(name) => Some(name.clone()),
      // An applied generic is spelled as the application it is: the
      // constructor's name, then its arguments. That IS the type's name --
      // there is nothing to hoist, because `Box int` is already a reference.
      Type::Applied(head, args, _) => {
        let h = self.type_expr(head)?;
        let mut as_ = Vec::with_capacity(args.len());
        for a in args {
          as_.push(self.type_expr(a).unwrap_or_else(|| WIDE.to_string()));
        }
        Some(format!("{h} {}", as_.join(", ")))
      }
      Type::Var(node, slot) => Some(self.declare_var((*node, *slot))),
      Type::Fn { args, result } => self.fn_expr(args, result),
      Type::Union(members) => {
        // Members resolve first, for the same reason record fields do: each
        // may hoist its own declaration, which must precede the union's.
        let mut body = String::new();
        for m in members {
          body.push_str(&format!("  {}\n", self.type_expr(m)?));
        }
        self.declare("union", body)
      }
      // A case is spelled the way it was declared: its name, then its payload
      // -- nothing for a nullary singleton, the element types for a positional
      // payload, the record for a keyed one.
      Type::Case(name, payload) => Some(self.case_expr(name, payload.as_deref())),
      // Outside its declaration a case is spelled by its qualified name, and
      // only that: members do not leak, so bare `Some` names nothing. The
      // payload is not repeated -- the declaration already states it.
      Type::Qualified(enum_name, case, _) => {
        let name = match case.as_ref() {
          Type::Case(n, _) => n.as_str(),
          _ => return self.type_expr(case),
        };
        Some(format!("{enum_name}.{name}"))
      }
    }
  }

  /// A fn type's spelling, once its owner is set. Split out so the ownership
  /// bookkeeping reads as the bracket it is.
  fn fn_expr(&mut self, args: &Type, result: &Type) -> Option<String> {
    let ty = Type::Fn { args: Box::new(args.clone()), result: Box::new(result.clone()) };
    self.reserve(&ty);
    let bound = self.open_rename(&ty);
    // A fn type hoists to a `type:` whose body is one `fn` line:
    // `fn <param types>: <result type>`. The params are the DESTRUCTURED view
    // of the single `args` positional, spelled inline and comma-separated (the
    // type-position form `fn u8, u8: u8`), the result after the `:`.
    // Element/result types resolve FIRST (each may hoist a variable or nested
    // type that must precede this decl); a wide one is `_`.
    let ps: Vec<String> = match args {
      // A fixed args tuple shows its elements as the param list.
      Type::Tuple(elems) => elems
        .iter()
        .map(|p| self.type_expr(p).unwrap_or_else(|| WIDE.to_string()))
        .collect(),
      // A variadic (list) args positional has no fixed-element spelling yet;
      // render nothing before the `:` (the open form lands later).
      _ => Vec::new(),
    };
    let r = self.type_expr(result).unwrap_or_else(|| WIDE.to_string());
    // A nullary fn has no param list before the `:` (`fn: R`).
    let head = if ps.is_empty() { "fn".to_string() } else { format!("fn {}", ps.join(", ")) };
    // Hoisted like any other structural type: a guard head must be a NAME, and
    // `fn int: R` in head position parses as an actual fn block rather than as
    // a type. Giving it a name is what makes it usable as one.
    //
    // A fn over variables is a FAMILY like any other type over variables, so
    // it binds the ones it mentions rather than leaving them free: `fn a: a`
    // is `·T_1 = type ·T_2: fn ·T_2: ·T_2`. Without the binder the variables
    // would only make sense against a module-level declaration of each, which
    // would say they are independent types when they are this type's params.
    self.renames.pop();
    self.declare_bound(&ty, "type", format!("  {head}: {r}\n"), bound)
  }
}

impl Emitter {
  /// Open a rename scope for a type about to be rendered: each variable it
  /// mentions gets a fresh name, local to the declaration about to bind it.
  /// Returns the params for the head, ordered by the OUTER names' allocation
  /// so the list does not depend on which traversal reached the type.
  ///
  /// This is the per-binder-params rule: a declaration owns what it binds, so
  /// the name inside is its own and the name outside is the caller's. Without
  /// the rename one variable's name would appear in every binder that mentions
  /// it, saying they are one variable when they are one variable seen from
  /// several scopes.
  fn open_rename(&mut self, ty: &Type) -> Vec<String> {
    let mut mentioned = Vec::new();
    vars_in(ty, &mut mentioned);
    for &id in &mentioned {
      self.declare_var(id);
    }
    mentioned.sort_by_key(|id| self.var_order.get(id).copied().unwrap_or(0));
    let mut scope = HashMap::new();
    let mut ps = Vec::with_capacity(mentioned.len());
    for id in mentioned {
      let fresh = format!("·T_{}", self.next_id());
      scope.insert(id, fresh.clone());
      ps.push(fresh);
    }
    self.renames.push(scope);
    ps
  }

  /// Declare a type whose body was rendered under a rename, binding `ps` (its
  /// own fresh param names) and returning it APPLIED to the outer names.
  ///
  /// The two lists are the same variables under two spellings: `ps` is how the
  /// declaration refers to them, the application how the caller does.
  fn declare_bound(
    &mut self,
    ty: &Type,
    kw: &str,
    body: String,
    ps: Vec<String>,
  ) -> Option<String> {
    if ps.is_empty() {
      return self.declare(kw, body);
    }
    let head = format!("{kw} {}", ps.join(", "));
    // Interned up to RENAMING. Each binder mints fresh param names, so two
    // declarations of one type differ in their spelling while being the same
    // type -- `fn ·T_3: ·T_3` and `fn ·T_6: ·T_6` are both the identity, and
    // text interning would declare it twice. The key replaces each param by
    // its POSITION, which is what alpha-equivalence compares.
    let canon = canonical(ty);
    let id = self.declare_keyed(Key::Ty(canon.clone()), &head, body)?;
    let mut mentioned = Vec::new();
    vars_in(ty, &mut mentioned);
    mentioned.sort_by_key(|id| self.var_order.get(id).copied().unwrap_or(0));
    let outer: Vec<String> = mentioned.iter().map(|&id| self.declare_var(id)).collect();
    let applied = format!("{id} {}", outer.join(", "));
    self.families.insert(canon, id);
    Some(applied)
  }

  /// Declare a hoisted type under an explicit interning KEY, so a type whose
  /// spelling varies (generic params are minted fresh per binder) still
  /// collapses to one declaration when the key says it is the same type.
  fn declare_keyed(&mut self, key: Key, kw: &str, body: String) -> Option<String> {
    self.declare_with(key, format!("{kw}:\n{body}"))
  }

  /// Declare a hoisted type with the given keyword and body, reusing an
  /// existing declaration when one has the identical body.
  fn declare(&mut self, kw: &str, body: String) -> Option<String> {
    // Interned on the KEYWORD and body together: two declarations with the
    // same fields but different generic params are different types, and the
    // params live in the keyword.
    let rhs = format!("{kw}:\n{body}");
    self.declare_with(Key::Spelling(rhs.clone()), rhs)
  }

  /// Push a declaration under `key`, reusing an existing one when the key
  /// says it is the same type.
  ///
  /// THE ONLY PLACE A DECLARATION IS NAMED. Every hoisted type -- block-bodied
  /// or single-line -- takes its number from `claim_id`, which draws on the one
  /// sequence type VARIABLES also draw from. A second source of numbers would
  /// mint names that sequence never issued, and a declaration could then land
  /// on a name a generic had already bound as a param.
  fn declare_with(&mut self, key: Key, rhs: String) -> Option<String> {
    if let Some(id) = self.interned.get(&key) {
      return Some(id.clone());
    }
    let id = format!("·T_{}", self.claim_id());
    self.decls.push(format!("{id} = {rhs}"));
    self.interned.insert(key, id.clone());
    Some(id)
  }

  /// A declared type's own spelling, written inline at its name rather than
  /// hoisted: `Foo = type:` followed by its fields. Nested types inside it
  /// still hoist -- only the declaration's own body is inlined.
  ///
  /// `params` are the generic parameters, written between the keyword and the
  /// `:` exactly as the source wrote them (`type T:`). They are part of the
  /// declaration's own head, not of its body, which is why they thread through
  /// here rather than being reachable from `inner`.
  fn decl_body(&mut self, params: &[String], inner: &Type) -> Option<String> {
    let kw = |k: &str| match params {
      [] => k.to_string(),
      ps => format!("{k} {}", ps.join(", ")),
    };
    match inner {
      Type::Rec(fields) => {
        let mut rendered = Vec::with_capacity(fields.len());
        for (name, t) in fields {
          rendered.push((name.clone(), self.type_expr(t)?));
        }
        let mut body = String::new();
        for (name, t) in rendered {
          body.push_str(&format!("\n  {name}: {t}"));
        }
        Some(format!("{}:{body}", kw("type")))
      }
      // A positional declaration is a `type:` whose body is one element type
      // per line -- the same block the record form uses, positions instead of
      // names.
      Type::Tuple(elems) if !elems.is_empty() => {
        let mut body = String::new();
        for e in elems {
          body.push_str(&format!("\n  {}", self.type_expr(e)?));
        }
        Some(format!("{}:{body}", kw("type")))
      }
      Type::Union(members) => {
        // A declaration whose members are all cases is an `enum:` -- it MINTS
        // them. One whose members are references is a `union:`. The members
        // themselves say which, so nothing needs to carry the keyword.
        let k = if members.iter().all(|m| matches!(m, Type::Case(..))) { "enum" } else { "union" };
        let mut body = String::new();
        for m in members {
          body.push_str(&format!("\n  {}", self.type_expr(m)?));
        }
        Some(format!("{}:{body}", kw(k)))
      }
      // A single-case enum -- the newtype shape -- is still an enum: it MINTS
      // its one case. A union of one collapses to the member itself, so the
      // block has to be rebuilt here rather than falling through to the case's
      // own spelling.
      Type::Case(name, payload) => {
        let case = self.case_expr(name, payload.as_deref());
        Some(format!("{}:\n  {case}", kw("enum")))
      }
      // A param-only body: `type T: T` is a positional declaration of one
      // element, which the tuple arm above covers -- anything reaching here
      // spells as its own type, params and all.
      _ => self.type_expr(inner),
    }
  }

  /// A case as it was declared: `None`, `Some int`, `Ni int, str`, `Bar
  /// {a: int}`. The payload follows the name inline rather than hoisting,
  /// because a case's payload is part of how the case READS -- hoisting a
  /// `Some int`'s `[int]` to a `·T_N` would spell the enum in a notation the
  /// user cannot write back.
  fn case_expr(&mut self, name: &str, payload: Option<&Type>) -> String {
    match payload {
      // Nullary: a singleton, nothing to construct, so the name stands alone.
      None => name.to_string(),
      Some(Type::Tuple(elems)) => {
        let ps: Vec<String> = elems
          .iter()
          .map(|e| self.type_expr(e).unwrap_or_else(|| WIDE.to_string()))
          .collect();
        if ps.is_empty() { name.to_string() } else { format!("{name} {}", ps.join(", ")) }
      }
      // A keyed payload keeps the brace form it was declared in, rather than
      // hoisting: `Bar {a: int}` reads back as written.
      Some(Type::Rec(fields)) => {
        let fs: Vec<String> = fields
          .iter()
          .map(|(n, t)| {
            let t = self.type_expr(t).unwrap_or_else(|| WIDE.to_string());
            format!("{n}: {t}")
          })
          .collect();
        format!("{name} {{{}}}", fs.join(", "))
      }
      Some(t) => {
        let p = self.type_expr(t).unwrap_or_else(|| WIDE.to_string());
        format!("{name} {p}")
      }
    }
  }

  /// A module FIELD's type. A field whose type is a family applied to nothing
  /// but that family's own free variables is polymorphic, so it names the
  /// FAMILY -- each call site instantiates it, and instantiating is not the
  /// module's to do.
  ///
  /// This is where the quantifier belongs: at the binding, not at the module.
  /// Applying here would make a consumer choose once, at import, when `f 42`
  /// and `f 'hi'` in one file must be free to choose differently. A field
  /// whose application carries types the module did NOT introduce (a partial
  /// instantiation like `·T_18 ·T_11`) keeps them -- those are determined, not
  /// free.
  ///
  /// Returns the spelling and the variables it still MENTIONS -- none when the
  /// application was stripped, since the family quantifies them itself.
  fn field_type(&self, rendered: String, ty: &Type) -> (String, Vec<(NodeRef, u32)>) {
    if let Some(family) = self.families.get(&canonical(ty)) {
      return (family.clone(), Vec::new());
    }
    let mut vars = Vec::new();
    vars_in(ty, &mut vars);
    (rendered, vars)
  }

  /// The module's params: the variables its fields still MENTION, and nothing
  /// else. A field that names a bare family quantifies its own variables at
  /// that family, so they never reach here; what does reach here is a variable
  /// two fields share, or one left standing in a partial instantiation.
  ///
  /// That is also what keeps a binder's own params out. A binder owns what it
  /// binds (`·T_1 = type ·T_9:` -- ·T_9 is ·T_1's, like a fn's), so a variable
  /// bound there is not free at module level; `used` never collects it,
  /// because the field that reached it named the family instead of applying
  /// it. What is left is what nothing else introduces, and the module binds
  /// it: those are the params an importer supplies.
  ///
  /// `used` is the set of variables the fields kept, collected as each field
  /// was rendered -- not recovered from the printed text, where `·T_1` would
  /// also match inside `·T_10`.
  fn free_params_in(&self, used: &std::collections::HashSet<(NodeRef, u32)>) -> Vec<String> {
    let mut free: Vec<(u32, String)> = self
      .vars
      .iter()
      .filter(|(id, _)| used.contains(*id))
      .map(|(id, name)| (self.var_order.get(id).copied().unwrap_or(0), name.clone()))
      .collect();
    // Ordered by allocation, so the list does not depend on hash iteration.
    free.sort_by_key(|(n, _)| *n);
    free.into_iter().map(|(_, name)| name).collect()
  }

  /// NAME a type variable `·T_N`, keyed by its identity so the same variable
  /// reuses one name and two distinct variables stay apart.
  ///
  /// Naming, not declaring: a variable is introduced by the generic that BINDS
  /// it (`·T_1 = type ·T_2:`), never by a declaration of its own. A
  /// module-level `·T_2 = type _` beside that would be shadowed by the binder
  /// and describe a type nothing could refer to.
  fn declare_var(&mut self, id: (NodeRef, u32)) -> String {
    // Innermost rename wins: a variable renamed by the declaration currently
    // being rendered is spelled by ITS param name, not by the outer one.
    for scope in self.renames.iter().rev() {
      if let Some(name) = scope.get(&id) {
        return name.clone();
      }
    }
    if let Some(name) = self.vars.get(&id) {
      return name.clone();
    }
    let n = self.next_id();
    let name = format!("·T_{n}");
    self.vars.insert(id, name.clone());
    self.var_order.insert(id, n);
    name
  }

  /// The next `·T_N` number. Type declarations and type VARIABLES draw from
  /// one sequence, so a declaration and the params it binds can never collide
  /// -- `f = fn a: a` is `·T_1 = type ·T_2: fn ·T_2: ·T_2`, the type and its
  /// param plainly distinct.
  fn next_id(&mut self) -> u32 {
    self.next += 1;
    self.next
  }

  /// The number a DECLARATION takes: the one it reserved before rendering its
  /// body, or the next in sequence if it reserved none.
  fn claim_id(&mut self) -> u32 {
    self.reserved.pop().unwrap_or_else(|| self.next_id())
  }

  /// Claim a number for a declaration ABOUT to be rendered, so it reads lower
  /// than the params it binds. Rendering a body is what names the variables in
  /// it, so without reserving first every generic would be numbered after its
  /// own params. Only types that will actually hoist reserve -- a type
  /// mentioning no variables needs no binder and takes its number in turn.
  fn reserve(&mut self, ty: &Type) {
    let mut mentioned = Vec::new();
    vars_in(ty, &mut mentioned);
    if mentioned.iter().any(|id| !self.vars.contains_key(id)) {
      self.next += 1;
      self.reserved.push(self.next);
    }
  }

  /// Declare a hoisted type whose whole right-hand side is a single-line
  /// expression (`type: []`, `type: {}`), rather than a block with an
  /// indented body. Interned on the expression so identical ones collapse to
  /// one declaration, same as `declare`.
  fn declare_inline(&mut self, expr: &str) -> Option<String> {
    // Trailing newline so the uniform per-decl `\n` in `emit` yields the same
    // blank-line separation a block decl gets from its body's final newline.
    self.declare_with(Key::Spelling(expr.to_string()), format!("{expr}\n"))
  }
}

fn scalar_name(k: ScalarKind) -> &'static str {
  match k {
    ScalarKind::Int => "int",
    ScalarKind::Float => "float",
    ScalarKind::Decimal => "decimal",
    ScalarKind::Str => "str",
    ScalarKind::Bool => "bool",
  }
}
