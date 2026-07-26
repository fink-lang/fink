# Types

Flow-graph capture — the substrate type inference is built on. Walks the
post-desugar AST and records what the source structurally says: how values move,
how destructures carve them up, and what shape each construction has. It infers
nothing.

## Key files

- [ir.rs](ir.rs) — the vocabulary: `NodeRef`, `Slice`, `SizeExpr`, `KeyExpr`,
  `Shape`, `Edge`, `Alt`, `CaptureResult`.
- [capture.rs](capture.rs) — the walk. Total: no errors, no decisions.
- [resolve.rs](resolve.rs) — narrowing the graph into types. All policy lives
  here, swappable without re-walking the AST.
- [iface.rs](iface.rs) — emitting the interface as ordinary fink.
- [render.rs](render.rs) — a debug dump of the graph as normalised fink.
- `iface_*.test.fnk` — interface snapshots, the observable surface, one file per
  area: [recs](iface_recs.test.fnk) (also the shape/conventions reference),
  [scalars](iface_scalars.test.fnk), [tuple](iface_tuple.test.fnk),
  [fn](iface_fn.test.fnk), [enum](iface_enum.test.fnk),
  [union](iface_union.test.fnk), [generic](iface_generic.test.fnk).
  `fink test --bless` regenerates them.

## Design

- [capture-model.md](capture-model.md) — the contract: what capture must record
  and why. Read this before changing the walk.

## The rule

> **Capture never joins. Resolve joins. Anything capture joins is unrecoverable.**

Capture runs once and downstream reads only what it wrote, so a fact omitted here
cannot be recovered without redesigning the pass. Sizes and key sets are recorded
as symbolic expressions over source nodes (`[1, 2, ..xs]` → `2 + size(xs)`), never
as counts; where several sources reach one node, every alternative is kept with
its origin rather than met.

## Reading the dump

The graph is an INTERNAL, and the dump exists for debugging it — not as a test
surface. Snapshot-testing it would pin arena ids and edge bookkeeping that churn
on every rule tweak while testing nothing observable; the thing to test is the
narrowed types resolve publishes.

The dump writes the graph back as fink in normal form: **every node is a
binding**, named where the source named it and minted `v_N` where it did not.

```text
strip = fn r:              ->    a = r.a
  {a, b: {c}, ..rest} = r        v_1 = r.b
  rest                           c = v_1.c
                                 rest = rec_drop r, (symbols 'a', 'b')
                                 # v_1 : rec {c}
                                 # r : rec {a, b} + ..
                                 # strip : fn/1
                                 pub strip
```

No new notation: a select is `r.a`, a symbolic remainder is an ordinary call,
and shape facts ride as comments (they are facts *about* nodes, not values, so
they cannot be bindings). Construction dumps as its own source — a record
literal's field edges say nothing the literal does not already say — while
destructuring and slices, which introduce values the source never named, are
what the dump actually shows.

Reach it through the `capture` host service:

```fink
{capture} = import 'fink/compile.fnk'
capture ƒink:
  ...
```

## Where it sits

Post-desugar, reading `DesugaredAst` (both the AST and the scope result — it
reuses `resolution` for name flow rather than resolving names itself). It is not
part of the compile pipeline — no codegen stage consumes it.

## The interface

The observable output, and the thing to test. It is ORDINARY FINK — `type:`
declarations and bindings — so there is no bespoke grammar to maintain. The
discipline that buys: anything inference can infer, the surface type language
must be able to spell.

**The interface is the module with types where the values were**, binding for
binding. A userland `Point = type: ...` is re-listed verbatim, because a type
declaration already IS its own type. There is no `Exports` record wrapping the
rest — that would state the same relationship in a second notation (record
fields) beside the bindings a type declaration already is.

```fink
{types} = import 'fink/compile.fnk'
types ƒink:
  foo = {bar: 'spam'}
```

```text
·T_1 = type:
  bar: str

foo = ·T_1
```

An export that does not narrow is listed as `name = _` rather than dropped: the
name exists, only its type is unknown, and a consumer needs to know it is there in
order to fall back to the dynamic path. **Correctness never depends on this
pass** — a wide type simply means the dynamic path stands.

**Anonymous record types are structural.** They have no declared name to be
nominal about, so the same fields at the same types are the same type and share
one declaration — `{bar: 'spam'}` and `{bar: 'ni'}` are both `·T_1`. (A
user-declared `type Foo:` mints its own identity and must never be merged with a
structural twin; that path does not exist yet.)

**Derived types are flattened, not inherited.** A spread of a closed source
(`{..foo, c: 4}`) publishes the full field set, not `..·T_1 + {c}`: the
interface says what a value IS, not how it was built, and a derivation that can
be evaluated is evaluated — the same rule that lets a symbolic `minus` pin.
Flattening also keeps structural identity free, since a spread-built record and
a literal with the same fields produce one declaration rather than two spellings
of one type. An inheritance VIEW is derivable later from field-set containment
if it is wanted; it does not need to be recorded. The `..T` spelling would earn
its place only for an OPEN source, which cannot be flattened.

Generated type names carry the `·` sigil, matching CPS's `·v_<id>` — it is not
writable in user source, so a generated name can never collide with a user's own.
The NUMBERING is provisional: Nth in emission order. A real scheme must be
content-derived so an unrelated edit does not renumber the file.

## Status

Step 2 of three:

1. **Capture** — edges + properties, no lattice. Done.
2. **Type lattice** → interface emission. FIRST SLICE done: scalars, concrete
   records (incl. nested), field selects (`r.a`), record slices — a symbolic
   `minus` resolves once its source pins, which is the gradual model paying
   off — and known-size **tuples** (positional `type:`, incl. positional
   destructure `[a, b] = t`). Size, not homogeneity, discriminates tuple from
   list: a `[...]` narrows to a tuple only when its size pins. Still wide:
   LISTS (unbounded positional values), imports, spread-built or open
   positional values, and any record whose key set never closes. The format
   grows case by case rather than being designed up front.

   **Generics** are a type CONSTRUCTOR, not a type: `Box = type T:` names a
   function from types to types, and only applying it (`Box int`) names a
   type. The declaration publishes verbatim, params and all; a param is an
   ordinary name scoped to the declaration's own block, so it travels and
   renders as written. An application resolves through the same `Guard` edge
   nominal construction already uses, with the arguments read off the site --
   they are NOT substituted into the body, because the interface says what a
   value IS (`Box int`) rather than re-spelling its structure at every use.

   Known gap, with a skipped test stating the right expectation: **fn types**
   (`f = fn a: a` publishes `_`, but the identity has a knowable type).
3. **AbstractValue lattice** over the *same* edges → const-fold. Not started.
