//! Interface emission — resolved types as an `.ifnk` file.
//!
//! The interface is ORDINARY FINK: `type:` declarations and bindings. There is
//! no bespoke interface grammar, and that is a discipline, not a convenience —
//! if inference ever infers something `type:` cannot spell, the
//! type-declaration surface has to grow to cover it, which keeps the inferred
//! and surface type languages unified.
//!
//! **The interface is the module WITHOUT its implementations.** Every export is
//! the binding it was, with `_` where the value used to be, and what its type
//! is gets said the way fink already says it — with a GUARD:
//!
//! ```text
//!   Point = type:              ·T_1 = type:
//!     x: int                     bar: str
//!     y: int          emits
//!                              Point = type:
//!   origin = {x: 0, y: 0}        x: int
//!   foo = {bar: 'spam'}          y: int
//!   n = 42
//!                              Point ..origin = _
//!                              ·T_1 ..foo = _
//!                              int n = _
//! ```
//!
//! `=` stays what it is — value binding — and a type declaration keeps it
//! because a declaration is a genuine ALIAS: the type IS the value bound. Using
//! `=` for "is of type" was the thing that made a constructor and an instance
//! read identically.
//!
//! A guard's argument is a positional PATTERN mirroring construction, so
//! `Foo v` peels Foo's first position rather than binding the whole value —
//! which is why every structured export takes the whole-value spread, `..v`.
//! A scalar has no positions to peel, so `int n` already binds the whole and
//! `int ..n` would be a form with no use.
//!
//! A guard head must be a NAME, which is why anonymous types hoist: `fn int: R`
//! in head position parses as an actual fn block, not as a type.
//!
//! A type over VARIABLES is a family, not one type — `fn a, b: {a, b}` returns
//! a different record per pair of argument types — so it hoists as a GENERIC
//! binding those variables, and a use site inside another type applies it:
//!
//! ```text
//!   f = fn a: a          ·T_1 = type ·T_2:
//!                          fn ·T_2: ·T_2
//!                emits
//!                        ·T_1 ..f = _
//! ```
//!
//! A variable is introduced by the generic that binds it and never declared
//! separately — a module-level `·T_2 = type _` would be shadowed by the binder.
//! A GUARD names the family alone (`·T_1 ..f = _`): a value of a generic type
//! is a value of the family, and its params are stated once, at its own
//! declaration, where they are in scope.
//!
//! There is no `Exports` record wrapping the rest: that would state the same
//! relationship in a second notation (record fields) beside the bindings,
//! splitting one idea across two forms.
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

use crate::passes::scopes::Visibility;
use super::ir::{NodeRef, ScalarKind};
use super::resolve::{Reach, ResolveResult, Type};

/// How an unnarrowed type is spelled where a type is expected. Naming it makes
/// the gap visible: an unresolved type is a hole inference failed to fill, and
/// eventually an error, where a bare `_` would read as a deliberate wildcard.
/// The `·` sigil is not writable in user source, so it cannot collide with a
/// user's own name -- and unlike `·T_N` it is one fixed type, not a per-file
/// synthesised one.
const UNKNOWN: &str = "·Unknown";

/// How an unnarrowed type is spelled INSIDE a type expression -- a record
/// field, a tuple position, a fn param. `_` is fink's existing wildcard and
/// already means "infer this" in a `type:` body, so a hole nested in a type
/// keeps that spelling.
const WIDE: &str = "_";

/// What an export publishes. A type declaration is an ALIAS -- the type is the
/// value, so `=` is right. Everything else is GUARDED: the type is asserted of
/// the name the way a pattern does it, and `= _` stands where the
/// implementation would be in the module this interface describes.
///
/// A guard's argument is a positional PATTERN mirroring construction, so
/// `Foo v` peels Foo's first position rather than binding the whole value.
/// Binding the whole is the ordinary spread, `Foo ..v` -- which is what an
/// interface always wants, since it asserts types and never destructures.
/// A scalar has no positions to peel, so `int v` already binds the whole and
/// `int ..v` would be a form with no use.
enum Export {
  Alias(String),
  Guarded(String, Whole),
}

/// Whether a guarded export needs the whole-value spread. A type with
/// positional structure does; a scalar, which bottoms out, does not.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Whole {
  Spread,
  Bare,
}

