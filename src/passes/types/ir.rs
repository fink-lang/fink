//! Capture IR — the flow graph's node/edge vocabulary.
//!
//! This is the physical encoding of the capture model. The governing rule:
//!
//!   **Capture never joins. Resolve joins. Anything capture joins is
//!   unrecoverable.**
//!
//! Capture is TOTAL (never fails, records only) and runs ONCE over the
//! post-desugar AST. Every downstream consumer — the type lattice, the
//! AbstractValue lattice, interface emission, fact-driven lowering — reads
//! only what capture wrote. A fact capture does not record here cannot be
//! recovered later without redesigning this pass, so the vocabulary must be
//! able to express structure that resolve will interpret, never resolve's
//! conclusions.
//!
//! Two consequences visible throughout this file:
//!
//! - Sizes and key-sets are SYMBOLIC EXPRESSIONS over source nodes, not
//!   numbers. `[1, 2, ..xs]` captures as `2 + size(xs)`, never as a count.
//!   Whether it is a tuple or a list is resolve's answer, read off whether
//!   the expression ever pins.
//! - Where several sources reach one node (match arms, multiple call sites),
//!   capture records every alternative with its origin. It does not meet them.

use crate::ast::AstId;
use crate::passes::scopes::{BindId, Visibility};

// ---------------------------------------------------------------------------
// Node space
// ---------------------------------------------------------------------------

/// A node in the flow graph.
///
/// The space is heterogeneous by design: value-producing expressions are keyed
/// by `AstId`, while names are keyed by `BindId` and act as fan-in/fan-out
/// hubs. The hub distinction is what makes meet-over-callers expressible (a
/// param is one node every call site flows into); collapsing names into their
/// defining expression would lose it.
///
/// `Anon` covers intermediate values that correspond to no source name — the
/// interior of a nested destructure (`{a: {b}}` slices twice, and the
/// in-between value is not written anywhere). Capture cannot mint fresh
/// `AstId`s (the arena is owned by the parser/desugar), so anon nodes get
/// their own dense counter.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeRef {
  /// A value-producing expression.
  Expr(AstId),
  /// A name — the fan-in/fan-out hub.
  Bind(BindId),
  /// An unnamed intermediate (nested-destructure interior).
  Anon(u32),
}

impl std::fmt::Debug for NodeRef {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      NodeRef::Expr(id) => write!(f, "E{}", id.0),
      NodeRef::Bind(id) => write!(f, "{:?}", id),
      NodeRef::Anon(n) => write!(f, "A{n}"),
    }
  }
}

// ---------------------------------------------------------------------------
// Slice algebra — how a destructure target relates to its source
// ---------------------------------------------------------------------------

/// The key domain of a slice. The two domains are DISJOINT: records are
/// keyed by name only and are never positionally destructurable; tuples and
/// lists are positional only. This is why size (integer arithmetic) and
/// key-sets (name-set algebra) are two algebras sharing a shape, rather than
/// one algebra with two key domains.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Keys {
  /// Record field names.
  Names(Vec<String>),
  /// Positional indices. SIGNED: a negative index counts from the end, which
  /// is what makes a back-anchored destructure (`[a, b, .., c, d]` → c=-2,
  /// d=-1) specifiable while the middle length is still unknown.
  Indices(Vec<i32>),
}

/// How a target is carved out of its source.
///
/// `Minus` is the interesting one: its result is a FUNCTION of the source
/// (source with these keys removed), so it stays symbolic until the source's
/// exact set is known. That deferral is the point — it is the same shape as a
/// spread's size expression.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Slice {
  Select(Keys),
  Minus(Keys),
  /// A contiguous RUN of positions, written `t.(a..b)`. Unlike `Select`, which
  /// names the positions it takes, a span states its bounds and leaves which
  /// positions those are to be worked out -- because an open-ended range
  /// (`t.(1..)`) runs to an end the source alone knows. Capture records the
  /// bounds as written and declines to expand them, as ever.
  Span(Span),
}

/// The bounds of a range slice, as the source wrote them.
///
/// `end` is `None` for an open-ended range: it runs to the end of whatever it
/// is applied to, which is a fact about the SOURCE and so cannot be resolved
/// here. Both bounds are signed for the same reason a positional index is --
/// a negative counts from the end.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Span {
  pub start: i32,
  /// The last position taken. `None` runs to the end of the source.
  pub end: Option<i32>,
  /// Whether `end` is itself taken: `a...b` includes it, `a..b` stops short.
  pub inclusive: bool,
}

// ---------------------------------------------------------------------------
// Symbolic size (positional algebra)
// ---------------------------------------------------------------------------

