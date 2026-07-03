//! IR-level linker — merges user-level `Fragment`s into a single
//! linked `Fragment`.
//!
//! # Scope
//!
//! * **Input:** a list of user-level Fragments. Index 0 is the entry
//!   module; the rest are deps in any deterministic order. Each
//!   fragment carries its `module_id` and a `module_imports` map of
//!   raw-URL → ModuleId (populated by `compile_package` after
//!   BFS resolution).
//! * **Output:** one linked Fragment. Per-fragment symbol indices
//!   (FuncSym, TypeSym, GlobalSym, DataSym, InstrId) get remapped
//!   to the merged fragment's index space. Cross-fragment user
//!   imports declared via `FuncDecl.import = Some(ImportKey {
//!   module: "<canonical_url>", name: "fink_module" })` resolve to
//!   the producer fragment's local FuncSym. Runtime imports
//!   (`rt/*`, `std/*`, `interop/*`) pass through **unchanged**;
//!   resolving those is `emit`'s job at byte time.
//!
//! The linker is pure IR → IR. It does not touch `wasm-encoder`,
//! does not parse `runtime-ir.wasm`, does not emit bytes.

use std::collections::BTreeMap;

use super::ir::*;

/// Per-fragment offset accumulators for symbol remapping.
#[derive(Default, Clone, Copy, Debug)]
struct Offsets {
  types:   u32,
  funcs:   u32,
  globals: u32,
  data:    u32,
  instrs:  u32,
}

/// Link a set of user-level Fragments into a single linked Fragment.
///
/// Single-fragment inputs are passed through unchanged (other than a
/// `clone()`).
///
/// Multi-fragment inputs:
///   1. Compute per-fragment symbol-index offsets.
///   2. Walk each fragment's items, append into merged with all
///      symbol references rewritten through the offsets.
///   3. Resolve cross-fragment user imports: `FuncDecl.import =
///      Some(ImportKey { module: "<canonical_url>", name:
///      "fink_module" })` → rewrite to producer's local FuncSym +
///      drop the import marker.
pub fn link(fragments: &[Fragment]) -> Fragment {
  link_with_instr_modules(fragments).0
}

/// Variant of [`link`] that also returns an `InstrId → ModuleId` map.
/// Each merged InstrId carries the ModuleId of the source fragment it
/// came from. Used by Section 5's mark-finalize step to look up the
/// right per-module `DebugMarks` for an Instr's `cps_id`.
pub fn link_with_instr_modules(fragments: &[Fragment]) -> (Fragment, Vec<ModuleId>) {
  match fragments {
    [] => panic!("link: empty fragment list"),
    [only] => {
      let mods = vec![only.module_id; only.instrs.len()];
      let mut frag = only.clone();
      // Even a single fragment carries SymbolId operands that must resolve to
      // canonical i32 ids before emit.
      resolve_symbols(&mut frag);
      (frag, mods)
    }
    _ => link_multi_with_modules(fragments),
  }
}