/// How a type's value must be bound to mean "is of this type". Anything with
/// structure a positional pattern could peel needs the spread; a scalar and an
/// unresolved type bottom out, so the bare name already binds the whole.
fn whole_of(ty: &Type) -> Whole {
  match ty {
    Type::Scalar(_) | Type::Wide => Whole::Bare,
    _ => Whole::Spread,
  }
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
  };

  // Resolve each export, hoisting anon records to named declarations as we go.
  //
  // A wide export is LISTED, not dropped. Omitting it would say the module does
  // not export that name, when in truth it does and only its type is unknown —
  // and a consumer must know the name exists in order to fall back to the
  // dynamic path for it.
  let exports: Vec<(String, Export, Visibility)> = result
    .exports
    .iter()
    .map(|(name, ty, vis)| {
      // A declared type IS its own type, so it is written out at its own name
      // rather than hoisted to a `·T_N` the name then points at -- an ALIAS,
      // which is what `=` says. Only at ITS OWN binding, though; every other
      // export that has this type is guarded by the name.
      let ex = match ty {
        Type::Decl(decl, params, inner) if decl == name => match e.decl_body(params, inner) {
          Some(body) => Export::Alias(body),
          None => Export::Guarded(UNKNOWN.to_string(), Whole::Bare),
        },
        // A name bound to a case TYPE (`{Some, None} = Opt`) is an alias, the
        // same relation the enum's own binding has. It publishes because a
        // consumer importing `Some` needs the interface to declare that name,
        // even though the type is also reachable as `Opt.Some`.
        // Likewise a name bound to an APPLIED generic (`BoxInt = Box int`):
        // applying the constructor names a type, so the binding is an alias.
        // Constructing a value of it (`BoxInt{v: 1}`) reaches as a value and
        // falls through to the guard arm below.
        Type::Qualified(_, _, Reach::Type) | Type::Applied(_, _, Reach::Type) => {
          match e.type_expr(ty) {
            Some(t) => Export::Alias(t),
            None => Export::Guarded(UNKNOWN.to_string(), Whole::Bare),
          }
        }
        // A guard head must be a NAME, so anything anonymous has already
        // hoisted to one by the time it gets here.
        //
        // A generic hoists to a family APPLIED to its own params, which is
        // right INSIDE a type -- there the params are in scope -- but names
        // nothing here. A value of a generic type is a value of the family:
        // `f` is of type `·T_1`, and the params belong to `·T_1`'s own
        // declaration, which is where they are already written.
        _ => {
          let head = e.guard_head(ty).unwrap_or_else(|| UNKNOWN.to_string());
          Export::Guarded(head, whole_of(ty))
        }
      };
      (name.clone(), ex, *vis)
    })
    .collect();

  let mut out = String::new();
  for d in &e.decls {
    out.push_str(d);
    out.push('\n');
  }
  // A blank line separates the hoisted declarations from the export bindings.
  // Block decls end with their body's newline, so a blank already follows the
  // last one; a one-line decl (`·T_N = type: {}`) does not, so add it.
  if !e.decls.is_empty() && !out.ends_with("\n\n") {
    out.push('\n');
  }

  // An interface is the module WITHOUT its implementations: every export is
  // the binding it was, with `_` where the value used to be. What a name's
  // type is gets said the way fink already says it -- with a GUARD, `int x`,
  // the same form a pattern uses. `=` stays what it is, value binding, and a
  // type declaration keeps it because a declaration is a genuine alias: the
  // type IS the value bound.
  //
  // There is no `Exports` wrapper: it would state the same relationship in a
  // second notation (record fields) alongside the bindings a type declaration
  // already is, splitting one idea across two forms.
  //
  // The interface is fink, so it carries visibility the only way fink spells
  // it: a `pub` prefix for a public binding, nothing for a package-level one
  // (the default). There is no `pkg` keyword.
  for (name, ex, vis) in &exports {
    let marker = if *vis == Visibility::Public { "pub " } else { "" };
    match ex {
      // An alias gets a blank line after it, the way a hoisted block decl
      // does. An alias DECLARES a type; what follows binds values. Separating
      // the two says which region a line belongs to, and whether the
      // declaration happened to fit on one line is incidental to that -- a
      // block body would additionally run straight into the next export and
      // read as one statement.
      Export::Alias(body) => {
        out.push_str(&format!("{marker}{name} = {body}\n"));
        out.push('\n');
      }
      Export::Guarded(ty, whole) => {
        let bind = match whole {
          Whole::Spread => format!("..{name}"),
          Whole::Bare => name.clone(),
        };
        out.push_str(&format!("{marker}{ty} {bind} = _\n"));
      }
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
  interned: HashMap<String, String>,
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
  families: HashMap<String, String>,
  /// The number each variable was allocated. Params are ordered by it so one
  /// family binds them the same way however the walk reached it.
  var_order: HashMap<(NodeRef, u32), u32>,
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
        let mut rendered = Vec::with_capacity(fields.len());
        for (name, t) in fields {
          rendered.push((name.clone(), self.type_expr(t).unwrap_or_else(|| WIDE.to_string())));
        }
        let mut body = String::new();
        for (name, t) in rendered {
          body.push_str(&format!("  {name}: {t}\n"));
        }
        // Field types are resolved before interning, so structurally equal
        // types produce an identical body and collapse to one declaration.
        self.declare_over(ty, "type", body)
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
        let mut body = String::new();
        for e in elems {
          body.push_str(&format!("  {}\n", self.type_expr(e).unwrap_or_else(|| WIDE.to_string())));
        }
        self.declare_over(ty, "type", body)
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
    self.declare_over(&ty, "type", format!("  {head}: {r}\n"))
  }
}