/// A term in a size expression.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SizeTerm {
  /// A literal count of directly-written elements.
  Known(u32),
  /// The size of another node — contributed by a spread (`..xs`). Symbolic:
  /// resolve substitutes it once that node's size pins, and it may never pin.
  SizeOf(NodeRef),
  /// An unbounded remainder — contributed by a `..` in a PATTERN.
  ///
  /// This is what stops a demand from reading as a supply. `[a, b, .., c, d]`
  /// touches four positions but says nothing about the total: the middle may
  /// be any length. Without this term the size would be `4`, identical to what
  /// the literal `[1,2,3,4]` records — so a pattern that means "at least 4"
  /// would pin its source to exactly 4.
  Open,
}

/// A size as capture records it: a sum of terms.
///
/// `[1, 2, ..xs]` → `[Known(2), SizeOf(xs)]`.
/// `[1, 2]`       → `[Known(2)]`.
///
/// Note what is NOT here: no min, no max, no tuple/list flag. Tuple-vs-list is
/// the OUTPUT of whether this expression pins, and asking it at capture time
/// is the phase error the old syntactic rule ("spread present → list") made.
/// `[1,2]` pins trivially because its only term is `Known`; `[1,2,..xs]` pins
/// iff `xs` does, and `xs` may itself be a spread — so it chains.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SizeExpr {
  pub terms: Vec<SizeTerm>,
}

impl SizeExpr {
  pub fn known(n: u32) -> Self {
    SizeExpr { terms: vec![SizeTerm::Known(n)] }
  }
}

// ---------------------------------------------------------------------------
// Symbolic key set (keyed algebra)
// ---------------------------------------------------------------------------

/// A term in a key-set expression.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum KeyTerm {
  /// Field names written directly at this literal.
  Known(Vec<String>),
  /// The key set of another node — contributed by a spread (`..r`).
  KeysOf(NodeRef),
  /// Further names, statically unknown. Contributed by a `..` in a PATTERN
  /// (`{a, ..rest}` demands `a` and allows anything else) or by a computed key
  /// (`{(k): v}` supplies a name nobody can read here).
  ///
  /// Like `SizeTerm::Open`, this keeps a demand from reading as an exact set:
  /// `{a, ..rest}` recording a bare `{a}` would be indistinguishable from the
  /// literal `{a: 1}`, and resolve would pin the source to exactly one field.
  Open,
}

/// A key set as capture records it: a union of terms, IN SOURCE ORDER.
///
/// Order is retained NOT because it is layout — layout is a property of the
/// resolved key set, decided by resolve — but because order is UPDATE
/// PRECEDENCE, and precedence is diagnosable:
///
///   `{a: 1, b: 2}`        → [Known[a, b]]
///   `{..r, c: 3}`         → [KeysOf(r), Known[c]]     — c added, or c updated
///   `{c: 3, ..r}`         → [Known[c], KeysOf(r)]     — c dead if r has c
///   `{..r, ..s}`          → [KeysOf(r), KeysOf(s)]    — s's values win
///
/// Spread-with-field is the UPDATE form: `{..r, c: 3}` where r already has c
/// is not a collision and not a merge — the key set is unchanged and only a
/// VALUE moves, which makes it invisible to the type graph entirely. So union
/// only ever grows the set with genuinely-new names, and there is no collision
/// rule. What order buys us is spotting the dead write in `{c: 3, ..r}`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct KeyExpr {
  pub terms: Vec<KeyTerm>,
}

// ---------------------------------------------------------------------------
// Shape — what a node structurally IS, where capture can see it
// ---------------------------------------------------------------------------