fn link_multi_with_modules(fragments: &[Fragment]) -> (Fragment, Vec<ModuleId>) {
  let mut instr_to_module: Vec<ModuleId> = Vec::new();
  // Step 1: compute per-fragment offsets.
  let mut offsets: Vec<Offsets> = vec![Offsets::default(); fragments.len()];
  let mut acc = Offsets::default();
  for (i, frag) in fragments.iter().enumerate() {
    offsets[i] = acc;
    acc.types   += frag.types.len()   as u32;
    acc.funcs   += frag.funcs.len()   as u32;
    acc.globals += frag.globals.len() as u32;
    acc.data    += frag.data.len()    as u32;
    acc.instrs  += frag.instrs.len()  as u32;
  }

  // Step 2: build a (canonical_url → producer's merged FuncSym for
  // its `fink_module`) lookup so cross-fragment user imports can be
  // rewritten.
  //
  // The producer's `fink_module` is the function whose display name
  // is `"<canonical_url>::fink_module"` (double-colon = compiler-
  // synth marker, can't collide with a user `pub fink_module`). We
  // find it by scanning each fragment's funcs and matching the
  // display suffix.
  let mut producer_fink_module: BTreeMap<String, FuncSym> = BTreeMap::new();
  for (frag_idx, frag) in fragments.iter().enumerate() {
    let off = offsets[frag_idx].funcs;
    for (local_idx, f) in frag.funcs.iter().enumerate() {
      if let Some(display) = &f.display
        && let Some(stripped) = display.strip_suffix("::fink_module")
      {
        let sym = FuncSym::Local(off + local_idx as u32);
        producer_fink_module.insert(stripped.to_string(), sym);
      }
    }
  }

  // Step 3: pre-allocate the merged fragment's vectors.
  let mut merged = Fragment {
    module_id: fragments[0].module_id,
    module_imports: BTreeMap::new(),
    types:   Vec::with_capacity(acc.types as usize),
    funcs:   Vec::with_capacity(acc.funcs as usize),
    globals: Vec::with_capacity(acc.globals as usize),
    data:    Vec::with_capacity(acc.data as usize),
    instrs:  Vec::with_capacity(acc.instrs as usize),
    // Field-symbol merge is a later step; for now fragments are emitted
    // single-module so each carries its own table and no remap runs.
    symbols: BTreeMap::new(),
  };

  // Step 4: walk each fragment, append items with remapping.
  // Build a redirect table for cross-fragment user-import resolution.
  // After remap, a placeholder FuncDecl `(import "<canonical_url>"
  // "fink_module" ...)` sits at some merged FuncSym; that FuncSym
  // gets redirected to the producer's actual `<canonical_url>:fink_module`.
  let mut func_redirect: BTreeMap<FuncSym, FuncSym> = BTreeMap::new();

  for (frag_idx, frag) in fragments.iter().enumerate() {
    let off = offsets[frag_idx];

    for ty in &frag.types {
      merged.types.push(remap_type_decl(ty, &off));
    }

    for (local_idx, f) in frag.funcs.iter().enumerate() {
      let mut decl = remap_func_decl(f, &off, &producer_fink_module);
      // Cross-fragment user-import resolution: if this is a
      // placeholder `(import "<canonical_url>" "fink_module" ...)`
      // and the URL matches a producer fragment in the merge set,
      // record the redirect so all FuncSym refs to this slot get
      // rewritten to the producer's real FuncSym below.
      if let Some(import_key) = &decl.import
        && import_key.name == "fink_module"
        && let Some(&real_sym) = producer_fink_module.get(&import_key.module)
      {
        let placeholder_sym = FuncSym::Local(off.funcs + local_idx as u32);
        func_redirect.insert(placeholder_sym, real_sym);
        // Drop the import marker — placeholder is now "shadowed" by
        // the redirect. The FuncDecl stays (it's still in funcs[]),
        // but nothing references it after the redirect pass.
        decl.import = None;
      }
      merged.funcs.push(decl);
    }

    for g in &frag.globals {
      merged.globals.push(remap_global_decl(g, &off));
    }

    for d in &frag.data {
      merged.data.push(d.clone());
    }

    for instr in &frag.instrs {
      merged.instrs.push(Instr {
        kind: remap_instr_kind(&instr.kind, &off),
        origin: instr.origin,
        cps_id: instr.cps_id,
      });
      instr_to_module.push(frag.module_id);
    }
  }

  // Step 5: apply the func-redirect table — walk all funcs + instrs +
  // globals and rewrite FuncSym refs through the redirect.
  if !func_redirect.is_empty() {
    apply_func_redirect(&mut merged, &func_redirect);
  }

  // Step 6: resolve interned symbol ids. Merge all `SymbolId(name)` operands
  // package-wide into one canonical id per name, then rewrite each to an
  // `I32(id)`. This is the single package-wide symbol table: a field name has
  // the same id regardless of which fragment used it.
  resolve_symbols(&mut merged);

  (merged, instr_to_module)
}

/// The i31 tag marking a symbol word: `word = (id << 3) | TAG_SYMBOL`. Sits past
/// the two bool words (`false = 0b000`, `true = 0b001`) in the shared i31 space.
/// The encoding MUST match the decode side in `rt/symbols.wat` (symbol_id /
/// is_symbol).
const TAG_SYMBOL: u32 = 0b010;

