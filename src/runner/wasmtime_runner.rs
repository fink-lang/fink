// Wasmtime-based WASM runner.
//
// Runs compiled Fink modules in wasmtime with WasmGC support. Each
// fragment exports a host-facing wrapper under its canonical URL
// (`./<basename>` for the entry). The wrapper composes the module
// body with `init_module`, taking `(key, cont_id)` and tail-calling
// the cont with `(last_expr, val)` where `val = registry[mod_url][key]`.
//
// CLI flow:
//   1. Call entry wrapper with key=b"main", cont_id=1.
//   2. host_invoke_cont(cont_id=1) receives (last_expr, main_clo).
//      - If main_clo is a real $Closure, build cli args list and
//        apply main_clo with cont_id=2 from inside the callback.
//      - Otherwise treat last_expr as the program result.
//   3. host_invoke_cont(cont_id=2) receives main's result; the head
//      is the exit code.

use std::io::Read;
use std::sync::{Arc, Mutex};

use wasmtime::*;

use super::RunOptions;

/// Cont id used for the wrapper's done continuation. The wrapper
/// fires its cont with `(last_expr, main_clo)` once the module body
/// has finished evaluating.
const CONT_WRAPPER_DONE: i32 = 1;

/// Cont id used for the main-result continuation. Fired with
/// `(exit_value)` when `main` finishes.
const CONT_MAIN_DONE: i32 = 2;

/// State shared between the `host_invoke_cont` callback and the
/// outer driver. The callback writes the exit code; the driver reads
/// it once the wrapper call returns.
#[derive(Default)]
struct ExitState {
  /// Set when one of the cont callbacks captures a final exit code.
  /// Defaults to 0 if no main / no numeric result.
  exit_code: i64,
  /// Closures handed to `host_yield` from wasm. The outer driver pops
  /// them after the entry call returns and feeds each into
  /// `_invoke_resume` to re-enter the scheduler. Rooted across the
  /// callback boundary via `ManuallyRooted`.
  pending_resumes: Vec<(wasmtime::OwnedRooted<wasmtime::AnyRef>, Option<wasmtime::OwnedRooted<wasmtime::AnyRef>>)>,
}

