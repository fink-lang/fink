//! Runner — executes compiled WASM binaries under Wasmtime.
//!
//! Wires the user program's IO channels (stdin/stdout/stderr) to host
//! streams, sets up the scheduler, and returns the exit code from `main`.

#[cfg(feature = "compile")]
use std::path::Path;
use std::sync::{Arc, Mutex};

pub mod wasmtime_runner;
#[cfg(feature = "runtime")]
pub mod trap;
#[cfg(feature = "compile")]
pub mod bless;

/// Shared, thread-safe write stream (stdout or stderr).
pub type IoStream = Arc<Mutex<dyn std::io::Write + Send>>;

/// Shared, thread-safe read stream (stdin).
pub type IoReadStream = Arc<Mutex<dyn std::io::Read + Send>>;

pub struct RunOptions {
  pub debug: bool,
  /// Source label shown in the debugger (e.g. the input file path).
  pub source_label: String,
}

impl Default for RunOptions {
  fn default() -> Self {
    Self { debug: false, source_label: "fink".into() }
  }
}

/// Compile source and run it. Returns the exit code from main.
///
/// `args` is the CLI argv passed to `main` — `argv[0]` is the program name.
#[cfg(feature = "compile")]
pub fn run_source(
  mut opts: RunOptions,
  src: &str,
  path: &str,
  args: Vec<Vec<u8>>,
  stdin: IoReadStream,
  stdout: IoStream,
  stderr: IoStream,
) -> Result<i64, String> {
  if opts.source_label == "fink" {
    opts.source_label = path.to_string();
  }
  let wasm = crate::to_wasm(src, path)?;
  wasmtime_runner::run(&opts, &wasm, args, stdin, stdout, stderr)
}

/// Read a file and run it. Supports .fnk source and .wasm binaries.
/// Returns the exit code from main.
///
/// For `.fnk` entries, constructs a `FileSourceLoader` and calls
/// `compile_package` — this is the multi-module path, used by both
/// `fink run` and any other filesystem-backed invocation.
///
/// `args` is the CLI argv passed to `main` — `argv[0]` is the program name.
#[cfg(feature = "compile")]
pub fn run_file(
  mut opts: RunOptions,
  path: &str,
  args: Vec<Vec<u8>>,
  stdin: IoReadStream,
  stdout: IoStream,
  stderr: IoStream,
) -> Result<i64, String> {
  if opts.source_label == "fink" {
    opts.source_label = path.to_string();
  }

  if path.ends_with(".fnk") {
    let mut loader = crate::passes::modules::StdlibLoader::new(
      crate::passes::modules::FileSourceLoader::new(),
    );
    let wasm = crate::compile_package(std::path::Path::new(path), &mut loader, crate::passes::wasm::emit::Interop::Rust)?;
    return wasmtime_runner::run(&opts, &wasm, args, stdin, stdout, stderr);
  }

  let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
  if bytes.starts_with(b"\0asm") {
    let wasm = crate::passes::Wasm {
      binary: bytes,
      mappings: Vec::new(),
      marks: Vec::new(),
      id_to_url: std::collections::BTreeMap::new(),
      module_sources: std::collections::BTreeMap::new(),
    };
    wasmtime_runner::run(&opts, &wasm, args, stdin, stdout, stderr)
  } else {
    Err("only .fnk and .wasm files are supported".into())
  }
}

/// Run fink source read from stdin. The entry source is `src`; its
/// `import './...'` deps resolve off-disk relative to the current working
/// directory, with embedded stdlib served as usual. Lets `fink run -`
/// drive a real multi-module program (e.g. a generated test aggregator).
#[cfg(feature = "compile")]
pub fn run_stdin(
  mut opts: RunOptions,
  src: &str,
  args: Vec<Vec<u8>>,
  stdin: IoReadStream,
  stdout: IoStream,
  stderr: IoStream,
) -> Result<i64, String> {
  // Entry lives at `<cwd>/<stdin>.fnk` so deps resolve against the cwd.
  let entry_path = std::env::current_dir()
    .map_err(|e| format!("cannot read cwd: {e}"))?
    .join("<stdin>.fnk");
  if opts.source_label == "fink" {
    opts.source_label = "<stdin>".to_string();
  }
  let mut loader = crate::passes::modules::StdlibLoader::new(
    crate::passes::modules::OverlayLoader::new(
      entry_path.clone(),
      src.to_string(),
      crate::passes::modules::FileSourceLoader::new(),
    ),
  );
  let wasm = crate::compile_package(&entry_path, &mut loader, crate::passes::wasm::emit::Interop::Rust)?;
  wasmtime_runner::run(&opts, &wasm, args, stdin, stdout, stderr)
}

/// Discover `*.test.fnk` files under the cwd, synthesize an aggregator that
/// imports them all and calls `test_all`, and run it. Backs `fink test`.
///
/// `target` selects the files: `None` -> every `*.test.fnk`; a bare name
/// `bool` -> `bool.test.fnk`; anything with `/` -> that exact relative path.
/// Globs are resolved by the discovery walk, not the shell.
#[cfg(feature = "compile")]
pub fn run_tests(
  opts: RunOptions,
  target: Option<&str>,
  bless: bool,
  args: Vec<Vec<u8>>,
  stdin: IoReadStream,
  stdout: IoStream,
  stderr: IoStream,
) -> Result<i64, String> {
  let cwd = std::env::current_dir().map_err(|e| format!("cannot read cwd: {e}"))?;
  let mut files: Vec<String> = Vec::new();
  collect_test_files(&cwd, &cwd, &mut files)?;
  files.sort();

  let selected: Vec<String> = match target {
    None => files,
    Some(t) if t.contains('/') => files.into_iter().filter(|f| f == t).collect(),
    Some(t) => {
      let leaf = format!("{t}.test.fnk");
      files.into_iter().filter(|f| f.ends_with(&leaf)).collect()
    }
  };

  if selected.is_empty() {
    return Err(format!("no test files match: {}", target.unwrap_or("*.test.fnk")));
  }

  let mut src = String::from("{test_all} = import 'std/testing.fnk'\n");
  // Load the standard prelude for effect so intrinsics' protocol impls (fmt,
  // ...) are registered regardless of which test files import them. The
  // aggregator is synthesized (no user source), so this shifts no locs.
  src.push_str("import 'std/prelude.fnk'\n");
  for f in &selected {
    src.push_str(&format!("import './{f}'\n"));
  }
  // `test_all` takes an explicit bless flag (a bool), not the CLI argv -- the
  // aggregator translates `--bless` intent into the literal.
  let bless_lit = if bless { "true" } else { "false" };
  src.push_str(&format!("main = fn ..args:\n  test_all {bless_lit}\n"));

  run_stdin(opts, &src, args, stdin, stdout, stderr)
}