/// Symbols whose id is FIXED, independent of first-seen order in user code.
///
/// The runtime (`rt/*.wat`) is compiled to a wasm binary through a path that
/// never runs `resolve_symbols`, so any symbol it names (e.g. the `str`
/// intrinsic type's `$name`) must bake a concrete word at wat-author time. That
/// word can only agree with the user side if the id is reserved here: this list
/// pre-seeds `resolve_symbols`, so a reserved name always resolves to its index
/// below, and every user symbol starts above the reserved block. The runtime
/// literal for a reserved name MUST equal `reserved_symbol_word(name)`.
///
/// Order is significant -- the id is the index. Append only; never reorder.
/// The set is the built-in (intrinsic) type names, reserved ahead of their
/// runtime `$Type` singletons so the id layout (and every snapshot that renders
/// a symbol word) settles once. `str` is id 0 -- its word (2) is baked into
/// rt/str.wat; keep it first.
pub const RESERVED_SYMBOLS: &[&str] = &[
  // Scalars
  "str", "bool", "num", "int", "float", "decimal",
  // Sized numerics (names reserved ahead of distinct reps)
  "u8", "u16", "u32", "u64",
  "i8", "i16", "i32", "i64",
  "f32", "f64",
  // Collections / structural
  "list", "dict", "set", "range", "rec", "tuple",
];

/// The folded i31 word for a reserved symbol, or `None` if `name` is not
/// reserved. The runtime bakes this exact word for a reserved symbol's name.
pub fn reserved_symbol_word(name: &str) -> Option<i32> {
  RESERVED_SYMBOLS
    .iter()
    .position(|r| *r == name)
    .map(|id| (((id as u32) << 3) | TAG_SYMBOL) as i32)
}

/// Assign one canonical id per distinct symbol name across the whole merged
/// fragment, then rewrite every `Operand::SymbolId(name)` to `Operand::I32(id)`.
fn resolve_symbols(merged: &mut Fragment) {
  // Pre-seed the reserved symbols at their fixed ids (index in RESERVED_SYMBOLS),
  // so they never depend on first-seen order and agree with the runtime's baked
  // words. User names fill in above the reserved block.
  let mut ids: BTreeMap<Vec<u8>, u32> = BTreeMap::new();
  for (id, name) in RESERVED_SYMBOLS.iter().enumerate() {
    ids.insert(name.as_bytes().to_vec(), id as u32);
  }
  // First pass: distinct names in first-seen order -> canonical id.
  for instr in &merged.instrs {
    walk_operands(&instr.kind, &mut |op| {
      if let Operand::SymbolId(name) = op
        && !ids.contains_key(name)
      {
        let next = ids.len() as u32;
        ids.insert(name.clone(), next);
      }
    });
  }
  // Second pass: rewrite SymbolId(name) -> I32(word), folding the tagged i31
  // encoding `(id << 3) | TAG_SYMBOL`. A symbol is a compile-time constant:
  // box_symbol / prepend_symbol_table wrap this word in `ref.i31`.
  for instr in &mut merged.instrs {
    walk_operands_mut(&mut instr.kind, &mut |op| {
      if let Operand::SymbolId(name) = op {
        let id = *ids.get(name).expect("symbol id resolved");
        let word = (id << 3) | TAG_SYMBOL;
        *op = Operand::I32(word as i32);
      }
    });
  }
}

/// Walk every FuncSym reference in the merged Fragment and apply the
/// redirect table. Used after multi-fragment merge to rewrite
/// cross-fragment user-import placeholders to point at the producer's
/// actual FuncSym.
fn apply_func_redirect(frag: &mut Fragment, redirect: &BTreeMap<FuncSym, FuncSym>) {
  let lookup = |s: FuncSym| redirect.get(&s).copied().unwrap_or(s);

  for f in &mut frag.funcs {
    f.body = f.body.clone();  // body is Vec<InstrId>, no FuncSym refs
  }

  for g in &mut frag.globals {
    if let GlobalInit::RefFunc(fs) = &mut g.init {
      *fs = lookup(*fs);
    }
  }

  for instr in &mut frag.instrs {
    redirect_instr(&mut instr.kind, &lookup);
  }
}

