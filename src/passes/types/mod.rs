//! Type capture — the flow-graph substrate for inference.
//!
//! This module owns step 1 of the inference model: a TOTAL, single-pass walk
//! that records the directed flow graph. No types are inferred here, no lattice
//! runs, nothing is decided. Capture writes structure; resolve (a later step)
//! interprets it.
//!
//! The governing rule, from which most of the design follows:
//!
//!   **Capture never joins. Resolve joins. Anything capture joins is
//!   unrecoverable.**
//!
//! Capture runs once and downstream consumers read only what it wrote, so a
//! fact omitted here cannot be recovered without redesigning the pass. That
//! makes the interesting question not "what does inference need?" but "what is
//! legible ONLY now?" — spread structure, field order, pattern shape, and the
//! per-arm/per-call-site alternatives that any premature meet would destroy.
//!
//! See `capture-model.md` for the model and its provenance.

pub mod capture;
pub mod iface;
pub mod ir;
pub mod render;
pub mod resolve;

pub use capture::capture;
pub use ir::CaptureResult;
pub use render::render;
pub use resolve::resolve;

/// Parse, desugar, capture, and dump the flow graph as normalised fink.
/// Backs the `capture` compiler-as-host-service (`fink/compile.fnk`).
///
/// A DEBUGGING aid: the graph is an internal, and what should be observed is
/// the narrowed types resolve publishes, not this. Use it when resolve
/// misbehaves and you need to see what capture recorded.
pub fn capture_debug(src: &str) -> String {
  let ast = match crate::passes::parse(src, "test.fnk") {
    Ok(ast) => ast,
    Err(e) => return format!("PARSE ERROR: {}", e.message),
  };
  let desugared = match crate::passes::desugar(ast) {
    Ok(d) => d,
    Err(e) => return format!("DESUGAR ERROR: {}", e.message),
  };
  let result = capture(&desugared.ast, &desugared.scope);
  render(&result, &desugared.ast, &desugared.scope, src)
}

/// Parse, desugar, capture, resolve, and emit the interface (`.ifnk`).
///
/// This is the OBSERVABLE output of the type pipeline — the narrowed types a
/// consumer sees — and the surface worth testing. Backs the `types`
/// compiler-as-host-service (`fink/compile.fnk`).
pub fn types_debug(src: &str) -> String {
  let ast = match crate::passes::parse(src, "test.fnk") {
    Ok(ast) => ast,
    Err(e) => return format!("PARSE ERROR: {}", e.message),
  };
  let desugared = match crate::passes::desugar(ast) {
    Ok(d) => d,
    Err(e) => return format!("DESUGAR ERROR: {}", e.message),
  };
  let graph = capture(&desugared.ast, &desugared.scope);
  iface::emit(&resolve(&graph))
}