/// Recursively collect repo-relative paths of `*.test.fnk` files under
/// `dir`, skipping `target/` and hidden directories.
#[cfg(feature = "compile")]
fn collect_test_files(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), String> {
  let entries = std::fs::read_dir(dir)
    .map_err(|e| format!("cannot read dir {}: {e}", dir.display()))?;
  for entry in entries {
    let entry = entry.map_err(|e| e.to_string())?;
    let path = entry.path();
    let name = entry.file_name();
    let name = name.to_string_lossy();
    // Skip dot-files and dot-dirs (.git, .brain, ...) entirely.
    if name.starts_with('.') {
      continue;
    }
    if path.is_dir() {
      if name == "target" {
        continue;
      }
      collect_test_files(root, &path, out)?;
    } else if name.ends_with(".test.fnk")
      && let Ok(rel) = path.strip_prefix(root)
    {
      out.push(rel.to_string_lossy().into_owned());
    }
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use std::sync::{Arc, Mutex};
  use wasmtime::{
    AnyRef, ArrayRef, ArrayRefPre, ArrayType, Config, Engine, Error, ExternType,
    FieldType, I31, Linker, Module, Mutability, Rooted, Store, StorageType, Val,
  };

  /// Hardcoded cli args passed to `main` when the source defines it.
  /// Tests that exercise cli arg behaviour (e.g. pattern-matching on
  /// `..args`) must match this fixture exactly.
  const TEST_CLI_ARGS: &[&[u8]] = &[b"test", b"alpha", b"beta"];

  /// Hardcoded stdin contents delivered to the program when it does
  /// `read stdin, N`. Matches the convention of the existing
  /// `run_main` helper for parity.
  const TEST_STDIN: &[u8] = b"hello from stdin";

  /// Test-side capture of host-channel writes during a run. Keyed by
  /// channel tag (0=stdin, 1=stdout, 2=stderr). Each write appends a
  /// chunk of bytes to the corresponding stream.
  ///
  /// Set up before instantiation, drained when formatting results.
  #[derive(Default)]
  struct IoCapture {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    /// Cursor into TEST_STDIN — advances as `host_read_sync` is called.
    stdin_cursor: usize,
    /// Resume closures handed off by `host_yield`. Drained after the
    /// entry call returns; each is fed to `_invoke_resume` to re-enter
    /// the userland scheduler.
    pending_resumes: Vec<(wasmtime::OwnedRooted<AnyRef>, Option<wasmtime::OwnedRooted<AnyRef>>)>,
  }

  impl IoCapture {
    fn append(&mut self, tag: i32, bytes: &[u8]) {
      match tag {
        1 => self.stdout.extend_from_slice(bytes),
        2 => self.stderr.extend_from_slice(bytes),
        _ => {} // Unknown tags ignored for now.
      }
    }

    /// Pop up to `size` bytes off the stdin buffer, advancing the
    /// cursor. Returns whatever's available (possibly empty).
    fn read_stdin(&mut self, size: usize) -> &'static [u8] {
      let start = self.stdin_cursor;
      let end = (start + size).min(TEST_STDIN.len());
      self.stdin_cursor = end;
      &TEST_STDIN[start..end]
    }
  }

  enum TestResult {
    Num(f64),
    I64(i64),
    U64(u64),
    Bool(bool),
    Str(Vec<u8>),
    None,
  }

  /// Run a bare-expression Fink source through the IR pipeline and
  /// return the value the done continuation receives, stringified.
  ///
  /// If the program performed any IO writes (to stdout/stderr via
  /// `>>` against `import 'std/io.fnk'` channels), the result is
  /// rendered as a multi-line block:
  ///
  /// ```text
  /// <exit value>
  /// stdout == ":
  ///   <line>
  ///   <line>
  /// stderr == ":
  ///   <line>
  /// ```
  ///
  /// Pure-value programs render as a single line (the value's textual
  /// representation), matching the existing test conventions.
  ///
  /// Default test runner: asserts on the program's return value only.
  /// stdout/stderr are still captured internally (the host needs the
  /// IO channels) but are NOT rendered into the result, so incidental
  /// stream output (debug probes, a program that writes to stderr for
  /// its own reasons) never pollutes the assertion. Use
  /// `run_capture_io` for tests that deliberately assert on stream
  /// output.
  #[allow(unused)]
  fn run(src: &str) -> String {
    run_inner(src, false)
  }

  /// IO-asserting test runner: appends `stdout == ":` / `stderr == ":`
  /// blocks after the headline value, so tests can assert on captured
  /// stream output. Used only by the IO tests (std/io.test.fnk).
  #[allow(unused)]
  fn run_capture_io(src: &str) -> String {
    run_inner(src, true)
  }

  fn run_inner(src: &str, capture_io: bool) -> String {
    let io_capture: Arc<Mutex<IoCapture>> = Arc::new(Mutex::new(IoCapture::default()));
    let result = exec_ir_module(src, io_capture.clone());

    // Format the headline value. Unit-shaped results (the channel-send
    // success is rendered as Bool(false) by the runtime; module bodies
    // that end with a side-effect propagate that) are suppressed when
    // IO blocks follow — the test fixtures expect just the IO content
    // when there's no meaningful return value. Only relevant when
    // rendering IO blocks.
    let cap_has_io = capture_io && {
      let cap = io_capture.lock().unwrap();
      !cap.stdout.is_empty() || !cap.stderr.is_empty()
    };
    let headline = match result {
      Ok(TestResult::Num(v)) => {
        if v == v.floor() && v.abs() < 1e15 { format!("{}", v as i64) }
        else { format!("{}", v) }
      }
      Ok(TestResult::I64(v)) => format!("{v}"),
      Ok(TestResult::U64(v)) => format!("{v}"),
      // Bool(false) when followed by IO is treated as "unit / void" —
      // the channel-send completion fires the cont with what the
      // runtime considers a unit value. Tests with explicit boolean
      // results never have IO blocks following, so this is safe.
      Ok(TestResult::Bool(b)) => {
        if cap_has_io && !b { String::new() } else { format!("{}", b) }
      }
      Ok(TestResult::Str(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
      Ok(TestResult::None) => String::new(),
      // Trap errors are already rendered via `format_diagnostic` --
      // their first line is the source line where the trap occurred.
      // Other failures (compile, link, etc.) get the legacy "ERROR: ..."
      // prefix so the test format stays stable.
      Err(e) => {
        let s = e.to_string();
        // Heuristic: if the error has a `url:line:col` reference line
        // (any line matching `<...>:<digits>:<digits>` at column 0),
        // it came from format_diagnostic and is already user-facing.
        let looks_like_diag = s.lines().any(|l| {
          let mut parts = l.rsplitn(3, ':');
          let Some(col) = parts.next() else { return false };
          let Some(line) = parts.next() else { return false };
          col.chars().all(|c| c.is_ascii_digit())
            && line.chars().all(|c| c.is_ascii_digit())
        });
        if looks_like_diag { s } else { format!("ERROR: {}", strip_wasm_offsets(&s)) }
      }
    };

    // Default runner: return value only, ignore captured streams.
    if !capture_io {
      return headline;
    }

    // If IO occurred, emit the multi-stream block format.
    let cap = io_capture.lock().unwrap();
    if cap.stdout.is_empty() && cap.stderr.is_empty() {
      return headline;
    }

    let mut out = headline;
    if !cap.stdout.is_empty() {
      if !out.is_empty() { out.push('\n'); }
      out.push_str("stdout == \":");
      let s = String::from_utf8_lossy(&cap.stdout);
      for line in s.split('\n').filter(|l| !l.is_empty()) {
        out.push_str(&format!("\n  {line}"));
      }
    }
    if !cap.stderr.is_empty() {
      out.push('\n');
      out.push_str("stderr == \":");
      let s = String::from_utf8_lossy(&cap.stderr);
      for line in s.split('\n').filter(|l| !l.is_empty()) {
        out.push_str(&format!("\n  {line}"));
      }
    }
    out
  }

  /// Strip wasm instruction byte offsets from a wasmtime trap backtrace.
  /// Lines like `    0:   0x124d - <unknown>!fn_name` become
  /// `    0:  <unknown>!fn_name`. The offsets shift on any change that
  /// grows the runtime binary, which is incidental to what tests assert
  /// (the trap's call chain).
  fn strip_wasm_offsets(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, line) in s.split('\n').enumerate() {
      if i > 0 { out.push('\n'); }
      let trimmed = line.trim_start();
      let leading = &line[..line.len() - trimmed.len()];
      if let Some(colon) = trimmed.find(':')
        && !trimmed[..colon].is_empty()
        && trimmed[..colon].chars().all(|c| c.is_ascii_digit())
        && let Some(rest) = trimmed[colon + 1..].trim_start().strip_prefix("0x")
      {
        let hex_end = rest.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(rest.len());
        if let Some(after_dash) = rest[hex_end..].strip_prefix(" - ") {
          out.push_str(leading);
          out.push_str(&trimmed[..colon + 1]);
          out.push_str("  ");
          out.push_str(after_dash);
          continue;
        }
      }
      out.push_str(line);
    }
    out
  }

  /// Hybrid loader for runner tests — entry source is registered at a
  /// synthetic disk path inside `src/runner/`, dep imports resolve
  /// against the real fixture tree (`src/runner/test_modules/...`).
  struct PkgRunnerLoader {
    entry_abs_path: std::path::PathBuf,
    entry_source: String,
    disk: crate::passes::modules::FileSourceLoader,
  }

  impl crate::passes::modules::SourceLoader for PkgRunnerLoader {
    fn load(&mut self, path: &std::path::Path) -> Result<String, String> {
      if path == self.entry_abs_path {
        Ok(self.entry_source.clone())
      } else {
        crate::passes::modules::SourceLoader::load(&mut self.disk, path)
      }
    }
  }

  fn exec_ir_module(src: &str, io_capture: Arc<Mutex<IoCapture>>) -> Result<TestResult, String> {
    // Anchor the entry at `src/runner/test.fnk` so relative imports
    // like `./test_modules/entry.fnk` reach the real fixture tree on
    // disk.
    let entry_abs_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
      .join("src/runner/test.fnk");
    let mut loader = PkgRunnerLoader {
      entry_abs_path: entry_abs_path.clone(),
      entry_source: src.to_string(),
      disk: crate::passes::modules::FileSourceLoader::new(),
    };
    let pkg = crate::passes::wasm::compile_package::compile_package(
      &entry_abs_path, &mut loader,
    )?;
    let emit_out = crate::passes::wasm::emit::emit_with_offsets(
      &pkg.fragment, crate::passes::wasm::emit::Interop::Rust,
    );
    let bytes = emit_out.binary.clone();
    let (marks, mappings) = crate::passes::wasm::compile_package::finalize_marks(&pkg, &emit_out);
    let wasm_bundle = crate::passes::Wasm {
      binary: emit_out.binary,
      mappings,
      marks,
      id_to_url: pkg.id_to_url.clone(),
      module_sources: pkg.module_sources.clone(),
    };

    let mut config = Config::new();
    config.wasm_gc(true);
    config.wasm_function_references(true);
    config.wasm_tail_call(true);
    let engine = Engine::new(&config).map_err(|e| e.to_string())?;
    let module = Module::new(&engine, &bytes)
      .map_err(|e| crate::passes::wasm::annotate_func_indices(&format!("{e:#}"), &bytes))?;
    let mut store = Store::new(&engine, ());
    let mut linker = Linker::new(&engine);

    let captured: Arc<Mutex<Option<TestResult>>> = Arc::new(Mutex::new(None));

    for imp in module.imports() {
      if imp.module() == "env"
        && let ExternType::Func(ft) = imp.ty()
      {
        let name = imp.name().to_string();
        match name.as_str() {
          "host_invoke_cont" => {
            let captured_clone = captured.clone();
            linker.func_new("env", &name, ft, move |mut caller, params, _results| {
              let cont_id = params[0].unwrap_i32();
              let args_any = params[1].unwrap_anyref()
                .ok_or_else(|| Error::msg("host_invoke_cont: null args"))?;
              let cons = args_any.unwrap_struct(&caller)?;

              // Cont id 1: wrapper's cont — args = [last_expr, main_clo].
              // Cont id 2: main's cont — args = [main_result].
              //
              // For id=1: capture last_expr as the test result, then if
              // main_clo is a usable closure (non-null, non-Nil), tail-
              // call apply(main_args, main_clo) from inside this
              // callback so the anyrefs stay live (no cross-call rooting
              // needed). The id=2 callback overwrites captured with
              // main's actual result.

              // Extract args[0] = last_expr (or main_result for id=2).
              let head = match cons.field(&mut caller, 0) {
                Ok(h) => h,
                Err(_) => {
                  *captured_clone.lock().unwrap() = Some(TestResult::None);
                  return Ok(());
                }
              };

              // Capture the head as a TestResult — this is either
              // last_expr (id=1, may be overwritten if main runs) or
              // main's result (id=2, final answer).
              capture_test_result(&mut caller, &head, &captured_clone)?;

              // Only id=1 (wrapper cont) carries a second arg (exports_rec).
              if cont_id != 1 {
                return Ok(());
              }

              // Walk the cons tail to get args[1] = exports_rec.
              let tail_val = cons.field(&mut caller, 1).ok();
              let exports_rec = match tail_val {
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

              // Look up `main` in the exports rec via the interop
              // helper (host wraps b"main" -> $Str -> dict.wat:get).
              let main_clo = match lookup_export_by_bytes(
                &mut caller, exports_rec, b"main")? {
                Some(r) => r,
                None => return Ok(()),
              };

              // Main exists. Reset captured (last_expr was provisional)
              // and apply main with the cli args. The host_invoke_cont
              // callback for cont_id=2 will capture main's actual result.
              *captured_clone.lock().unwrap() = None;

              // params[2] = the module body's post-init ctx (seeded
              // effect slots). Apply `main` against it so effectful
              // programs see the live universe.
              let post_init_ctx = params[2].unwrap_anyref().copied();
              run_main_in_callback(&mut caller, main_clo, post_init_ctx)?;

              Ok(())
            }).map_err(|e| e.to_string())?;
          }
          "host_yield" => {
            let cap = io_capture.clone();
            linker.func_new("env", &name, ft, move |mut caller, params, _results| {
              let resume = params[0].unwrap_anyref()
                .ok_or_else(|| Error::msg("host_yield: null resume"))?;
              let resume_owned = resume.to_owned_rooted(&mut caller)?;
              let ctx_owned = match params[1].unwrap_anyref() {
                Some(c) => Some(c.to_owned_rooted(&mut caller)?),
                None => None,
              };
              cap.lock().unwrap().pending_resumes.push((resume_owned, ctx_owned));
              Ok(())
            }).map_err(|e| e.to_string())?;
          }
          "host_mono_ns" => {
            let base = std::time::Instant::now();
            linker.func_new("env", &name, ft, move |_caller, _params, results| {
              results[0] = Val::I64(base.elapsed().as_nanos() as i64);
              Ok(())
            }).map_err(|e| e.to_string())?;
          }
          "host_read_sync" => {
            let cap = io_capture.clone();
            linker.func_new("env", &name, ft, move |mut caller, params, results| {
              // params = [fd, size]. fd ignored for tests (only stdin).
              let size = match params[1].unwrap_anyref() {
                Some(a) => {
                  if let Ok(Some(i)) = a.as_i31(&caller) {
                    i.get_i32() as usize
                  } else if let Ok(Some(s)) = a.as_struct(&caller) {
                    match s.field(&mut caller, 0) {
                      Ok(Val::I64(v)) => v as usize,
                      _ => return Err(Error::msg("host_read_sync: size struct field0 unreadable")),
                    }
                  } else {
                    return Err(Error::msg("host_read_sync: size not i31 or numeric struct"));
                  }
                }
                None => return Err(Error::msg("host_read_sync: null size")),
              };
              let bytes: Vec<u8> = cap.lock().unwrap().read_stdin(size).to_vec();
              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = bytes.iter().map(|&b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
                .map_err(|e| Error::msg(format!("host_read_sync byte array: {e}")))?;
              results[0] = Val::AnyRef(Some(array.to_anyref()));
              Ok(())
            }).map_err(|e| e.to_string())?;
          }
          "host_write" => {
            let cap = io_capture.clone();
            linker.func_new("env", &name, ft, move |mut caller, params, _results| {
              // params = [fd, bytes]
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
                    return Err(Error::msg("host_write: fd neither i31 nor numeric struct"));
                  }
                }
                None => return Err(Error::msg("host_write: null fd")),
              };
              let bytes_any = params[1].unwrap_anyref();
              if let Some(r) = bytes_any
                && let Some(arr) = r.as_array(&caller).ok().flatten()
              {
                let len = arr.len(&caller).unwrap_or(0);
                let mut buf = Vec::with_capacity(len as usize);
                for i in 0..len {
                  if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                    buf.push(b as u8);
                  }
                }
                cap.lock().unwrap().append(fd, &buf);
              }
              Ok(())
            }).map_err(|e| e.to_string())?;
          }
          "host_tokenize" => {
            linker.func_new("env", &name, ft, move |mut caller, params, results| {
              // params = [src_bytes]. Read the ByteArray, run the lexer,
              // return the rendered token dump as a ByteArray.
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

              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
                .map_err(|e| Error::msg(format!("host_tokenize byte array: {e}")))?;
              results[0] = Val::AnyRef(Some(array.to_anyref()));
              Ok(())
            }).map_err(|e| e.to_string())?;
          }
          "host_ast" => {
            linker.func_new("env", &name, ft, move |mut caller, params, results| {
              // params = [src_bytes]. Parse + render the AST dump (or a
              // caret diagnostic on parse error).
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

              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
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

              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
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

              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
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

              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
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

              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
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

              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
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

              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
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

              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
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

              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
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

              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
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

              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
                .map_err(|e| Error::msg(format!("host_marks byte array: {e}")))?;
              results[0] = Val::AnyRef(Some(array.to_anyref()));
              Ok(())
            }).map_err(|e| e.to_string())?;
          }
          #[cfg(feature = "compile")]
          "host_wat_pkg" => {
            linker.func_new("env", &name, ft, move |mut caller, params, results| {
              // params = [base_bytes, src_bytes]. Multi-module WAT rooted at base.
              let mut base = Vec::new();
              if let Some(r) = params[0].unwrap_anyref()
                && let Some(arr) = r.as_array(&caller).ok().flatten()
              {
                let len = arr.len(&caller).unwrap_or(0);
                base.reserve(len as usize);
                for i in 0..len {
                  if let Ok(Val::I32(b)) = arr.get(&mut caller, i) {
                    base.push(b as u8);
                  }
                }
              }
              let mut src = Vec::new();
              if let Some(r) = params[1].unwrap_anyref()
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
              let base_str = String::from_utf8(base)
                .map_err(|e| Error::msg(format!("host_wat_pkg: base not UTF-8: {e}")))?;
              let src_str = String::from_utf8(src)
                .map_err(|e| Error::msg(format!("host_wat_pkg: source not UTF-8: {e}")))?;
              let out = crate::passes::wasm::wat_pkg_debug(&base_str, &src_str);

              let array_ty = ArrayType::new(
                caller.engine(),
                FieldType::new(Mutability::Var, StorageType::I8),
              );
              let alloc = ArrayRefPre::new(&mut caller, array_ty);
              let elems: Vec<Val> = out.bytes().map(|b| Val::I32(b as i32)).collect();
              let array = ArrayRef::new_fixed(&mut caller, &alloc, &elems)
                .map_err(|e| Error::msg(format!("host_wat_pkg byte array: {e}")))?;
              results[0] = Val::AnyRef(Some(array.to_anyref()));
              Ok(())
            }).map_err(|e| e.to_string())?;
          }
          "host_panic" => {
            linker.func_new("env", &name, ft, move |_c, params, _r| {
              let reason_code = params[0].unwrap_i32();
              let msg = crate::passes::cps::ir::PanicReason::from_wire(reason_code)
                .map(|r| r.message())
                .unwrap_or("unknown panic reason");
              Err(Error::msg(format!("fink panic: {msg}")))
            }).map_err(|e| e.to_string())?;
          }
          _ => {
            let name_for_msg = name.clone();
            linker.func_new("env", &name, ft, move |_c, _p, _r| {
              Err(Error::msg(format!("host stub `{name_for_msg}` fired unexpectedly")))
            }).map_err(|e| e.to_string())?;
          }
        }
      }
    }

    let instance = linker.instantiate(&mut store, &module)
      .map_err(|e| e.to_string())?;

    // Call the entry's host wrapper with key=b"main" + cont id 1.
    // The wrapper drives `init_module`, which runs the module body
    // and tail-applies cont id 1 with `(last_expr, main_clo)`.
    //
    // The host_invoke_cont callback for cont id 1 captures last_expr
    // as a TestResult, then — if main_clo is a usable closure —
    // immediately applies main with cli args and cont id 2 from
    // inside the same callback (avoiding cross-call rooting of
    // the captured anyref).
    //
    // Entry compiles under `./test.fnk:`, so the wrapper is exported
    // as `"./test.fnk"`.
    let entry_wrapper  = get_func(&instance, &mut store, "./test.fnk")?;
    // Fn3 / ctx-aware lowering: the entry cont is invoked via apply_3,
    // which casts the closure's func to $Fn3. Use wrap_host_cont_3 so
    // the host adapter funcref is Fn3-typed and the cast succeeds.
    let wrap_host_cont = get_func(&instance, &mut store, "wrap_host_cont_3")?;

    // Host-side: turn cont id 1 into a fink anyref before invoking
    // the wrapper. Host-bridge mechanics (i32 -> anyref via
    // `wrap_host_cont_3`) live on the host side of the boundary.
    let mut entry_cont_out = [Val::AnyRef(None)];
    wrap_host_cont.call(&mut store, &[Val::I32(1)], &mut entry_cont_out)
      .map_err(|e| e.to_string())?;
    let entry_cont = entry_cont_out[0];

    if let Err(e) = entry_wrapper.call(&mut store, &[entry_cont], &mut []) {
      let entry_url = pkg.entry_canonical_url.clone();
      let diag = super::trap::diagnose(&e, &wasm_bundle, &entry_url);
      let provider = super::trap::PackageSourceProvider::new(&wasm_bundle)
        .with_entry(entry_url, src.to_string());
      return Err(crate::errors::format_diagnostic(
        &provider, &diag, &crate::errors::FormatOptions::default(),
      ));
    }

    // Drive resumes the wasm scheduler handed off via host_yield.
    if let Some(invoke) = instance.get_func(&mut store, "invoke_resume") {
      loop {
        let pending = std::mem::take(&mut io_capture.lock().unwrap().pending_resumes);
        if pending.is_empty() {
          break;
        }
        for (resume_owned, ctx_owned) in pending {
          let resume_rooted = resume_owned.to_rooted(&mut store);
          let ctx_val = match ctx_owned {
            Some(c) => Val::AnyRef(Some(c.to_rooted(&mut store))),
            None => Val::AnyRef(None),
          };
          let unit_val = Val::AnyRef(Some(AnyRef::from_i31(&mut store, I31::wrapping_i32(0))));
          invoke
            .call(&mut store, &[Val::AnyRef(Some(resume_rooted)), unit_val, ctx_val], &mut [])
            .map_err(|e| crate::passes::wasm::annotate_func_indices(
              &format!("invoke_resume: {e:#}"), &bytes))?;
        }
      }
    }

    Ok(captured.lock().unwrap().take().unwrap_or(TestResult::None))
  }

  fn get_func(
    instance: &wasmtime::Instance, store: &mut Store<()>, name: &str,
  ) -> Result<wasmtime::Func, String> {
    instance.get_func(store, name).ok_or_else(|| format!("no '{name}' export"))
  }

  /// Look up `key` in `rec` by raw bytes. Calls the interop helper
  /// `rec_get_by_bytes` on the running instance — host wraps key bytes
  /// into a `$ByteArray`, hands to the helper, gets a fink anyref back
  /// (or null if the key is absent / the result is itself null).
  /// Used to extract named exports (e.g. `main`) from the exports rec
  /// returned by the per-module wrapper.
  fn lookup_export_by_bytes(
    caller: &mut wasmtime::Caller<'_, ()>,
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

  /// Call the runtime `type_of` export against `val` to discriminate
  /// numeric subtypes the host can't tell apart from wasmtime's `Val`
  /// alone (e.g. `$I64` vs `$U64`, both reported as `Val::I64`). Tag
  /// values mirror `runtime/interop/rust/interop.wat::type_of`.
  fn type_of_anyref(
    caller: &mut wasmtime::Caller<'_, ()>,
    val: &Rooted<AnyRef>,
  ) -> Option<i32> {
    let func = caller.get_export("type_of")?.into_func()?;
    let mut out = [Val::I32(0)];
    func.call(&mut *caller, &[Val::AnyRef(Some(*val))], &mut out).ok()?;
    match out[0] {
      Val::I32(t) => Some(t),
      _ => None,
    }
  }

  /// Inspect a fink anyref and capture it as a `TestResult`. Used from
  /// inside the `host_invoke_cont` callback. The TestResult variants
  /// mirror the value types our wasm tests can produce: i31 booleans,
  /// `$Num` (struct of f64), `$StrDataImpl` (offset+length into linear
  /// memory), or `$StrBytesImpl` (a `$ByteArray`).
  fn capture_test_result(
    caller: &mut wasmtime::Caller<'_, ()>,
    val: &Val,
    captured: &Arc<Mutex<Option<TestResult>>>,
  ) -> Result<(), Error> {
    let head_any = match val {
      Val::AnyRef(Some(r)) => *r,
      _ => return Ok(()),
    };
    if let Ok(Some(i31)) = head_any.as_i31(&*caller) {
      *captured.lock().unwrap() =
        Some(TestResult::Bool(i31.get_i32() != 0));
      return Ok(());
    }
    if let Ok(Some(st)) = head_any.as_struct(&*caller) {
      let field0 = st.field(&mut *caller, 0);
      match field0 {
        Ok(Val::F64(bits)) => {
          *captured.lock().unwrap() =
            Some(TestResult::Num(f64::from_bits(bits)));
          return Ok(());
        }
        Ok(Val::I64(v)) => {
          // $Int subtype: field 0 is `$ival i64`. Storage is identical
          // for $I64 and $U64 — call the runtime's `type_of` to
          // discriminate so the host can format faithfully.
          let tag = type_of_anyref(caller, &head_any).unwrap_or(0);
          let result = match tag {
            3 => TestResult::U64(v as u64),  // $U64
            2 => TestResult::I64(v),          // $I64
            _ => TestResult::I64(v),          // unknown $Int variant — treat as signed
          };
          *captured.lock().unwrap() = Some(result);
          return Ok(());
        }
        Ok(Val::I32(offset)) => {
          if let Ok(Val::I32(length)) = st.field(&mut *caller, 1) {
            let mem = caller.get_export("memory")
              .and_then(|e| e.into_memory());
            if let Some(mem) = mem {
              let data = mem.data(&*caller);
              let off = offset as usize;
              let len = length as usize;
              if off + len <= data.len() {
                let bytes = data[off..off + len].to_vec();
                *captured.lock().unwrap() =
                  Some(TestResult::Str(bytes));
                return Ok(());
              }
            }
          }
        }
        Ok(Val::AnyRef(Some(_))) => {
          if let Ok(Val::AnyRef(Some(ar))) = st.field(&mut *caller, 0)
            && let Ok(Some(arr)) = ar.as_array(&*caller)
          {
            let len = arr.len(&*caller).unwrap_or(0);
            let mut bytes = Vec::with_capacity(len as usize);
            for i in 0..len {
              if let Ok(Val::I32(b)) = arr.get(&mut *caller, i) {
                bytes.push(b as u8);
              }
            }
            *captured.lock().unwrap() =
              Some(TestResult::Str(bytes));
            return Ok(());
          }
        }
        Err(_) => {
          *captured.lock().unwrap() =
            Some(TestResult::Str(Vec::new()));
          return Ok(());
        }
        _ => {}
      }
    }
    Ok(())
  }

  /// Apply `main_clo` with the test cli args + a fresh done cont
  /// (cont id 2). Called from inside `host_invoke_cont` so the
  /// `main_clo` anyref stays rooted on the wasm stack — no
  /// cross-call rooting needed.
  fn run_main_in_callback(
    caller: &mut wasmtime::Caller<'_, ()>,
    main_clo: Rooted<AnyRef>,
    ctx: Option<Rooted<AnyRef>>,
  ) -> Result<(), Error> {
    // Fn3 / ctx-aware pipeline: use wrap_host_cont_3 so done_cont's
    // adapter funcref is Fn3-typed; apply via apply_3 so the callee's
    // Fn3 funcref cast succeeds.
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
      .ok_or_else(|| Error::msg("no _str_wrap_bytes export"))?;
    let apply_fn = caller.get_export("apply_3")
      .and_then(|e| e.into_func())
      .ok_or_else(|| Error::msg("no apply_3 export"))?;

    // done_cont = wrap_host_cont_3(2) — id 2 routes back here for main's result.
    let mut done_out = [Val::AnyRef(None)];
    wrap_host_cont.call(&mut *caller, &[Val::I32(2)], &mut done_out)?;
    let done_cont = done_out[0];

    // Build cli arg strings.
    let mut main_args_vals: Vec<Val> = vec![done_cont];
    let array_ty = ArrayType::new(
      caller.engine(),
      FieldType::new(Mutability::Var, StorageType::I8),
    );
    let alloc = ArrayRefPre::new(&mut *caller, array_ty);
    for bytes in TEST_CLI_ARGS {
      let elems: Vec<Val> = bytes.iter().map(|&b| Val::I32(b as i32)).collect();
      let array = ArrayRef::new_fixed(&mut *caller, &alloc, &elems)
        .map_err(|e| Error::msg(format!("byte array alloc: {e}")))?;
      let mut wrapped = [Val::AnyRef(None)];
      str_wrap.call(&mut *caller, &[Val::AnyRef(Some(array.to_anyref()))], &mut wrapped)?;
      main_args_vals.push(wrapped[0]);
    }

    // Build the args list (Cons-chain).
    let mut acc_out = [Val::AnyRef(None)];
    args_empty.call(&mut *caller, &[], &mut acc_out)?;
    let mut acc = acc_out[0];
    for v in main_args_vals.iter().rev() {
      let mut next = [Val::AnyRef(None)];
      args_prepend.call(&mut *caller, &[*v, acc], &mut next)?;
      acc = next[0];
    }
    let main_args = acc;

    // apply_3(main_args, ctx, main_clo). Use the module body's post-init
    // ctx (seeded effect slots) so effectful mains see the live
    // universe; fall back to a placeholder i31 only if absent.
    let ctx_arg = match ctx {
      Some(c) => Val::AnyRef(Some(c)),
      None => Val::AnyRef(Some(AnyRef::from_i31(&mut *caller, I31::wrapping_i32(42)))),
    };
    apply_fn.call(&mut *caller,
      &[main_args, ctx_arg, Val::AnyRef(Some(main_clo))],
      &mut [])?;
    Ok(())
  }

  // Runtime/compile error format tests. These execute the snippet and
  // assert on the captured user-facing error string (source line + caret
  // + plain-language description + url:line:col). They run the program,
  // so they live here as plain Rust tests next to the `run` executor
  // rather than as fink snapshot tests -- there is no fink-runs-fink host
  // service yet.
  fn assert_error(src: &str, expected: &str) {
    assert_eq!(run(src), expected);
  }

  #[test]
  fn error_irrefutable_match_no_arm() {
    assert_error(
      "match 'foo':\n  'bar': 1",
      "match 'foo':\n^^^^^^^^^^^^\nmatch exhausted: no arm matched\n./test.fnk:1:1",
    );
  }

  // Deeper inside the program -- the line points at the match, not the
  // module wrapper.
  #[test]
  fn error_irrefutable_match_in_nested_fn() {
    assert_error(
      "f = fn x:\n  match x:\n    'bar': 1\nf 'foo'",
      "f = fn x:\n  match x:\n  ^^^^^^^^\nmatch exhausted: no arm matched\n./test.fnk:2:3",
    );
  }

  #[test]
  fn error_rec_destructure_missing_field() {
    assert_error(
      "{a, b} = {x: 1}\na + 1",
      "{a, b} = {x: 1}\n^^^^^^^^^^^^^^^\nirrefutable pattern failed\n./test.fnk:1:1",
    );
  }

  #[test]
  fn error_type_mismatch_on_plus() {
    assert_error(
      "1 + 'foo'",
      "1 + 'foo'\n^\ntype mismatch\n./test.fnk:1:1",
    );
  }

  #[test]
  fn error_integer_divide_by_zero() {
    assert_error(
      "1 // 0",
      "1 // 0\n^\ninteger divide by zero\n./test.fnk:1:1",
    );
  }

  #[test]
  fn error_unbound_name() {
    assert_error(
      "foo bar",
      "foo bar\n^^^\nunbound name 'foo'\n./test.fnk:1:1",
    );
  }

  // A trap inside a dependency module resolves to that module's source
  // line, not the entry module's line 1.
  #[test]
  fn error_trap_inside_imported_module() {
    assert_error(
      "{boom} = import './test_modules/bad_destructure.fnk'\nboom {x: 1}",
      "boom = fn rec:\n  {missing} = rec\n  ^^^^^^^^^^^^^^^\nirrefutable pattern failed\n./test_modules/bad_destructure.fnk:8:3",
    );
  }

  // ---- tagged vs spaced construction: form must match the type's flavour ----
  //
  // `T{..}`/`T[..]` (tagged, adjacent) construct by fields/positionals and
  // demand a matching-flavour type. `T ..` (spaced) is positional application.
  // These are runtime traps -- fink userland cannot catch them -- so they are
  // Rust runner tests, not native `.fnk` tests.
  //
  // CARET: the flavour panic fires inside a runtime WAT function (apply_tagged_*
  // / type_apply) reached by a tail-call, which discards the caller frame -- so
  // the trap resolves to the module entry (line 1, col 1), not the construction
  // site. Same limitation as other WAT-internal traps. The MESSAGE is exact;
  // precise carets would need the WAT to maintain a trace frame across the tail
  // call (deferred).

  // A rec type constructs only tagged (`Foo{..}`); spaced `Foo {..}` applies it
  // positionally, which a rec type has no form for -> error.
  #[test]
  fn error_rec_type_constructed_positionally() {
    assert_error(
      "Foo = type:\n  spam: _\nFoo {spam: 123}",
      "Foo = type:\n^\nrecord type cannot be constructed positionally\n./test.fnk:1:1",
    );
  }

  // Tagged-rec (`Bar{..}`) on a non-rec type -> error.
  #[test]
  fn error_tagged_rec_on_non_rec_type() {
    assert_error(
      "Bar = type:\n  _\nBar{spam: 123}",
      "Bar = type:\n^\nnot a record type\n./test.fnk:1:1",
    );
  }

  // Tagged-tuple (`Foo[..]`) on a non-tuple (rec) type -> error.
  #[test]
  fn error_tagged_tuple_on_non_tuple_type() {
    assert_error(
      "Foo = type:\n  spam: _\nFoo[1, 2]",
      "Foo = type:\n^\nnot a tuple type\n./test.fnk:1:1",
    );
  }

  // Tagged form on a non-type head -> error (tagged is construction-only).
  #[test]
  fn error_tagged_on_non_type() {
    assert_error(
      "foo = fn r: r\nfoo{spam: 1}",
      "foo = fn r: r\n^\ntagged construction requires a type\n./test.fnk:1:1",
    );
  }

  // Fine: tagged-rec on a rec type constructs; the instance projects.
  #[test]
  fn tagged_rec_constructs_on_rec_type() {
    assert_eq!(
      run("Foo = type:\n  spam: _\nfoo = Foo{spam: 123}\nfoo.spam"),
      "123",
    );
  }

  // Fine: spaced positional on a unit type wraps the single arg (tuple-style).
  // Project through the wrapped positional to a scalar so the headline renders.
  #[test]
  fn spaced_positional_wraps_on_unit_type() {
    assert_eq!(
      run("Bar = type:\n  _\nbar = Bar {spam: 123}\nbar.(0).spam"),
      "123",
    );
  }

  // ---- tagged vs spaced DESTRUCTURE: same form/flavour rule as construction ----
  //
  //   Foo _      guard-only     -- any flavour
  //   Foo{bar}   rec destructure -- rec type only
  //   Foo[bar]   tuple destr.    -- tuple type only
  //   Foo bar    positional      -- tuple/generic (a rec type errors)
  //   Foo {bar}  positional, elem 0 = untyped rec sub-pattern -- tuple/generic

  // Fine: tagged-rec destructure on a rec type binds the field.
  #[test]
  fn tagged_rec_destructures_rec_type() {
    assert_eq!(
      run("Foo = type:\n  bar: _\nFoo{bar} = Foo{bar: 7}\nbar"),
      "7",
    );
  }

  // Fine: tagged-tuple destructure on a tuple type binds the positional.
  #[test]
  fn tagged_tuple_destructures_tuple_type() {
    assert_eq!(
      run("Foo = type: _, _\nFoo[a, b] = Foo 1, 2\na"),
      "1",
    );
  }

  // Fine: `Foo _` guards without projecting -- works on any flavour (here a rec).
  #[test]
  fn guard_only_pattern_any_flavour() {
    assert_eq!(
      run("Foo = type:\n  bar: _\nr = match Foo{bar: 5}:\n  Foo _: 'yes'\n  _: 'no'\nr"),
      "yes",
    );
  }

  // Error: tagged-rec destructure on a non-rec (unit) type.
  #[test]
  fn error_tagged_rec_destructure_on_non_rec_type() {
    assert_error(
      "Bar = type:\n  _\nBar{bar} = Bar 1",
      "Bar = type:\n^\nnot a record type\n./test.fnk:1:1",
    );
  }

  // Error: spaced positional destructure on a concrete rec type.
  #[test]
  fn error_rec_type_destructured_positionally() {
    assert_error(
      "Foo = type:\n  bar: _\n(Foo x) = Foo{bar: 1}",
      "Foo = type:\n^\nrecord type cannot be constructed positionally\n./test.fnk:1:1",
    );
  }

}