fn redirect_instr(kind: &mut InstrKind, lookup: &impl Fn(FuncSym) -> FuncSym) {
  match kind {
    InstrKind::RefFunc { func, .. } => *func = lookup(*func),
    InstrKind::Call { target, args, .. } => {
      *target = lookup(*target);
      for a in args { redirect_operand(a, lookup); }
    }
    InstrKind::ReturnCall { target, args } => {
      *target = lookup(*target);
      for a in args { redirect_operand(a, lookup); }
    }
    InstrKind::LocalSet { src, .. }
    | InstrKind::GlobalSet { src, .. }
    | InstrKind::RefI31 { src, .. }
    | InstrKind::I31GetS { src, .. }
    | InstrKind::Drop { src }
    | InstrKind::RefCastNonNull { src, .. }
    | InstrKind::RefCastNullable { src, .. }
    | InstrKind::RefCastNonNullAbs { src, .. } =>
      redirect_operand(src, lookup),
    InstrKind::StructNew { fields, .. } => {
      for f in fields { redirect_operand(f, lookup); }
    }
    InstrKind::StructGet { src, .. } => redirect_operand(src, lookup),
    InstrKind::StructSet { src, val, .. } => {
      redirect_operand(src, lookup);
      redirect_operand(val, lookup);
    }
    InstrKind::ArrayNewFixed { elems, .. } => {
      for e in elems { redirect_operand(e, lookup); }
    }
    InstrKind::ArrayGet { arr, idx, .. } => {
      redirect_operand(arr, lookup);
      redirect_operand(idx, lookup);
    }
    InstrKind::ArrayNewDefault { size, .. } => {
      redirect_operand(size, lookup);
    }
    InstrKind::ArraySet { arr, idx, val, .. } => {
      redirect_operand(arr, lookup);
      redirect_operand(idx, lookup);
      redirect_operand(val, lookup);
    }
    InstrKind::If { cond, .. } => redirect_operand(cond, lookup),
    InstrKind::RefNull { .. }
    | InstrKind::RefNullConcrete { .. }
    | InstrKind::Unreachable => {}
  }
}

fn redirect_operand(op: &mut Operand, lookup: &impl Fn(FuncSym) -> FuncSym) {
  if let Operand::RefFunc(s) = op {
    *s = lookup(*s);
  }
}

/// Visit every `Operand` in an `InstrKind` mutably.
fn walk_operands_mut(kind: &mut InstrKind, f: &mut impl FnMut(&mut Operand)) {
  match kind {
    InstrKind::Call { args, .. } | InstrKind::ReturnCall { args, .. } => {
      for a in args { f(a); }
    }
    InstrKind::LocalSet { src, .. }
    | InstrKind::GlobalSet { src, .. }
    | InstrKind::RefI31 { src, .. }
    | InstrKind::I31GetS { src, .. }
    | InstrKind::Drop { src }
    | InstrKind::RefCastNonNull { src, .. }
    | InstrKind::RefCastNullable { src, .. }
    | InstrKind::RefCastNonNullAbs { src, .. } => f(src),
    InstrKind::StructNew { fields, .. } => { for x in fields { f(x); } }
    InstrKind::StructGet { src, .. } => f(src),
    InstrKind::StructSet { src, val, .. } => { f(src); f(val); }
    InstrKind::ArrayNewFixed { elems, .. } => { for e in elems { f(e); } }
    InstrKind::ArrayGet { arr, idx, .. } => { f(arr); f(idx); }
    InstrKind::ArrayNewDefault { size, .. } => f(size),
    InstrKind::ArraySet { arr, idx, val, .. } => { f(arr); f(idx); f(val); }
    InstrKind::If { cond, .. } => f(cond),
    InstrKind::RefFunc { .. }
    | InstrKind::RefNull { .. }
    | InstrKind::RefNullConcrete { .. }
    | InstrKind::Unreachable => {}
  }
}

