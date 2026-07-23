# Roadmap

What's designed but not yet usable from ƒink source. Features listed here have some presence in the compiler or runtime; they just aren't reachable to a ƒink programmer yet.

For features that *work today*, see [language.md](language.md).

## Error handling (`try`)

`try` parses and lowers through CPS as a passthrough. The language-level semantics — `Ok` / `Err` values, propagation from the enclosing function, `match Ok / Err` patterns — aren't wired yet. Once they are, `try foo` will unwrap on `Ok` and propagate the `Err` up the call stack.

```fink
content = try read_file 'config.toml'
# on Ok: content bound; on Err: propagate out of this fn
```

## Dicts

Records are HAMT-backed and carry the dynamic-key machinery already (get / set / delete / size / merge / structural equality), so a dict is the same runtime structure as a record. What's missing is the language-level distinction: a `dict` constructor with dynamic string keys, as opposed to records' compile-time-known identifier keys, isn't reachable from source, and there's no dedicated dict type — records do both jobs today.

```fink
{dict} = import 'std/dict.fnk'

scores = dict 'alice': 1, 'bob': 2
```

## Macros

Compile-time AST manipulation — `macro` definitions, `eval`, `gen_ast`-style APIs. Entirely future work; nothing in the compiler.

## Effect-handler libraries

The substrate (`suspend` + threaded ctx) ships today. The user-facing handler library on top of it -- `with`-block semantics, `abort` / `retry`, named handlers, op dispatch -- is being rebuilt as userland code in `std/effects.fnk`. Conventional libraries above that -- `cancel` / `catch` for error short-circuiting, `find` for early-return search, `state` for scoped mutable state, `cleanup` for resource lifecycle, transactional `commit`/`rollback`, etc. -- are pure ƒink code against the userland handler library once it lands. See [execution-model.md](execution-model.md) §7 for the shape.

## Float exponentiation

`**` lowers to integer-only square-and-multiply on i64. Float operands (e.g. `2.0 ** 0.5`) need `exp` / `ln` math primitives — blocked on a `std/float.wat` that doesn't exist yet.

## Ordering operator (`<=>`)

A three-way comparison returning `LT` / `EQ` / `GT` was designed but isn't shipped — `<=>` doesn't lex, and `LT`/`EQ`/`GT` aren't defined. The pairwise `<` / `<=` / `>` / `>=` / `==` / `!=` operators cover most needs today.

## Advanced pattern matchers

A few advanced match forms are parseable but don't lower end-to-end yet:

- Spread guards: `[..(is_odd), ..evens] = [1, 2, 3, 4, 5]`
- String range patterns as match arms: `'a'..'z'`
- Pattern-position call guards with spread capture: `[..(is_divisible_by ?, 3) |= divs, ..rest]`

## Enforcing module visibility

`pub` and the package/public split are part of the language (see
[language.md](language.md#visibility)), but nothing yet *enforces* them: the
runtime module registry carries no visibility, and `import` does not filter
what it hands back. An absolute import naming a package-only name currently
resolves as if it were public.

Enforcement lands at compile time once interface files carry visibility per
binding -- the gradual-typing path, dynamic first and static once the analysis
exists, rather than filtering the registry at runtime. Until then `pub` is
documentation and discipline, and the violations it will surface are a list of
real mistakes rather than a migration.

A `priv` level (module-private, tighter than package) is a possible later
addition. It is deliberately not in the initial set: names reachable only by a
relative import are already confined to code the same author controls, so the
finer boundary would protect an author from themselves rather than from a
package's consumers.

## Types and protocols

Deferred pending a broader design conversation. Not documented here until the model is settled.