/// Execute a compiled Fink module via its host-facing wrapper export.
///
/// `args` is the CLI argv passed to `main` — `argv[0]` is the program
/// name. Returns the exit code from `main` (or 0 if the program has
/// no `main`). `wasm` carries the binary plus optional debug
/// metadata (`marks`, `id_to_url`); annotation routes errors through
/// that metadata when present.
pub fn run(
  opts: &RunOptions,
  wasm: &crate::passes::Wasm,
  args: Vec<Vec<u8>>,
  stdin: Arc<Mutex<dyn Read + Send>>,
  stdout: super::IoStream,
  stderr: super::IoStream,
) -> Result<i64, String> {
  let mut config = Config::new();
  config.wasm_gc(true);
  config.wasm_tail_call(true);
  config.wasm_function_references(true);
  if opts.debug {
    config.debug_info(true);
    config.cranelift_opt_level(OptLevel::None);
  }

  let bytes: &[u8] = &wasm.binary;
  let engine = Engine::new(&config).map_err(|e| e.to_string())?;
  let module = Module::new(&engine, bytes)
    .map_err(|e| crate::passes::wasm::annotate_func_indices(&e.to_string(), bytes))?;
  let mut store = Store::new(&engine, ());

  let exit_state: Arc<Mutex<ExitState>> = Arc::new(Mutex::new(ExitState::default()));
  let cli_args = Arc::new(args);

  // (module_id, cps_id) -> source line, built from the debug marks. Lets
  // the trace's `get_loc` resolve a frame's (mid, cid) to a source line.
  let loc_map: Arc<std::collections::HashMap<(u32, u32), u32>> = Arc::new(
    wasm.marks.iter()
      .map(|m| ((m.module_id.0, m.cps_id.0), m.source.start.line))
      .collect(),
  );

  // Bless support: (mid, cid) -> the full source span of the marked call, plus
  // mid -> (url, source). host_bless resolves each failing snapshot's [mid, cid]
  // to the expectation's span and rewrites the file in place.
  #[cfg(feature = "compile")]
  let span_map: Arc<std::collections::HashMap<(u32, u32), crate::passes::ast::lexer::Loc>> =
    Arc::new(
      wasm.marks.iter()
        .map(|m| ((m.module_id.0, m.cps_id.0), m.source))
        .collect(),
    );
  #[cfg(feature = "compile")]
  let mid_url: Arc<std::collections::HashMap<u32, String>> = Arc::new(
    wasm.id_to_url.iter().map(|(id, u)| (id.0, u.clone())).collect(),
  );
  #[cfg(feature = "compile")]
  let mod_sources: Arc<std::collections::BTreeMap<String, String>> =
    Arc::new(wasm.module_sources.clone());

  let mut linker = Linker::new(&engine);
  for import in module.imports() {
    if import.module() == "env"
      && let ExternType::Func(ft) = import.ty()
    {
      let name = import.name().to_string();
      match name.as_str() {
        "host_panic" => {
          linker.func_new("env", &name, ft, move |_caller, params, _results| {
            let reason_code = params[0].unwrap_i32();
            let msg = crate::passes::cps::ir::PanicReason::from_wire(reason_code)
              .map(|r| r.message())
              .unwrap_or("unknown panic reason");
            Err(Error::msg(format!("fink panic: {msg}")))
          }).map_err(|e| e.to_string())?;
        }
        "host_mono_ns" => {
          let base = std::time::Instant::now();
          linker.func_new("env", &name, ft, move |_caller, _params, results| {
            results[0] = Val::I64(base.elapsed().as_nanos() as i64);
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_resolve_loc" => {
          // (module_id, cps_id) -> source line (0 if unknown). Backs the
          // trace's get_loc; resolves a frame to a source location.
          let lm = loc_map.clone();
          linker.func_new("env", &name, ft, move |_caller, params, results| {
            let mid = params[0].unwrap_i32() as u32;
            let cid = params[1].unwrap_i32() as u32;
            let line = lm.get(&(mid, cid)).copied().unwrap_or(0);
            results[0] = Val::I32(line as i32);
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        #[cfg(feature = "compile")]
        "host_bless" => {
          // blessables: a fink $List of `[[mid, cid], actual]`. Group by mid,
          // resolve each [mid,cid] to the expectation span, splice `actual`
          // into the source file. Returns the count applied.
          let spans = span_map.clone();
          let urls = mid_url.clone();
          let sources = mod_sources.clone();
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            let list = params[0].unwrap_anyref().copied();
            let items = read_bless_list(&mut caller, list)?;
            let n = apply_bless_items(&spans, &urls, &sources, items);
            results[0] = Val::I32(n as i32);
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_read_sync" => {
          let input = stdin.clone();
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            let size = extract_i32(&mut caller, &params[1])?;
            let mut buf = vec![0u8; size as usize];
            let n = {
              let mut r = input.lock().unwrap();
              r.read(&mut buf).unwrap_or(0)
            };
            buf.truncate(n);
            // Build a ByteArray (i8 array) to return.
            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = buf.iter().map(|&b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_read_sync byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_write" => {
          let out = stdout.clone();
          let err = stderr.clone();
          linker.func_new("env", &name, ft, move |mut caller, params, _results| {
            let fd = match params[0].unwrap_anyref() {
              Some(a) => {
                if let Ok(Some(i)) = a.as_i31(&caller) {
                  i.get_i32()
                } else if let Ok(Some(s)) = a.as_struct(&caller) {
                  match s.field(&mut caller, 0) {
                    Ok(Val::I64(v)) => v as i32,
                    _ => return Err(Error::msg("host_write: fd struct field0 unreadable")),
                  }
                } else {
                  return Err(Error::msg("host_write: fd not i31 or numeric struct"));
                }
              }
              None => return Err(Error::msg("host_write: null fd")),
            };
            let bytes_any = params[1].unwrap_anyref();
            if let Some(r) = bytes_any
              && let Some(arr) = r.as_array(&caller).ok().flatten() {
              let len = arr.len(&caller).unwrap_or(0);
              let mut buf = Vec::with_capacity(len as usize);
              for i in 0..len {
                if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                  buf.push(b as u8);
                }
              }
              let writer: &super::IoStream = if fd == 2 { &err } else { &out };
              writer.lock().unwrap().write_all(&buf).ok();
            }
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_yield" => {
          let state = exit_state.clone();
          linker.func_new("env", &name, ft, move |mut caller, params, _results| {
            let resume = params[0].unwrap_anyref()
              .ok_or_else(|| Error::msg("host_yield: null resume"))?;
            let resume_owned = resume.to_owned_rooted(&mut caller)?;
            let ctx_owned = match params[1].unwrap_anyref() {
              Some(c) => Some(c.to_owned_rooted(&mut caller)?),
              None => None,
            };
            state.lock().unwrap().pending_resumes.push((resume_owned, ctx_owned));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_invoke_cont" => {
          let exit = exit_state.clone();
          let argv = cli_args.clone();
          linker.func_new("env", &name, ft, move |mut caller, params, _results| {
            let cont_id = params[0].unwrap_i32();
            let args_any = params[1].unwrap_anyref()
              .ok_or_else(|| Error::msg("host_invoke_cont: null args"))?;
            let cons = args_any.unwrap_struct(&caller)?;

            // CONT_WRAPPER_DONE: args = [last_expr, main_clo].
            //   - capture last_expr as a provisional exit code, then
            //     if main_clo is a usable $Closure, apply it with the
            //     cli args + cont id 2 from inside this callback.
            // CONT_MAIN_DONE: args = [main_result].
            //   - main's actual result; capture as final exit code.

            let head = cons.field(&mut caller, 0).ok();
            capture_exit_code(&mut caller, head.as_ref(), &exit);

            if cont_id != CONT_WRAPPER_DONE {
              return Ok(());
            }

            // Walk to args[1] = exports_rec via the Cons tail.
            let exports_rec = match cons.field(&mut caller, 1).ok() {
              Some(Val::AnyRef(Some(tail_ref))) => {
                match tail_ref.as_struct(&caller) {
                  Ok(Some(tail_st)) => match tail_st.field(&mut caller, 0).ok() {
                    Some(Val::AnyRef(Some(r))) => r,
                    _ => return Ok(()),
                  },
                  _ => return Ok(()),
                }
              }
              _ => return Ok(()),
            };

            // Look up `main` in the exports rec via the interop helper.
            let main_clo = match lookup_export_by_bytes(
              &mut caller, exports_rec, b"main")? {
              Some(r) => r,
              None => return Ok(()),
            };

            // Reset the provisional exit code — main will overwrite
            // via cont id 2.
            exit.lock().unwrap().exit_code = 0;

            // params[2] = the module body's post-init ctx, carrying the
            // seeded effect slots. Apply `main` against it so effectful
            // programs (tasks/channels/unique) see the live universe.
            let post_init_ctx = params[2].unwrap_anyref().copied();
            apply_main(&mut caller, main_clo, &argv, post_init_ctx)?;
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_tokenize" => {
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            // params = [src_bytes]. Read the source ByteArray, run the
            // lexer, return the rendered token dump as a ByteArray. The
            // host backs the compiler-as-service contract; see interop.wat.
            let mut src = Vec::new();
            if let Some(r) = params[0].unwrap_anyref()
              && let Some(arr) = r.as_array(&caller).ok().flatten()
            {
              let len = arr.len(&caller).unwrap_or(0);
              src.reserve(len as usize);
              for i in 0..len {
                if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                  src.push(b as u8);
                }
              }
            }
            let src_str = String::from_utf8(src)
              .map_err(|e| Error::msg(format!("host_tokenize: source not UTF-8: {e}")))?;
            let out = crate::passes::ast::lexer::tokenize_debug(&src_str);

            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_tokenize byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_ast" => {
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            // params = [src_bytes]. Parse + render the AST dump (or a caret
            // diagnostic on parse error). See interop.wat.
            let mut src = Vec::new();
            if let Some(r) = params[0].unwrap_anyref()
              && let Some(arr) = r.as_array(&caller).ok().flatten()
            {
              let len = arr.len(&caller).unwrap_or(0);
              src.reserve(len as usize);
              for i in 0..len {
                if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                  src.push(b as u8);
                }
              }
            }
            let src_str = String::from_utf8(src)
              .map_err(|e| Error::msg(format!("host_ast: source not UTF-8: {e}")))?;
            let out = crate::passes::ast::parser::parse_debug(&src_str);

            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_ast byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_desugar" => {
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            // params = [src_bytes]. Parse + desugar, render the AST dump.
            let mut src = Vec::new();
            if let Some(r) = params[0].unwrap_anyref()
              && let Some(arr) = r.as_array(&caller).ok().flatten()
            {
              let len = arr.len(&caller).unwrap_or(0);
              src.reserve(len as usize);
              for i in 0..len {
                if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                  src.push(b as u8);
                }
              }
            }
            let src_str = String::from_utf8(src)
              .map_err(|e| Error::msg(format!("host_desugar: source not UTF-8: {e}")))?;
            let out = crate::passes::ast_desugar::desugar_debug(&src_str);

            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_desugar byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_scope" => {
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            // params = [src_bytes]. Parse + desugar + scope-analyse, render the scope tree.
            let mut src = Vec::new();
            if let Some(r) = params[0].unwrap_anyref()
              && let Some(arr) = r.as_array(&caller).ok().flatten()
            {
              let len = arr.len(&caller).unwrap_or(0);
              src.reserve(len as usize);
              for i in 0..len {
                if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                  src.push(b as u8);
                }
              }
            }
            let src_str = String::from_utf8(src)
              .map_err(|e| Error::msg(format!("host_scope: source not UTF-8: {e}")))?;
            let out = crate::passes::scopes::scope_debug(&src_str);

            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_scope byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_capture" => {
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            // params = [src_bytes]. Parse + desugar + capture, render the flow graph.
            let mut src = Vec::new();
            if let Some(r) = params[0].unwrap_anyref()
              && let Some(arr) = r.as_array(&caller).ok().flatten()
            {
              let len = arr.len(&caller).unwrap_or(0);
              src.reserve(len as usize);
              for i in 0..len {
                if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                  src.push(b as u8);
                }
              }
            }
            let src_str = String::from_utf8(src)
              .map_err(|e| Error::msg(format!("host_capture: source not UTF-8: {e}")))?;
            let out = crate::passes::types::capture_debug(&src_str);

            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_capture byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_types" => {
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            // params = [src_bytes]. Parse + desugar + capture + resolve, render the interface.
            let mut src = Vec::new();
            if let Some(r) = params[0].unwrap_anyref()
              && let Some(arr) = r.as_array(&caller).ok().flatten()
            {
              let len = arr.len(&caller).unwrap_or(0);
              src.reserve(len as usize);
              for i in 0..len {
                if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                  src.push(b as u8);
                }
              }
            }
            let src_str = String::from_utf8(src)
              .map_err(|e| Error::msg(format!("host_types: source not UTF-8: {e}")))?;
            let out = crate::passes::types::types_debug(&src_str);

            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_types byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_fmt" => {
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            // params = [src_bytes]. Parse, render the AST pretty-printer output.
            let mut src = Vec::new();
            if let Some(r) = params[0].unwrap_anyref()
              && let Some(arr) = r.as_array(&caller).ok().flatten()
            {
              let len = arr.len(&caller).unwrap_or(0);
              src.reserve(len as usize);
              for i in 0..len {
                if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                  src.push(b as u8);
                }
              }
            }
            let src_str = String::from_utf8(src)
              .map_err(|e| Error::msg(format!("host_fmt: source not UTF-8: {e}")))?;
            let out = crate::passes::ast::fmt::fmt_debug(&src_str);

            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_fmt byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_cps_module" => {
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            // params = [src_bytes]. Lower to module-level CPS IR, render it.
            let mut src = Vec::new();
            if let Some(r) = params[0].unwrap_anyref()
              && let Some(arr) = r.as_array(&caller).ok().flatten()
            {
              let len = arr.len(&caller).unwrap_or(0);
              src.reserve(len as usize);
              for i in 0..len {
                if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                  src.push(b as u8);
                }
              }
            }
            let src_str = String::from_utf8(src)
              .map_err(|e| Error::msg(format!("host_cps_module: source not UTF-8: {e}")))?;
            let out = crate::passes::cps::transform::cps_module_debug(&src_str);

            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_cps_module byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_cps_closures" => {
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            // params = [src_bytes]. Lower + closure-convert, render the CPS IR.
            let mut src = Vec::new();
            if let Some(r) = params[0].unwrap_anyref()
              && let Some(arr) = r.as_array(&caller).ok().flatten()
            {
              let len = arr.len(&caller).unwrap_or(0);
              src.reserve(len as usize);
              for i in 0..len {
                if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                  src.push(b as u8);
                }
              }
            }
            let src_str = String::from_utf8(src)
              .map_err(|e| Error::msg(format!("host_cps_closures: source not UTF-8: {e}")))?;
            let out = crate::passes::closures::cps_closures_debug(&src_str);

            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_cps_closures byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_cps_hoisted" => {
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            // params = [src_bytes]. Lower + convert + hoist, render the CPS IR.
            let mut src = Vec::new();
            if let Some(r) = params[0].unwrap_anyref()
              && let Some(arr) = r.as_array(&caller).ok().flatten()
            {
              let len = arr.len(&caller).unwrap_or(0);
              src.reserve(len as usize);
              for i in 0..len {
                if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                  src.push(b as u8);
                }
              }
            }
            let src_str = String::from_utf8(src)
              .map_err(|e| Error::msg(format!("host_cps_hoisted: source not UTF-8: {e}")))?;
            let out = crate::passes::closures::cps_hoisted_debug(&src_str);

            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_cps_hoisted byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_wat" => {
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            // params = [src_bytes]. Lower through codegen to WAT text.
            let mut src = Vec::new();
            if let Some(r) = params[0].unwrap_anyref()
              && let Some(arr) = r.as_array(&caller).ok().flatten()
            {
              let len = arr.len(&caller).unwrap_or(0);
              src.reserve(len as usize);
              for i in 0..len {
                if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                  src.push(b as u8);
                }
              }
            }
            let src_str = String::from_utf8(src)
              .map_err(|e| Error::msg(format!("host_wat: source not UTF-8: {e}")))?;
            let out = crate::passes::wasm::wat_debug(&src_str);

            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_wat byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        "host_marks" => {
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            // params = [src_bytes]. Run the debug-marks analysis, render it.
            let mut src = Vec::new();
            if let Some(r) = params[0].unwrap_anyref()
              && let Some(arr) = r.as_array(&caller).ok().flatten()
            {
              let len = arr.len(&caller).unwrap_or(0);
              src.reserve(len as usize);
              for i in 0..len {
                if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                  src.push(b as u8);
                }
              }
            }
            let src_str = String::from_utf8(src)
              .map_err(|e| Error::msg(format!("host_marks: source not UTF-8: {e}")))?;
            let out = crate::passes::debug_marks::marks_debug(&src_str);

            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_marks byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        #[cfg(feature = "compile")]
        "host_wat_pkg" => {
          linker.func_new("env", &name, ft, move |mut caller, params, results| {
            // params = [base_bytes, src_bytes]. Multi-module WAT rooted at base.
            let read_bytes = |caller: &mut wasmtime::Caller<'_, _>, v: &Val| -> Vec<u8> {
              let mut out = Vec::new();
              if let Some(r) = v.unwrap_anyref()
                && let Some(arr) = r.as_array(&*caller).ok().flatten()
              {
                let len = arr.len(&*caller).unwrap_or(0);
                out.reserve(len as usize);
                for i in 0..len {
                  if let Ok(Val::I32(b)) = arr.get(&mut *caller, i) {
                    out.push(b as u8);
                  }
                }
              }
              out
            };
            let base = read_bytes(&mut caller, &params[0]);
            let src = read_bytes(&mut caller, &params[1]);
            let base_str = String::from_utf8(base)
              .map_err(|e| Error::msg(format!("host_wat_pkg: base not UTF-8: {e}")))?;
            let src_str = String::from_utf8(src)
              .map_err(|e| Error::msg(format!("host_wat_pkg: source not UTF-8: {e}")))?;
            let out = crate::passes::wasm::wat_pkg_debug(&base_str, &src_str);

            let array_ty = wasmtime::ArrayType::new(
              caller.engine(),
              wasmtime::FieldType::new(wasmtime::Mutability::Var, wasmtime::StorageType::I8),
            );
            let alloc = wasmtime::ArrayRefPre::new(&mut caller, array_ty);
            let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
            let array = wasmtime::ArrayRef::new_fixed(&mut caller, &alloc, &elems)
              .map_err(|e| Error::msg(format!("host_wat_pkg byte array: {e}")))?;
            results[0] = Val::AnyRef(Some(array.to_anyref()));
            Ok(())
          }).map_err(|e| e.to_string())?;
        }
        _ => {
          let err_name = name.clone();
          linker.func_new("env", &name, ft, move |_caller, _params, _results| {
            Err(Error::msg(format!("builtin '{}' not yet implemented", err_name)))
          }).map_err(|e| e.to_string())?;
        }
      }
    }
  }

  let instance = linker.instantiate(&mut store, &module).map_err(|e| e.to_string())?;

  // Find the entry wrapper. compile_package always exports the entry
  // under its canonical URL `./<basename>`. We scan exports rather
  // than reconstructing the URL so finkrt (which has no source path
  // at run-time) and the CLI share one code path.
  let entry_wrapper_name = find_entry_wrapper(&module)?;
  let entry_wrapper = instance.get_func(&mut store, &entry_wrapper_name)
    .ok_or_else(|| format!("no '{entry_wrapper_name}' export"))?;

  // Host-side: turn the wrapper-done cont id into a fink anyref via
  // `wrap_host_cont_3`. The per-module wrapper signature is host-
  // neutral (`(ref null any) -> ()`); host-bridge mechanics
  // (i32 -> anyref) live on the host side of the boundary. Fn3
  // adapter is required because the apply shim now dispatches all
  // closures as Fn3.
  let wrap_host_cont = instance.get_func(&mut store, "wrap_host_cont_3")
    .ok_or_else(|| "no wrap_host_cont_3 export".to_string())?;
  let mut entry_cont_out = [Val::AnyRef(None)];
  wrap_host_cont.call(&mut store, &[Val::I32(CONT_WRAPPER_DONE)], &mut entry_cont_out)
    .map_err(|e| e.to_string())?;
  let entry_cont = entry_cont_out[0];

  if let Err(e) = entry_wrapper.call(&mut store, &[entry_cont], &mut []) {
    // Translate the wasmtime trap into a Diagnostic via the linked
    // binary's debug marks. Render with the pretty caret+context form
    // if we have source for the failing module; one-line otherwise.
    let entry_url = wasm.id_to_url.values().next().cloned().unwrap_or_default();
    let diag = super::trap::diagnose(&e, wasm, &entry_url);
    let provider = super::trap::PackageSourceProvider::new(wasm);
    let pretty = crate::errors::format_diagnostic(
      &provider, &diag, &crate::errors::FormatOptions::default(),
    );
    return Err(pretty);
  }

  // Drive any resumes the wasm scheduler handed off via host_yield.
  // Each call may itself yield further resumes, so loop until the
  // queue is empty.
  let invoke_resume = instance.get_func(&mut store, "invoke_resume");
  if let Some(invoke) = invoke_resume {
    loop {
      let pending = std::mem::take(&mut exit_state.lock().unwrap().pending_resumes);
      if pending.is_empty() {
        break;
      }
      for (resume_owned, ctx_owned) in pending {
        let resume_rooted = resume_owned.to_rooted(&mut store);
        let ctx_val = match ctx_owned {
          Some(c) => Val::AnyRef(Some(c.to_rooted(&mut store))),
          None => Val::AnyRef(None),
        };
        // Placeholder value for yield-style resume (unit). For io,
        // host would substitute the actual io result.
        let unit_val = Val::AnyRef(Some(AnyRef::from_i31(&mut store, I31::wrapping_i32(0))));
        invoke
          .call(&mut store, &[Val::AnyRef(Some(resume_rooted)), unit_val, ctx_val], &mut [])
          .map_err(|e| crate::passes::wasm::annotate_func_indices(
            &format!("invoke_resume: {e}"), bytes))?;
      }
    }
  }

  Ok(exit_state.lock().unwrap().exit_code)
}