/// A structural fact about a node, recorded where the source states it.
///
/// This is deliberately thin: capture records that a node is a record with
/// this key expression, or a positional thing with this size expression. What
/// that MEANS (tuple? list? flat? HAMT?) is resolve's.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Shape {
  /// A record literal or record-shaped value.
  Rec(KeyExpr),
  /// A positional literal (tuple/list — undecided by construction).
  Seq(SizeExpr),
  /// A scalar literal. The VALUE is not here: value facts live in the
  /// AbstractValue graph over these same nodes, never in the type graph.
  /// Literal/singleton types are explicitly not modelled.
  Scalar(ScalarKind),
  /// A function: the node of its single positional argument (`args`, which the
  /// param list destructures) and the node of its result (the body's value).
  /// A fn is arity-1 over `args`; the surface param list is that positional's
  /// destructuring pattern, so arity is not a special case -- it is the size of
  /// `args`, read like any other positional.
  Fn { args: NodeRef, result: NodeRef },
  /// A generic PARAMETER of a type declaration: a name bound in the
  /// declaration's own scope, standing for a type supplied when the
  /// declaration is applied.
  ///
  /// The name is the whole of it. A param is scoped to the block that binds it
  /// -- exactly like a fn's param -- so it cannot collide with anything and
  /// needs no minted identity: it travels as written and renders as written.
  Param(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ScalarKind {
  Int,
  Float,
  Decimal,
  Str,
  Bool,
}

// ---------------------------------------------------------------------------
// Edges
// ---------------------------------------------------------------------------

/// What an edge asserts about how a value moves.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum EdgeKind {
  /// Plain value flow: source's value reaches target unchanged.
  /// (RHS → bind, arg → param, result → callsite, arm → match-result.)
  Flow,
  /// Target is a slice of source, per this spec. The label is load-bearing:
  /// a bare arrow cannot express a destructure, which is why the graph is
  /// labeled at all.
  Slice(Slice),
  /// Source contributes its elements to target via a spread (`..x`).
  /// The size/key consequence is already recorded in target's `Shape`; this
  /// edge is what lets resolve find the source to substitute.
  Spread,
  /// Source is a field's value within target record. Carries the name because
  /// records are keyed, never positional.
  Field(String),
  /// Source is the element at this position within target seq.
  Elem(u32),
  /// Source is argument `i` of the call at target.
  ///
  /// A call constructs an arg-tuple and a param list destructures it, so this
  /// is the supply side of the same slice algebra the params select from. The
  /// target is the CALL SITE, never the callee's hub: each site is its own
  /// alternative, and args that piled onto the callee would lose both their
  /// position and which call they came from.
  Arg(u32),
  /// Source is the function being called at target (the call site).
  Callee,
  /// Source is the PAYLOAD of the named case of the enum at target.
  ///
  /// An `enum:` mints a nominal type per case, so a case is a name plus the
  /// structure its payload carries -- nullary (a singleton, no payload node),
  /// positional (`Some int`), or keyed (`Bar {a: int}`). Membership is
  /// subtyping (`Some <: Option`), which is why the enum resolves as the
  /// union of its cases; the label is what keeps each case's identity, since
  /// two enums may each mint a `Some`.
  Case(String),
  /// Target was tested by the guard whose head is `source` (`int i`, `Foo f`).
  ///
  /// Every guard is a call and every operator is a protocol, so a guard
  /// contributes a protocol constraint to the type graph unconditionally. The
  /// head is a source fact and this is the last phase that sees it plainly, so
  /// it is recorded even though nothing reads it yet: a TYPE guard narrows the
  /// subject's type in-branch, while a VALUE guard (`y > 2` = `op_gt y, 2`)
  /// only constrains the type to SUPPORT the op — its truth narrows the value,
  /// not the type, absent refinement types. Which of the two this is depends on
  /// the head, which is exactly why the head must survive.
  Guard,
}

/// One directed edge, with the provenance that makes errors two-ended.
///
/// `origin` is mandatory and is not decoration: "r must have field a" is a
/// useless diagnostic; "r must have a, demanded by the `{a}` pattern at
/// <origin>, but r was built at <source> without one" is the message we want.
/// Provenance on EVERY edge, not just constraint edges.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Edge {
  pub from: NodeRef,
  pub to: NodeRef,
  pub kind: EdgeKind,
  /// The AstId of the expression that imposed this edge.
  pub origin: AstId,
}

// ---------------------------------------------------------------------------
// Alternatives
// ---------------------------------------------------------------------------

/// One possible shape for a node, tagged with where it came from.
///
/// Where several sources reach one node — match arms, several call sites —
/// capture records EVERY alternative and never meets them:
///
///   x = match p:
///     true: [1, 2]
///     false: [1, 2, 3]
///
/// gives size(x) = { 2 from arm-true, 3 from arm-false }. Not an interval
/// [2,3] — an interval has already thrown away which arm gave which, and the
/// blame sites with it. Resolve reads this set: all-agree → pinned;
/// disagree → wide.
///
/// This is also what keeps path-sensitivity reachable. Attaching a condition
/// to each alternative (`2 when p`) is a later, additive change to a
/// structure that already exists — but only because capture kept the arms
/// apart. Had capture joined, that door would be shut.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Alt {
  pub shape: Shape,
  /// Which expression supplied this alternative.
  pub origin: AstId,
}

// ---------------------------------------------------------------------------
// Result
// ---------------------------------------------------------------------------

/// What capture produces. Total: no errors, no diagnostics, no decisions.
pub struct CaptureResult {
  /// Every edge, in capture order.
  pub edges: Vec<Edge>,
  /// Shape alternatives per node. Never joined — a node with two entries has
  /// two alternatives, and that IS the fact.
  pub shapes: Vec<(NodeRef, Alt)>,
  /// Nodes that are module exports, with the visibility each reaches (read
  /// from scope). Interface emission keys off these, not "all top-level
  /// names", and renders the `Public`/`Package` distinction.
  pub exports: Vec<(String, NodeRef, Visibility)>,
  /// Nodes that are a userland `type:` DECLARATION rather than an inferred
  /// value shape. A declaration is its own type: it publishes verbatim under
  /// its own name and must never be merged with a structural twin, so the
  /// interface needs to tell the two apart.
  ///
  /// Each carries the generic params it binds, in source order -- empty for a
  /// plain declaration. The params belong to the declaration rather than to
  /// the nodes they mark, because it is the DECLARATION that is generic: with
  /// params it is a type constructor, and only applying it yields a type.
  pub declared: Vec<(NodeRef, Vec<String>)>,
  /// How many anon nodes were minted.
  pub anon_count: u32,
}
