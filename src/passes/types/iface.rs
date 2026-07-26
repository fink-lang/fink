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
  let mut e = Emitter { decls: Vec::new(), interned: HashMap::new(), vars: HashMap::new() };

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
        _ => {
          let head = e.type_expr(ty).unwrap_or_else(|| UNKNOWN.to_string());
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
  // last one; a compact variable decl (`·T_N = type _`) does not, so add it.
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
        self.declare("type", body)
      }
      // The empty tuple, likewise, is spelled `type: []` -- the bracket form
      // the positional block is sugar for.
      Type::Tuple(elems) if elems.is_empty() => self.declare_inline("type: []"),
      Type::Tuple(elems) => {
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
        self.declare("type", body)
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
      Type::Fn { args, result } => {
        // A fn type hoists to a `type:` whose body is one `fn` line:
        // `fn <param types>: <result type>`. The params are the DESTRUCTURED
        // view of the single `args` positional, spelled inline and comma-
        // separated (the type-position form `fn u8, u8: u8`), the result after
        // the `:`. Element/result types resolve FIRST (each may hoist a
        // variable or nested type that must precede this decl); a wide one is
        // `_`.
        let ps: Vec<String> = match args.as_ref() {
          // A fixed args tuple shows its elements as the param list.
          Type::Tuple(elems) => elems
            .iter()
            .map(|p| self.type_expr(p).unwrap_or_else(|| WIDE.to_string()))
            .collect(),
          // A variadic (list) args positional has no fixed-element spelling
          // yet; render nothing before the `:` (the open form lands later).
          _ => Vec::new(),
        };
        let r = self.type_expr(result).unwrap_or_else(|| WIDE.to_string());
        // A nullary fn has no param list before the `:` (`fn: R`).
        let head = if ps.is_empty() { "fn".to_string() } else { format!("fn {}", ps.join(", ")) };
        // Hoisted like any other structural type: a guard head must be a NAME,
        // and `fn int: R` in head position parses as an actual fn block rather
        // than as a type. Giving it a name is what makes it usable as one.
        self.declare("type", format!("  {head}: {r}\n"))
      }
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
}

impl Emitter {
  /// Declare a hoisted type with the given keyword and body, reusing an
  /// existing declaration when one has the identical body.
  fn declare(&mut self, kw: &str, body: String) -> Option<String> {
    if let Some(id) = self.interned.get(&body) {
      return Some(id.clone());
    }
    let id = format!("·T_{}", self.decls.len() + 1);
    self.decls.push(format!("{id} = {kw}:\n{body}"));
    self.interned.insert(body, id.clone());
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

  /// Declare a type variable `·T_N = type _`, keyed by its identity so the
  /// same variable reuses one declaration and two distinct variables stay
  /// apart (their bodies are identical, so body-interning would wrongly merge
  /// them). Returns the `·T_N` reference for the use site.
  fn declare_var(&mut self, id: (NodeRef, u32)) -> String {
    if let Some(name) = self.vars.get(&id) {
      return name.clone();
    }
    let name = format!("·T_{}", self.decls.len() + 1);
    // No trailing blank line: variable declarations are one-liners and list
    // compactly, unlike a block type whose body's final newline plus the
    // per-decl newline yields a separating blank.
    self.decls.push(format!("{name} = type _"));
    self.vars.insert(id, name.clone());
    name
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