/// Scan module exports for the entry wrapper. compile_package emits
/// each module's wrapper under its canonical URL, and the entry's
/// canonical URL is always `./<basename>`. Picks the first such export.
fn find_entry_wrapper(module: &Module) -> Result<String, String> {
  for export in module.exports() {
    let name = export.name();
    if name.starts_with("./")
      && let ExternType::Func(_) = export.ty()
    {
      return Ok(name.to_string());
    }
  }
  Err("no entry wrapper export (expected one starting with './')".into())
}

/// Look up `key` in `rec` by raw bytes. Calls the interop helper
/// `rec_get_by_bytes` on the running instance — host wraps key bytes
/// into a `$ByteArray`, hands to the helper, gets a fink anyref back
/// (or null if the key is absent / value is itself null).
fn lookup_export_by_bytes(
  caller: &mut Caller<'_, ()>,
  rec: Rooted<AnyRef>,
  key: &[u8],
) -> Result<Option<Rooted<AnyRef>>, Error> {
  let rec_get_by_bytes = caller.get_export("rec_get_by_bytes")
    .and_then(|e| e.into_func())
    .ok_or_else(|| Error::msg("no rec_get_by_bytes export"))?;
  let array_ty = ArrayType::new(
    caller.engine(),
    FieldType::new(Mutability::Var, StorageType::I8),
  );
  let alloc = ArrayRefPre::new(&mut *caller, array_ty);
  let elems: Vec<Val> = key.iter().map(|&b| Val::I32(b as i32)).collect();
  let array = ArrayRef::new_fixed(&mut *caller, &alloc, &elems)
    .map_err(|e| Error::msg(format!("key bytes alloc: {e}")))?;
  let mut out = [Val::AnyRef(None)];
  rec_get_by_bytes.call(&mut *caller,
    &[Val::AnyRef(Some(rec)), Val::AnyRef(Some(array.to_anyref()))],
    &mut out)?;
  Ok(match out[0] {
    Val::AnyRef(Some(r)) => Some(r),
    _ => None,
  })
}