/// Visit every `Operand` in an `InstrKind` by reference (read-only).
fn walk_operands(kind: &InstrKind, f: &mut impl FnMut(&Operand)) {
  match kind {
    InstrKind::Call { args, .. } | InstrKind::ReturnCall { args, .. } => {
      for a in args { f(a); }
    }
    InstrKind::LocalSet { src, .. }
    | InstrKind::GlobalSet { src, .. }
    | InstrKind::RefI31 { src, .. }
    | InstrKind::I31GetS { src, .. }
    | InstrKind::Drop { src }
    | InstrKind::RefCastNonNull { src, .. }
    | InstrKind::RefCastNullable { src, .. }
    | InstrKind::RefCastNonNullAbs { src, .. } => f(src),
    InstrKind::StructNew { fields, .. } => { for x in fields { f(x); } }
    InstrKind::StructGet { src, .. } => f(src),
    InstrKind::StructSet { src, val, .. } => { f(src); f(val); }
    InstrKind::ArrayNewFixed { elems, .. } => { for e in elems { f(e); } }
    InstrKind::ArrayGet { arr, idx, .. } => { f(arr); f(idx); }
    InstrKind::ArrayNewDefault { size, .. } => f(size),
    InstrKind::ArraySet { arr, idx, val, .. } => { f(arr); f(idx); f(val); }
    InstrKind::If { cond, .. } => f(cond),
    InstrKind::RefFunc { .. }
    | InstrKind::RefNull { .. }
    | InstrKind::RefNullConcrete { .. }
    | InstrKind::Unreachable => {}
  }
}

// ──────────────────────────────────────────────────────────────────
// Per-item remappers.
// ──────────────────────────────────────────────────────────────────

fn remap_type_decl(ty: &TypeDecl, off: &Offsets) -> TypeDecl {
  TypeDecl {
    kind: remap_type_kind(&ty.kind, off),
    display: ty.display.clone(),
    import: ty.import.clone(),
  }
}

fn remap_type_kind(kind: &TypeKind, off: &Offsets) -> TypeKind {
  match kind {
    TypeKind::Struct { fields } => TypeKind::Struct {
      fields: fields.iter().map(|f| StructField {
        ty: remap_val_type(&f.ty, off),
        mutable: f.mutable,
        display: f.display.clone(),
      }).collect(),
    },
    TypeKind::Array { elem, mutable } => TypeKind::Array {
      elem: remap_val_type(elem, off),
      mutable: *mutable,
    },
    TypeKind::Func { params, results } => TypeKind::Func {
      params: params.iter().map(|v| remap_val_type(v, off)).collect(),
      results: results.iter().map(|v| remap_val_type(v, off)).collect(),
    },
    TypeKind::SubBound { ht } => TypeKind::SubBound { ht: *ht },
  }
}

fn remap_val_type(vt: &ValType, off: &Offsets) -> ValType {
  match vt {
    ValType::I32 | ValType::F64 => vt.clone(),
    ValType::RefConcrete { nullable, ty } => ValType::RefConcrete {
      nullable: *nullable,
      ty: remap_type_sym(*ty, off),
    },
    ValType::RefAbstract { nullable, ht } => ValType::RefAbstract {
      nullable: *nullable,
      ht: *ht,
    },
  }
}

fn remap_type_sym(sym: TypeSym, off: &Offsets) -> TypeSym {
  match sym {
    TypeSym::Local(i) => TypeSym::Local(i + off.types),
    TypeSym::Runtime(s) => TypeSym::Runtime(s),
  }
}

fn remap_func_sym(sym: FuncSym, off: &Offsets) -> FuncSym {
  match sym {
    FuncSym::Local(i) => FuncSym::Local(i + off.funcs),
    FuncSym::Runtime(s) => FuncSym::Runtime(s),
  }
}

fn remap_global_sym(sym: GlobalSym, off: &Offsets) -> GlobalSym {
  GlobalSym(sym.0 + off.globals)
}

fn remap_data_sym(sym: DataSym, off: &Offsets) -> DataSym {
  DataSym(sym.0 + off.data)
}

fn remap_instr_id(id: InstrId, off: &Offsets) -> InstrId {
  InstrId(id.0 + off.instrs)
}

fn remap_local_decl(l: &LocalDecl, off: &Offsets) -> LocalDecl {
  LocalDecl {
    ty: remap_val_type(&l.ty, off),
    display: l.display.clone(),
  }
}