impl Emitter {
  /// Declare a hoisted type with the given keyword and body, reusing an
  /// existing declaration when one has the identical body.
  fn declare(&mut self, kw: &str, body: String) -> Option<String> {
    // Interned on the KEYWORD and body together: two declarations with the
    // same fields but different generic params are different types, and the
    // params live in the keyword.
    let seen = format!("{kw}:\n{body}");
    if let Some(id) = self.interned.get(&seen) {
      return Some(id.clone());
    }
    let id = format!("·T_{}", self.claim_id());
    self.decls.push(format!("{id} = {kw}:\n{body}"));
    self.interned.insert(seen, id.clone());
    Some(id)
  }

  /// Declare a hoisted type, GENERALISED over the variables it mentions that
  /// the fn being emitted owns.
  ///
  /// A structure built over a fn's params is not one type -- it is a family,
  /// one member per call, and saying so is what makes the interface honest:
  /// `fn a, b: {a, b}` returns a different record for every pair of argument
  /// types. So the variables it mentions become the declaration's PARAMS, and
  /// the use site is the declaration APPLIED to them.
  ///
  /// The declaration generalises over EVERY variable the structure mentions,
  /// whoever owns them. A structure over variables is a family whatever fn is
  /// being rendered when it is reached, and making the params depend on that
  /// would give one type two spellings: a record built in `foo` and returned
  /// through `bar` would declare itself twice, once generalised and once not.
  ///
  /// Where ownership DOES matter is the fn signature -- which variables a fn
  /// is polymorphic in -- and that is read off the signature's own args node,
  /// not decided here.
  /// The head a GUARD names: the family, never an application of it.
  ///
  /// A guard asserts that a value has a type, and for a generic that type is
  /// the family itself -- `f` is of type `·T_1`. Its params are stated once,
  /// at its own declaration; naming them again here would reference variables
  /// that are only in scope inside it. Rendering happens first, since that is
  /// what hoists the declaration and gives it a name to return.
  fn guard_head(&mut self, ty: &Type) -> Option<String> {
    let rendered = self.type_expr(ty)?;
    // Only a hoisted structure is ever applied to its own params, and its
    // name is recorded when it is declared -- so the family is looked up
    // rather than parsed back out of what was printed.
    Some(self.families.get(&rendered).cloned().unwrap_or(rendered))
  }

  fn declare_over(&mut self, ty: &Type, kw: &str, body: String) -> Option<String> {
    let mut mentioned = Vec::new();
    vars_in(ty, &mut mentioned);
    if mentioned.is_empty() {
      return self.declare(kw, body);
    }
    // The params are named already if the body mentioned them -- rendering the
    // body is what names a variable -- so this only fills in any that a nested
    // declaration swallowed.
    //
    // Ordered by NAME, not by where each was first mentioned. Mention order
    // depends on the traversal that reached the type -- a fn walks its args
    // before its result, a record its fields in source order -- so the same
    // family reached two ways would bind the same variables in two orders and
    // intern as two declarations. A canonical order makes one family one
    // declaration, which is the whole point of interning.
    // Name every variable FIRST, so the sort key below is the number each was
    // allocated rather than the order this walk happened to reach them.
    for &id in &mentioned {
      self.declare_var(id);
    }
    mentioned.sort_by_key(|id| self.var_order.get(id).copied().unwrap_or(0));
    let ps: Vec<String> = mentioned.iter().map(|&id| self.declare_var(id)).collect();
    let head = format!("{kw} {}", ps.join(", "));
    let id = self.declare(&head, body)?;
    // The use site names the family APPLIED to the very variables it binds --
    // at the definition those are the same, and a call site substituting its
    // own argument types is what makes the application worth writing.
    let applied = format!("{id} {}", ps.join(", "));
    // Remember which family the application belongs to, so a guard can name
    // it without taking the printed form apart again.
    self.families.insert(applied.clone(), id);
    Some(applied)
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

  /// NAME a type variable `·T_N`, keyed by its identity so the same variable
  /// reuses one name and two distinct variables stay apart.
  ///
  /// Naming, not declaring: a variable is introduced by the generic that BINDS
  /// it (`·T_1 = type ·T_2:`), never by a declaration of its own. A
  /// module-level `·T_2 = type _` beside that would be shadowed by the binder
  /// and describe a type nothing could refer to.
  fn declare_var(&mut self, id: (NodeRef, u32)) -> String {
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
    if let Some(id) = self.interned.get(expr) {
      return Some(id.clone());
    }
    let id = format!("·T_{}", self.decls.len() + 1);
    // Trailing newline so the uniform per-decl `\n` in `emit` yields the same
    // blank-line separation a block decl gets from its body's final newline.
    self.decls.push(format!("{id} = {expr}\n"));
    self.interned.insert(expr.to_string(), id.clone());
    Some(id)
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