/// Apply `main_clo` with the program's cli args and a fresh done
/// continuation (cont id 2). Called from inside `host_invoke_cont` so
/// `main_clo` stays rooted on the wasm stack.
fn apply_main(
  caller: &mut Caller<'_, ()>,
  main_clo: Rooted<AnyRef>,
  argv: &[Vec<u8>],
  ctx: Option<Rooted<AnyRef>>,
) -> Result<(), Error> {
  // Fn3 pipeline: wrap_host_cont_3 + apply_3 with the post-init ctx the
  // entry module body produced (carries the seeded effect slots).
  let wrap_host_cont = caller.get_export("wrap_host_cont_3")
    .and_then(|e| e.into_func())
    .ok_or_else(|| Error::msg("no wrap_host_cont_3 export"))?;
  let args_empty = caller.get_export("args_empty")
    .and_then(|e| e.into_func())
    .ok_or_else(|| Error::msg("no args_empty export"))?;
  let args_prepend = caller.get_export("args_prepend")
    .and_then(|e| e.into_func())
    .ok_or_else(|| Error::msg("no args_prepend export"))?;
  let str_wrap = caller.get_export("str_wrap_bytes")
    .and_then(|e| e.into_func())
    .ok_or_else(|| Error::msg("no str_wrap_bytes export"))?;
  let apply_fn = caller.get_export("apply_3")
    .and_then(|e| e.into_func())
    .ok_or_else(|| Error::msg("no apply_3 export"))?;
  let empty_ctx_fn = caller.get_export("empty_ctx")
    .and_then(|e| e.into_func())
    .ok_or_else(|| Error::msg("no empty_ctx export"))?;

  // done_cont = wrap_host_cont(CONT_MAIN_DONE).
  let mut done_out = [Val::AnyRef(None)];
  wrap_host_cont.call(&mut *caller, &[Val::I32(CONT_MAIN_DONE)], &mut done_out)?;
  let done_cont = done_out[0];

  // Materialise each cli arg as a $Str.
  let array_ty = ArrayType::new(
    caller.engine(),
    FieldType::new(Mutability::Var, StorageType::I8),
  );
  let alloc = ArrayRefPre::new(&mut *caller, array_ty);
  let mut main_args_vals: Vec<Val> = vec![done_cont];
  for bytes in argv {
    let elems: Vec<Val> = bytes.iter().map(|&b| Val::I32(b as i32)).collect();
    let array = ArrayRef::new_fixed(&mut *caller, &alloc, &elems)
      .map_err(|e| Error::msg(format!("byte array alloc: {e}")))?;
    let mut wrapped = [Val::AnyRef(None)];
    str_wrap.call(&mut *caller, &[Val::AnyRef(Some(array.to_anyref()))], &mut wrapped)?;
    main_args_vals.push(wrapped[0]);
  }

  // Cons-chain the args (cont at head, then argv in order).
  let mut acc_out = [Val::AnyRef(None)];
  args_empty.call(&mut *caller, &[], &mut acc_out)?;
  let mut acc = acc_out[0];
  for v in main_args_vals.iter().rev() {
    let mut next = [Val::AnyRef(None)];
    args_prepend.call(&mut *caller, &[*v, acc], &mut next)?;
    acc = next[0];
  }

  // Apply main against the post-init ctx. Fall back to a fresh
  // empty_ctx only if the host received no ctx (should not happen on
  // the ctx-aware pipeline).
  let ctx_val = match ctx {
    Some(c) => Val::AnyRef(Some(c)),
    None => {
      let mut ctx_out = [Val::AnyRef(None)];
      empty_ctx_fn.call(&mut *caller, &[], &mut ctx_out)?;
      ctx_out[0]
    }
  };
  apply_fn.call(&mut *caller,
    &[acc, ctx_val, Val::AnyRef(Some(main_clo))],
    &mut [])?;
  Ok(())
}

