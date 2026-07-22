# Capture model

The contract this pass upholds. `README.md` says what the module is; this says
what the capture phase must record and why, which is the part that is easy to
get subtly wrong.

## The rule

> **Capture never joins. Resolve joins. Anything capture joins is unrecoverable.**

Capture is total (never fails, records only) and runs once. Every downstream
consumer -- the type lattice, the value lattice, interface emission, fact-driven
lowering -- reads only what capture wrote. So the design question is not "what
does inference need?" but "what is legible ONLY now?".

Four facts are legible only at capture time, because later phases erase them:

| fact | erased by |
|---|---|
| spread structure (`[1, 2, ..xs]`) | lowering: every seq becomes a list construction |
| field order | lowering: records become HAMT inserts |
| pattern-shape negatives (`[a, b, .., c, d]`) | lowering: needs a length it does not have |
| minus key sets (`{a, ..rest}`) | lowering: `rest` becomes an ordinary value |

## Sizes and key sets are symbolic, not counted

The rule's sharpest consequence. `[1, 2, ..xs]` is captured as `2 + size(xs)` --
an expression over a source node, never a number and never a verdict.

Whether that is a tuple or a list is **resolve's** answer, read off whether the
expression pins:

- `[1, 2]` -> `2`. Pins trivially. Tuple.
- `[1, 2, ..xs]` -> `2 + size(xs)`. Pins iff `xs` does -- and `xs` may itself be
  a spread, so it chains.
- `fn xs: [1, ..xs]` -> `1 + size(param)`. Never pins. List.

An earlier model had a syntactic rule ("spread present -> list, else tuple").
That answers at capture time a question only resolve can answer, and it is wrong
whenever the spread's source is known: `ys = [0, ..xs]` with `xs = [1, 2]` is a
3-tuple, not a list. The rule survives here only as the degenerate case where the
source never pins.

There is no repr cliff between `[1,2]` and `[1,2,..xs]`: they are the same
construct, one of which has a source that pins trivially. Identical syntax
behaves identically; only knowledge differs.

## Demand is a floor, supply is a ceiling

A pattern and a literal both talk about size, but they say different things, and
the encoding must keep them apart:

```
[1, 2, 3, 4]           supply -> `4`         exact. pins.
[a, b, .., c, d] = xs  demand -> `4 + ..`    at least 4. says nothing about the total.
{a: 1}                 supply -> `{a}`       exact.
{a, ..rest} = r        demand -> `{a} + ..`  at least a. keyed patterns match partially.
```

Without the open term a spread pattern would record a bare `4`, identical to
what the literal `[1,2,3,4]` records -- so a pattern meaning "at least 4" would
pin its source to a 4-tuple. Patterns only ever raise the floor; the ceiling
comes from a construction, and whether one ever arrives is the tuple/list answer.

A computed key (`{(k): v}`) is the same shape from the supply side: it adds a
name nobody can read here, so the key set is genuinely open. Recording only the
statically-known names would read as closed and let resolve reject an access the
computed key supplies.

## Calls: the site is the node

A call constructs an arg-tuple; a param list destructures it. Same slice algebra,
opposite ends. So each argument attaches to the **call site** by position
(`Arg(i)`), the callee is named separately (`Callee`), and each param is a slot
of the fn by position (`Elem(i)`) -- which is how a call's `Arg(i)` and a param's
slot `i` meet.

The site, never the callee's hub. Arguments flowing into the callee would lose
their position, lose which site they came from, and conflate the arguments with
the function itself -- and every call site would pile onto one node, which is the
join the rule forbids. Keeping sites separate is what meet-over-callers reads and
what makes an arity conflict (`min > max`) detectable with both blame sites.

`a | b | c` means `c(b(a))`, so a pipe is a call and lowers through the same
construct. Recorded as a plain flow it would say the value BECOMES the function.

## Two algebras, disjoint

Records are keyed; tuples and lists are positional. Nothing crosses: a record is
never index-destructurable, a tuple never name-destructurable.

| | positional | keyed |
|---|---|---|
| domain | integer counts | field-name sets |
| ops | `+`, `-` | union, minus |
| covers | tuple/list, fn arity, variadic | records |
| example | `size(rest) = size(xs) - 2` | `keys(rest) = keys(r) - {a}` |

They share a *shape* -- a deferred expression over a source, resolved when the
source narrows -- but not an algebra. Calling both "size" loses the distinction.

## Records: order is precedence, not layout

Spread-with-field is the **update** form. `{..r, c: 3}` where `r` already has `c`
is not a collision and not a merge: the key set is unchanged and only a value
moves, so it is invisible to the type graph. Union only ever grows the set with
genuinely-new names, and there is no collision rule to design.

What order buys is diagnosis:

```
{a: 1, b: 2}     ->  {a, b}
{..r, c: 3}      ->  keys(r) + {c}     c added, or c updated
{c: 3, ..r}      ->  {c} + keys(r)     c is DEAD if r has c
{..r, ..s}       ->  keys(r) + keys(s) s's values win on overlap
```