fn remap_func_decl(
  f: &FuncDecl,
  off: &Offsets,
  producer_fink_module: &BTreeMap<String, FuncSym>,
) -> FuncDecl {
  // Cross-fragment user import resolution: a FuncDecl marked with
  // `import: Some(ImportKey { module: "<canonical_url>", name:
  // "fink_module" })` where `module` matches a producer fragment's
  // canonical URL is rewritten:
  //   - Drop the import marker.
  //   - Mark the FuncDecl as a stub re-export pointing at the
  //     producer's already-merged FuncSym.
  //
  // BUT: we can't change the FuncSym of an existing FuncDecl — the
  // FuncSym IS the index into `frag.funcs`. So instead, we keep the
  // FuncDecl in place (it stays as an unused import slot in the
  // merged fragment) and accept the redundancy. emit's existing
  // ImportKey resolution handles it (looks up by name; cross-frag
  // refs to `<canonical_url>:fink_module` won't be in the runtime
  // export table — so this approach only works if we ALSO export
  // each fragment's `fink_module` under its qualified name in the
  // merged binary).
  //
  // Actually the cleanest approach: lower's call sites use
  // FuncSym pointing at the placeholder import-only FuncDecl. The
  // linker rewrites those Call instrs to point at the producer's
  // real FuncSym. The placeholder FuncDecl can stay (it's just an
  // unused entry in frag.funcs) or get pruned.
  //
  // For simplicity, leave the placeholder in. It serialises as an
  // unused import line. Next pass (post-link cleanup) can prune.
  //
  // The Instr-level rewrite happens in `remap_instr_kind` below,
  // which sees Call/ReturnCall targets and consults
  // `producer_fink_module` to redirect them.
  //
  // For this function we just remap symbols.
  let _ = producer_fink_module; // used at instr level

  FuncDecl {
    sig: remap_type_sym(f.sig, off),
    params: f.params.iter().map(|l| remap_local_decl(l, off)).collect(),
    locals: f.locals.iter().map(|l| remap_local_decl(l, off)).collect(),
    body: f.body.iter().map(|id| remap_instr_id(*id, off)).collect(),
    display: f.display.clone(),
    import: f.import.clone(),
    export: f.export.clone(),
  }
}

fn remap_global_decl(g: &GlobalDecl, off: &Offsets) -> GlobalDecl {
  GlobalDecl {
    ty: remap_val_type(&g.ty, off),
    mutable: g.mutable,
    init: remap_global_init(&g.init, off),
    display: g.display.clone(),
    import: g.import.clone(),
    export: g.export.clone(),
  }
}

fn remap_global_init(init: &GlobalInit, off: &Offsets) -> GlobalInit {
  match init {
    GlobalInit::I32Const(v) => GlobalInit::I32Const(*v),
    GlobalInit::F64Const(v) => GlobalInit::F64Const(*v),
    GlobalInit::RefNull(ht) => GlobalInit::RefNull(*ht),
    GlobalInit::RefNullConcrete(ts) => GlobalInit::RefNullConcrete(remap_type_sym(*ts, off)),
    GlobalInit::RefFunc(fs) => GlobalInit::RefFunc(remap_func_sym(*fs, off)),
  }
}