/// Inspect an anyref and store its numeric form into the exit code
/// slot. Bools/i31s and `$Num` structs map to integers; anything else
/// leaves the slot untouched.
fn capture_exit_code(
  caller: &mut Caller<'_, ()>,
  val: Option<&Val>,
  exit: &Arc<Mutex<ExitState>>,
) {
  let Some(Val::AnyRef(Some(r))) = val else { return; };
  if let Ok(Some(i31)) = r.as_i31(&*caller) {
    exit.lock().unwrap().exit_code = i31.get_i32() as i64;
    return;
  }
  if let Ok(Some(st)) = r.as_struct(&*caller) {
    match st.field(&mut *caller, 0) {
      Ok(Val::I64(v)) => {
        // $Int subtype: field 0 is i64.
        exit.lock().unwrap().exit_code = v;
      }
      Ok(Val::F64(bits)) => {
        // $F64 / $Decimal: field 0 is f64.
        exit.lock().unwrap().exit_code = f64::from_bits(bits) as i64;
      }
      _ => {}
    }
  }
}

/// Extract an i32 from a wasm value (i31ref, `$F64`/`$Decimal` struct, or `$Int` struct).
fn extract_i32(caller: &mut Caller<'_, ()>, val: &Val) -> Result<i32, Error> {
  let any = val.unwrap_anyref()
    .ok_or_else(|| Error::msg("expected non-null value"))?;
  if let Ok(Some(i31)) = any.as_i31(&*caller) {
    return Ok(i31.get_i32());
  }
  if let Ok(Some(s)) = any.as_struct(&*caller) {
    match s.field(&mut *caller, 0) {
      Ok(Val::I64(v)) => return Ok(v as i32),
      Ok(Val::F64(bits)) => return Ok(f64::from_bits(bits) as i32),
      _ => {}
    }
  }
  Err(Error::msg("cannot extract i32 from value"))
}