/// End-to-end tests for `run_source` — exercise `wasmtime_runner::run`
/// through the public CLI entry point. The internal `tests` module
/// above bypasses `wasmtime_runner::run` (it has its own custom flow),
/// so these tests are the only thing keeping the CLI runner from
/// rotting silently.
#[cfg(all(test, feature = "compile"))]
mod cli_runner_tests {
  use std::sync::{Arc, Mutex};

  use super::{IoReadStream, IoStream, RunOptions, run_source};

  /// Set up empty stdin and capture stdout/stderr into byte buffers.
  /// Returns the exit code plus the captured streams as UTF-8 strings.
  fn run(src: &str, args: &[&str]) -> Result<(i64, String, String), String> {
    let stdin: IoReadStream = Arc::new(Mutex::new(std::io::empty()));
    let stdout_buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let stderr_buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let stdout: IoStream = stdout_buf.clone();
    let stderr: IoStream = stderr_buf.clone();

    let argv: Vec<Vec<u8>> = args.iter().map(|a| a.as_bytes().to_vec()).collect();
    let exit = run_source(
      RunOptions::default(), src, "test.fnk", argv, stdin, stdout, stderr,
    )?;

    let out = String::from_utf8(stdout_buf.lock().unwrap().clone()).unwrap();
    let err = String::from_utf8(stderr_buf.lock().unwrap().clone()).unwrap();
    Ok((exit, out, err))
  }

  #[test]
  fn main_returns_zero() {
    let src = "main = fn ..args: 0\n";
    let (exit, out, err) = run(src, &["test"]).expect("run_source");
    assert_eq!(exit, 0);
    assert_eq!(out, "");
    assert_eq!(err, "");
  }

  #[test]
  fn main_returns_nonzero_exit_code() {
    let src = "main = fn ..args: 42\n";
    let (exit, out, err) = run(src, &["test"]).expect("run_source");
    assert_eq!(exit, 42);
    assert_eq!(out, "");
    assert_eq!(err, "");
  }

  // The native ƒink test suite (every `*.test.fnk`) runs via `make test-native`
  // (`fink test`), not through a cargo test wrapper -- so its per-test output is
  // visible in CI logs. `make test-full` runs both.

}