fn remap_instr_kind(kind: &InstrKind, off: &Offsets) -> InstrKind {
  match kind {
    InstrKind::LocalSet { idx, src } =>
      InstrKind::LocalSet { idx: *idx, src: remap_operand(src, off) },
    InstrKind::GlobalSet { sym, src } =>
      InstrKind::GlobalSet { sym: remap_global_sym(*sym, off), src: remap_operand(src, off) },
    InstrKind::RefNull { ht, into } =>
      InstrKind::RefNull { ht: *ht, into: *into },
    InstrKind::RefNullConcrete { ty, into } =>
      InstrKind::RefNullConcrete { ty: remap_type_sym(*ty, off), into: *into },
    InstrKind::RefI31 { src, into } =>
      InstrKind::RefI31 { src: remap_operand(src, off), into: *into },
    InstrKind::I31GetS { src, into } =>
      InstrKind::I31GetS { src: remap_operand(src, off), into: *into },
    InstrKind::RefFunc { func, into } =>
      InstrKind::RefFunc { func: remap_func_sym(*func, off), into: *into },
    InstrKind::StructNew { ty, fields, into } =>
      InstrKind::StructNew {
        ty: remap_type_sym(*ty, off),
        fields: fields.iter().map(|f| remap_operand(f, off)).collect(),
        into: *into,
      },
    InstrKind::StructGet { ty, field, src, into } =>
      InstrKind::StructGet {
        ty: remap_type_sym(*ty, off),
        field: *field,
        src: remap_operand(src, off),
        into: *into,
      },
    InstrKind::StructSet { ty, field, src, val } =>
      InstrKind::StructSet {
        ty: remap_type_sym(*ty, off),
        field: *field,
        src: remap_operand(src, off),
        val: remap_operand(val, off),
      },
    InstrKind::ArrayNewFixed { ty, size, elems, into } =>
      InstrKind::ArrayNewFixed {
        ty: remap_type_sym(*ty, off),
        size: *size,
        elems: elems.iter().map(|f| remap_operand(f, off)).collect(),
        into: *into,
      },
    InstrKind::ArrayGet { ty, arr, idx, into } =>
      InstrKind::ArrayGet {
        ty: remap_type_sym(*ty, off),
        arr: remap_operand(arr, off),
        idx: remap_operand(idx, off),
        into: *into,
      },
    InstrKind::ArrayNewDefault { ty, size, into } =>
      InstrKind::ArrayNewDefault {
        ty: remap_type_sym(*ty, off),
        size: remap_operand(size, off),
        into: *into,
      },
    InstrKind::ArraySet { ty, arr, idx, val } =>
      InstrKind::ArraySet {
        ty: remap_type_sym(*ty, off),
        arr: remap_operand(arr, off),
        idx: remap_operand(idx, off),
        val: remap_operand(val, off),
      },
    InstrKind::RefCastNonNull { ty, src, into } =>
      InstrKind::RefCastNonNull { ty: remap_type_sym(*ty, off), src: remap_operand(src, off), into: *into },
    InstrKind::RefCastNullable { ty, src, into } =>
      InstrKind::RefCastNullable { ty: remap_type_sym(*ty, off), src: remap_operand(src, off), into: *into },
    InstrKind::RefCastNonNullAbs { ht, src, into } =>
      InstrKind::RefCastNonNullAbs { ht: *ht, src: remap_operand(src, off), into: *into },
    InstrKind::Call { target, args, into } =>
      InstrKind::Call {
        target: remap_func_sym(*target, off),
        args: args.iter().map(|a| remap_operand(a, off)).collect(),
        into: *into,
      },
    InstrKind::ReturnCall { target, args } =>
      InstrKind::ReturnCall {
        target: remap_func_sym(*target, off),
        args: args.iter().map(|a| remap_operand(a, off)).collect(),
      },
    InstrKind::If { cond, then_body, else_body } =>
      InstrKind::If {
        cond: remap_operand(cond, off),
        then_body: then_body.iter().map(|id| remap_instr_id(*id, off)).collect(),
        else_body: else_body.iter().map(|id| remap_instr_id(*id, off)).collect(),
      },
    InstrKind::Unreachable => InstrKind::Unreachable,
    InstrKind::Drop { src } => InstrKind::Drop { src: remap_operand(src, off) },
  }
}

fn remap_operand(op: &Operand, off: &Offsets) -> Operand {
  match op {
    Operand::I32(v) => Operand::I32(*v),
    Operand::I64(v) => Operand::I64(*v),
    Operand::F64(v) => Operand::F64(*v),
    Operand::Local(idx) => Operand::Local(*idx),
    Operand::Global(sym) => Operand::Global(remap_global_sym(*sym, off)),
    Operand::RefFunc(sym) => Operand::RefFunc(remap_func_sym(*sym, off)),
    Operand::RefNull(ht) => Operand::RefNull(*ht),
    Operand::DataRef { sym, len } => Operand::DataRef {
      sym: remap_data_sym(*sym, off),
      len: *len,
    },
    // Carried by name; resolved to I32 in resolve_symbols after merge.
    Operand::SymbolId(name) => Operand::SymbolId(name.clone()),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  // Each intrinsic runtime file bakes its type name's symbol word as a literal
  // (it never runs resolve_symbols). These pin the values the wat literals must
  // match; if the reserved order changes, they fail and flag the wat to update.
  //   str   -> rt/str.wat
  //   int   -> rt/int.wat
  //   float -> rt/float.wat
  #[test]
  fn intrinsic_reserved_words_match_runtime_literals() {
    assert_eq!(reserved_symbol_word("str"), Some(2));
    assert_eq!(reserved_symbol_word("bool"), Some(10));
    assert_eq!(reserved_symbol_word("int"), Some(26));
    assert_eq!(reserved_symbol_word("float"), Some(34));
  }

  #[test]
  fn non_reserved_symbol_has_no_word() {
    assert_eq!(reserved_symbol_word("definitely_not_reserved"), None);
  }
}