// -- bless support ---------------------------------------------------------
//
// host_bless receives a fink $List of `[[mid, cid], actual]`. These helpers
// walk that structure into plain data and apply the rewrites.

/// One resolved blessing: which module + call site, and the actual value.
#[cfg(feature = "compile")]
struct BlessItem {
  mid: u32,
  cid: u32,
  actual: String,
}

/// Read a fink $List (cons cells ending in $Nil) into a Vec of its head refs.
/// A $Cons is a struct `(head, tail)`; $Nil has no fields (field read fails).
#[cfg(feature = "compile")]
fn read_cons_list(
  caller: &mut Caller<'_, ()>,
  list: Option<Rooted<AnyRef>>,
) -> Vec<Val> {
  let mut out = Vec::new();
  let mut cur = list;
  while let Some(r) = cur {
    let Ok(Some(st)) = r.as_struct(&*caller) else { break };
    // A `[...]` value is a $Tuple { type_id: i32, tup_payload: $List } wrapping
    // the cons list. Detect it (field 0 is the i32 type_id, not an anyref head)
    // and descend into its payload so the walk sees the bare cons cells.
    if let Ok(Val::I32(_)) = st.field(&mut *caller, 0) {
      cur = match st.field(&mut *caller, 1) {
        Ok(Val::AnyRef(payload)) => payload,
        _ => break,
      };
      continue;
    }
    // $Nil is an empty struct -> no field 0. $Cons has (head, tail).
    let Ok(head) = st.field(&mut *caller, 0) else { break };
    out.push(head);
    cur = match st.field(&mut *caller, 1) {
      Ok(Val::AnyRef(next)) => next,
      _ => break,
    };
  }
  out
}

