//! Interface emission — resolved types as an `.ifnk` file.
//!
//! The interface is ORDINARY FINK: `type:` declarations and bindings. There is
//! no bespoke interface grammar, and that is a discipline, not a convenience —
//! if inference ever infers something `type:` cannot spell, the
//! type-declaration surface has to grow to cover it, which keeps the inferred
//! and surface type languages unified.
//!
//! **The interface is the module with types where the values were**, binding for
//! binding:
//!
//! ```text
//!   Point = type:              Point = type:
//!     x: int                     x: int
//!     y: int          emits      y: int
//!
//!   origin = {x: 0, y: 0}      origin = Point
//!   foo = {bar: 'spam'}        ·T_1 = type:
//!                                bar: str
//!                              foo = ·T_1
//! ```
//!
//! A userland type declaration is re-listed verbatim, because a type
//! declaration already IS its own type. There is no `Exports` record wrapping
//! the rest: that would state the same relationship in a second notation
//! (record fields) beside the bindings, splitting one idea across two forms.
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
use super::resolve::{ResolveResult, Type};

/// How an unnarrowed type is spelled. `_` is fink's existing wildcard, so the
/// interface stays parseable rather than needing new syntax for "unknown".
const WIDE: &str = "_";

pub fn emit(result: &ResolveResult) -> String {
  let mut e = Emitter { decls: Vec::new(), interned: HashMap::new(), vars: HashMap::new() };

  // Resolve each export to a type EXPRESSION, hoisting anon records to named
  // declarations as we go.
  //
  // A wide export is LISTED, not dropped. Omitting it would say the module does
  // not export that name, when in truth it does and only its type is unknown —
  // and a consumer must know the name exists in order to fall back to the
  // dynamic path for it.
  let exports: Vec<(String, String, Visibility)> = result
    .exports
    .iter()
    .map(|(name, ty, vis)| {
      // A declared type IS its own type, so it is written out at its own name
      // rather than hoisted to a `·T_N` the name then points at. Only at ITS
      // OWN binding, though -- every other export that has this type is
      // spelled by the name, which is what `type_expr` does.
      let t = match ty {
        Type::Decl(decl, inner) if decl == name => {
          e.decl_body(inner).unwrap_or_else(|| WIDE.to_string())
        }
        _ => e.type_expr(ty).unwrap_or_else(|| WIDE.to_string()),
      };
      (name.clone(), t, *vis)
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

  // Each export is a BINDING whose value is its type — the interface is the
  // module with types where the values were, name for name.
  //
  // There is no `Exports` wrapper: it would state the same relationship in a
  // second notation (record fields) alongside the bindings a type declaration
  // already is. A userland `Point = type: ...` is re-listed verbatim in the
  // interface, because a type declaration IS its own type; wrapping only some
  // of the file in a record would split one idea across two forms.
  // The interface is fink, so it carries visibility the only way fink spells
  // it: a `pub` prefix for a public binding, nothing for a package-level one
  // (the default). There is no `pkg` keyword.
  for (name, ty, vis) in &exports {
    let marker = if *vis == Visibility::Public { "pub " } else { "" };
    out.push_str(&format!("{marker}{name} = {ty}\n"));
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
        let mut rendered = Vec::with_capacity(fields.len());
        for (name, t) in fields {
          rendered.push((name.clone(), self.type_expr(t)?));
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
        let mut body = String::new();
        for e in elems {
          body.push_str(&format!("  {}\n", self.type_expr(e)?));
        }
        self.declare("type", body)
      }
      // A declared type at a USE site is spelled by its NAME -- its structure
      // is written once, at its own export line. That is the whole of what
      // makes it nominal in the interface: a consumer sees `foo = Foo`, not a
      // second copy of Foo's fields that would be indistinguishable from a
      // structural twin.
      Type::Decl(name, inner) => {
        if name.is_empty() { self.type_expr(inner) } else { Some(name.clone()) }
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
        // Rendered inline at the use site (`f = type:\n  fn ...`), not hoisted
        // to its own `·T_N`: a fn type is spelled where it is used, its
        // variables and nested types being the parts that hoist.
        Some(format!("type:\n  {head}: {r}"))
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
  fn decl_body(&mut self, inner: &Type) -> Option<String> {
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
        Some(format!("type:{body}"))
      }
      // A positional declaration is a `type:` whose body is one element type
      // per line -- the same block the record form uses, positions instead of
      // names.
      Type::Tuple(elems) if !elems.is_empty() => {
        let mut body = String::new();
        for e in elems {
          body.push_str(&format!("\n  {}", self.type_expr(e)?));
        }
        Some(format!("type:{body}"))
      }
      Type::Union(members) => {
        // A declaration whose members are all cases is an `enum:` -- it MINTS
        // them. One whose members are references is a `union:`. The members
        // themselves say which, so nothing needs to carry the keyword.
        let kw = if members.iter().all(|m| matches!(m, Type::Case(..))) { "enum" } else { "union" };
        let mut body = String::new();
        for m in members {
          body.push_str(&format!("\n  {}", self.type_expr(m)?));
        }
        Some(format!("{kw}:{body}"))
      }
      // A single-case enum -- the newtype shape -- is still an enum: it MINTS
      // its one case. A union of one collapses to the member itself, so the
      // block has to be rebuilt here rather than falling through to the case's
      // own spelling.
      Type::Case(name, payload) => {
        let case = self.case_expr(name, payload.as_deref());
        Some(format!("enum:\n  {case}"))
      }
      // Other declared forms (tuple, fn, ...) spell as their own type.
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