Layout is a property of the resolved key set, decided by resolve. Source order is
update precedence -- later wins -- which is why `{c: 3, ..r}` deserves a warning
and why capture keeps the terms ordered.

## Alternatives, never met

Where several sources reach one node, capture records every alternative with its
origin:

```fink
x = match p:
  true: [1, 2]
  false: [1, 2, 3]
```

-> `size(x) = { 2 from arm-true, 3 from arm-false }`.

Not an interval `[2,3]`: an interval has already thrown away which arm gave
which, and the blame sites with it. Resolve reads the set -- all agree -> pinned;
disagree -> wide. The same applies to call sites: each is its own alternative,
and monomorphize-vs-widen is downstream policy.

This is also what keeps path-sensitivity reachable. Attaching a condition to each
alternative (`2 when p`) is a later, additive change to a structure that already
exists -- but only because capture kept the arms apart. Note that resolving
`size(x)` for a const-known `p` is const-folding over the value graph, not
refinement types; refinement types would only be needed to publish "returns a
2-tuple if its arg is true" for an *unknown* `p`, which is out of scope.

## Provenance on every edge

`origin` is not decoration. "r must have field a" is a useless diagnostic; "r
must have a, demanded by the `{a}` pattern at <origin>, but r was built at
<source> without one" is the message we want. Two-ended errors need both ends, so
every edge carries the AstId of the expression that imposed it -- not just
constraint edges.

## Pipeline position: post-desugar

Forced, and safe.

**Forced**: implicit-`pub` markers are injected by desugar
(`ast_desugar::inject_implicit_pub`), and interface emission keys off them. Only
a top-level plain-Ident bind exports; destructure binds and import binds do not.

**Safe**: desugar is only the partial-application pass. It rewrites `?` into
synthetic fns, injects `pub`, and rewrites `f _` into a no-arg call. It never
touches patterns (`// lhs is a pattern -- skip`), so spread structure, field
order, and pattern shape all survive. `pub` injection also deliberately reuses
the original LHS node id rather than minting a fresh one, keeping provenance at
the user-written position.

One thing desugar *does* erase: the wildcard-call rewrite drops the `Wildcard`
node, so `f _` and a genuine zero-arg call are indistinguishable afterwards.
Harmless for arity (both are 0), but it is a real erasure.

## Node space

Heterogeneous, deliberately:

- `Expr(AstId)` -- a value-producing expression.
- `Bind(BindId)` -- a name. The fan-in/fan-out **hub**: every use reads the same
  node, and every call site's arg flows into the same param node. Meet-over-callers
  needs that hub; collapsing names into their defining expression would lose it.
- `Anon(u32)` -- an intermediate with no name. `{a: {b}}` slices twice and the
  in-between value is written nowhere, which is why the slice cannot be collapsed
  away. Capture cannot mint `AstId`s (the arena belongs to parser/desugar), so
  anon nodes get their own counter.

`resolution` (from scopes) is reused for use->def. It has no entry for a binding
*site* -- a bind is not a reference to itself -- so capture indexes the reverse
direction from each `BindInfo.origin`.

## Not here

- No lattice, no fixpoint, no types. That is step 2.
- No value facts. `'spam'`'s type is `str`; that it is the constant `'spam'` is a
  value fact for a separate graph over these same nodes. Literal/singleton types
  are not modelled -- they would infect the whole type language, where a value
  fact is a leaf annotation.
- No errors. The K2 dead-write and `min > max` arity conflicts are *detectable*
  from what is captured, but detection is resolve's.

## Open

- **Termination** needs re-arguing. The old "monotone from both ends -> cannot
  oscillate" story assumed scalar min/max; symbolic terms introduce dependencies
  between size facts. No rebinding in fink means the size graph is a DAG, so
  resolving in topo order over the source DAG very likely settles it -- but it is
  an argument to make, not one that comes free.
- **Interface boundary for symbolic terms**: can an interface carry
  `fn [..T]: size 1+T` / `strip : fn {a, ..R}: R minus {a}`, or does crossing
  force pin-or-widen? One question spanning both algebras. Blocks nothing here
  (single-file, no interface emission).
- **`type:`/`enum:`/`union:` decls** are not captured yet. They are real node
  kinds and a named-type interface section will need them.
- **Guard heads are captured but unclassified.** A guard (`int i`) records a
  `Guard` edge from its head to the subject, because the head is a source fact
  and this is the last phase that sees it plainly. What the head MEANS is
  resolve's: a type guard narrows the subject's type in-branch, while a value
  guard (`y > 2` = `op_gt y, 2`) only constrains the type to support the op --
  its truth narrows the value, not the type. Telling those apart needs the
  head's own resolution, which capture does not have.
- **Operator identity is not recorded.** `a + b` and `a - b` capture the same
  edges; the op token is not on the node. Every operator is a protocol, so the
  lattice will want to know WHICH -- currently it would have to read the AST.
- **Duplicate keys** (`{a, a} = r`) record `rec {a, a}`. Capture records what the
  source says and resolve decides, but whether `Keys::Names` may contain
  duplicates should be settled before resolve reads it.