/// Read a $Str value's bytes via the exported `bytes` function.
#[cfg(feature = "compile")]
fn read_str(caller: &mut Caller<'_, ()>, val: &Val) -> Result<String, Error> {
  let bytes_fn = caller.get_export("_str_read_bytes")
    .and_then(|e| e.into_func())
    .ok_or_else(|| Error::msg("host_bless: no `_str_read_bytes` export"))?;
  let mut out = [Val::AnyRef(None)];
  bytes_fn.call(&mut *caller, std::slice::from_ref(val), &mut out)
    .map_err(|e| Error::msg(format!("host_bless: bytes() failed: {e}")))?;
  let arr = out[0].unwrap_anyref()
    .and_then(|r| r.as_array(&*caller).ok().flatten())
    .ok_or_else(|| Error::msg("host_bless: bytes() did not return an array"))?;
  let len = arr.len(&*caller).unwrap_or(0);
  let mut buf = Vec::with_capacity(len as usize);
  for i in 0..len {
    if let Ok(Val::I32(b)) = arr.get(&mut *caller, i) {
      buf.push(b as u8);
    }
  }
  String::from_utf8(buf).map_err(|e| Error::msg(format!("host_bless: actual not UTF-8: {e}")))
}

/// Walk the blessables list `[[[mid, cid], actual], ...]` into BlessItems.
#[cfg(feature = "compile")]
fn read_bless_list(
  caller: &mut Caller<'_, ()>,
  list: Option<Rooted<AnyRef>>,
) -> Result<Vec<BlessItem>, Error> {
  let mut items = Vec::new();
  for entry in read_cons_list(caller, list) {
    // entry = [[mid, cid], actual]
    let Val::AnyRef(entry_ref) = entry else { continue };
    let parts = read_cons_list(caller, entry_ref);
    if parts.len() < 2 { continue; }
    // parts[0] = [mid, cid]
    let Val::AnyRef(loc_ref) = &parts[0] else { continue };
    let loc = read_cons_list(caller, *loc_ref);
    if loc.len() < 2 { continue; }
    let mid = extract_i32(caller, &loc[0])? as u32;
    let cid = extract_i32(caller, &loc[1])? as u32;
    let actual = read_str(caller, &parts[1])?;
    items.push(BlessItem { mid, cid, actual });
  }
  Ok(items)
}

/// Group blessings by module, resolve each to its expectation span, and rewrite
/// the source files in place. Returns the count of expectations applied.
#[cfg(feature = "compile")]
fn apply_bless_items(
  spans: &std::collections::HashMap<(u32, u32), crate::passes::ast::lexer::Loc>,
  urls: &std::collections::HashMap<u32, String>,
  sources: &std::collections::BTreeMap<String, String>,
  items: Vec<BlessItem>,
) -> u32 {
  use std::collections::BTreeMap;
  // Group by mid.
  let mut by_mid: BTreeMap<u32, Vec<BlessItem>> = BTreeMap::new();
  for it in items {
    by_mid.entry(it.mid).or_default().push(it);
  }

  let mut applied = 0u32;
  for (mid, group) in by_mid {
    let Some(url) = urls.get(&mid) else { continue };
    let Some(source) = sources.get(url) else { continue };
    // Only real on-disk files are blessable (virtual stdlib urls are not).
    if !std::path::Path::new(url).exists() { continue; }

    let mut blesses = Vec::new();
    for it in &group {
      let Some(loc) = spans.get(&(mid, it.cid)) else { continue };
      blesses.push(crate::runner::bless::Bless { call: *loc, actual: it.actual.clone() });
    }
    if blesses.is_empty() { continue; }

    match crate::runner::bless::apply_blesses(source, url, &blesses) {
      Ok(new_src) => {
        if std::fs::write(url, new_src).is_ok() {
          applied += blesses.len() as u32;
        }
      }
      Err(e) => {
        eprintln!("bless: {url}: {e}");
      }
    }
  }
  applied
}

