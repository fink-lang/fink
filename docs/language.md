# ƒink Language

ƒink is a small, functional, indentation-based language. Values are immutable, types are inferred, IO is done through `std/io.fnk`.

Features not yet reachable in the compiler live in [roadmap.md](roadmap.md). For the execution model — what effects are, how modules run, how mutual recursion and IO fit — see [execution-model.md](execution-model.md).

---

## Quickstart

Save as `hello.fnk`:

```fink
{stdout, write} = import 'std/io.fnk'

pub main = fn ..args:
  write stdout, 'Hello, ƒink!'
  0
```

Run it:

```bash
fink hello.fnk
```

`fink <file>` is shorthand for `fink run <file>` — `run` is the default subcommand.

You'll see `Hello, ƒink!` on stdout. `main` returns an exit code — `0` for success — and is marked `pub` because the runner calls it from outside; see [Visibility](#visibility). For more on `read` / `write`, see [IO](#io).

---

## Comments

```fink
# end-of-line comment

---
block comment
---
```

---

## Literals

### Booleans

```fink
true
false
```

### Integers

Integer types are inferred from the literal's *shape* and value (the values below show the inferred type — type information isn't surfaced in tooling yet). Underscores separate digit groups and are ignored.

Decimal literals belong to the **math family** (signed, mix freely with floats). Hex / octal / binary literals belong to the **bits family** (unsigned, used for masks and bit patterns; don't mix with the math family). Explicit conversion across families is via the std-lib (`int(x)`, `uint(x)` — see `std/math`).

```fink
1_234_567              # i32  — bare decimals are signed
+1                     # i8   — sign prefix forces signed
-1                     # i8
0xFF                   # u8   — hex/oct/bin are unsigned
+0xFF                  # i8   — sign prefix forces signed (overrides bits family)
0xFfFf                 # u16
0xFFFF_FFFF            # u32
0xFFFF_FFFF_FFFF_FFFF  # u64
0o_1234_5670           # octal — unsigned by shape
0b_0101_1111           # binary — unsigned by shape
```

Width is the smallest type that fits the literal's value (signed range for signed literals, unsigned range for unsigned).

### Floats and decimals

Floats are sized the same way (`f32` / `f64`). Decimals are a distinct type and don't mix with floats.

```fink
1.0                    # f32
1.0e100_000            # f64
1.0d                   # decimal
```

### Strings

Single-quoted. A string with `${expr}` inside is a **template string** — the expression is evaluated and interpolated. Escape sequences work in any string.

```fink
'hello world'

'result: ${1 + 2}'

'line one\nline two'
```

Multiline strings start with `'` alone on a line and indent the content. Common leading whitespace is stripped from each line, and the surrounding newlines are preserved:

```fink
foo = '
  one
  two
  three
'

# foo == '\none\ntwo\nthree\n'
```

Block strings begin with `":` and end when the indent drops back. Common leading whitespace is stripped, but unlike the multiline `'` form, leading and trailing newlines are not included in the value. Template interpolation and embedded single-quotes need no escaping:

```fink
foo = ":
  one
  two

# foo == 'one\ntwo'
```

```fink
":
  template interpolation ${name}
  and 'quotes' without escaping
```

Use `'` when you want the surrounding newlines preserved; use `":` when you want a clean trimmed string and don't want to escape interior `'` or `${...}` segments.

Escape sequences:

```fink
'
  \n      - new line
  \r      - carriage return
  \v      - vertical tab
  \t      - tab
  \b      - backspace
  \f      - formfeed
  \\      - backslash
  \'      - single quote
  \$      - dollar sign
  \x0f    - hex byte (exactly 2 hex digits)
  \u{ff}  - Unicode code point between U+0000 and U+10FFFF
  \u{10_ff_ff} - underscores allowed for readability
'
```

#### Tagged templates

A function name immediately before a string literal calls the function with the string's parts and interpolated values. The standard library exposes two tags from `std/str.fnk`:

```fink
{fmt, raw} = import 'std/str.fnk'

fmt'result: ${1 + 2}'    # interpolates — same as 'result: ${1 + 2}'
raw'line\nbreak'         # leaves \n literal — no escape processing
```

A tag is just a function. It receives a single spread of the template's parts — an interleaved sequence of literal text segments and interpolated values, in source order. Defining your own:

```fink
fmt_log = fn ..parts:
  ...

fmt_log'hello ${name}, you have ${count} messages'
# calls fmt_log with parts ['hello ', name, ', you have ', count, ' messages']
```

## Collections

Collections come in two literal shapes:

- **Sequential** — `[ ... ]` — an ordered series of values.
- **Keyed** — `{ ... }` — values addressed by a key.

The shape is syntax. The runtime *type* is chosen by the compiler from what the literal contains. Sequential literals default to a `list`. Keyed literals default to a `record` when every key is known at compile time, otherwise a `dict`. To pick a different type explicitly — for example to dedup with a `set` — call its constructor.

### Sequential — `[ ... ]`

Ordered, zero-indexed.

```fink
[]
[1, 2, 3]
```

Multiline:

```fink
numbers = [
  1
  2
  3
]
```

For a specific sequential type, call its constructor with the elements as arguments:

```fink
{set} = import 'std/set.fnk'

set 1, 2, 2, 3   # set of 1, 2, 3 — duplicates collapsed
```

```fink
{list} = import 'std/list.fnk'

list 1, 2, 3     # explicit list constructor
```

### Keyed — `{ ... }`

A `record` has keys known at compile time. They can be identifiers, string literals (for keys with spaces or unusual characters), or parenthesised expressions the compiler can resolve at compile time.

```fink
{}
{foo: 1, bar: 2}
{'foo bar': 42}
{(1 + 1): 'two'}

point = {x: 1, y: 2}
```

When a key resolves only at runtime, the compiler builds a `dict` instead. There's no user-facing `dict` constructor yet — see [roadmap.md](roadmap.md#dicts).

---

## Identifiers and wildcards

Identifiers are sequences of UTF-8 graphemes. Hyphens and underscores are fine inside a name (whitespace around operators disambiguates from subtraction).

```fink
foo
foo-bar
foo_bar
ni_1234
```

`_` is the wildcard — a non-binding placeholder, not a name. Use it in patterns and parameter positions to discard.

```fink
_                        # in a pattern, discard
fn _, b: b               # ignore the first argument
[_, x] = [1, 2]          # discard first element
```

---

## Operators

### Arithmetic

```fink
-a                       # unary minus
a + b
a - b
a * b
a / b
a // b                   # integer divide
a ** b                   # power
a % b                    # remainder (sign follows dividend)
a %% b                   # true modulus (sign follows divisor)
a /% b                   # divmod — returns [quotient, remainder]
```

### Comparison

Comparison operators produce a `bool` and chain naturally:

```fink
a > b
a >= b
a < b
a <= b
a == b
a != b
a >< b         # disjoint — a and b have no element in common

1 < x < 10     # chained
```

`==` is structural equality: two values are equal when their contents are
equal, regardless of how or when they were constructed. This applies all the
way down — collections compare element by element, records key by key.

```fink
[1, 2, 3] == [1, 2, 3]         # true
{x: 1, y: 2} == {y: 2, x: 1}   # true — record key order does not matter
[1, 2] == [2, 1]               # false — list order matters

# Equality is recursive:
{pos: [1, 2]} == {pos: [1, 2]}  # true
```

Two values built independently are equal whenever their contents match — `==`
asks about value, never about identity. `!=` is its negation.

### Logical

Operate on booleans and return a boolean.

```fink
not a
a and b
a or b
a xor b
```

### Bitwise

Shared symbols with logical; dispatch is by value type.

```fink
not 0b0101_0101          # 0b1010_1010
0b1100 and 0b1010        # 0b0000_1000
0b1100 or  0b1010        # 0b0000_1110
0b1100 xor 0b1010        # 0b0000_0110

a << b                   # shift left
a >> b                   # shift right
a <<< b                  # rotate left
a >>> b                  # rotate right
```

### Ranges

```fink
0..10                    # 0 inclusive, 10 exclusive
0...10                   # 0 inclusive, 10 inclusive

0..                      # open end — 0 inclusive, runs to the end of the target
'foobar'.(-3..)          # 'bar' — slice from -3 to end

1 + 2..3 + 4             # (1 + 2)..(3 + 4) — `..` binds looser than arithmetic
(1 + 2)..(3 + 4)         # parens optional for clarity
```

Range literals are first-class values.

### Membership

`in` / `not in` test membership across any container that supports it — ranges, sequences, sets, and keyed types (records, dicts):

```fink
5  in 0..10              # range
2  in [1, 2, 3]          # sequence element
'x' in {x: 1, y: 2}      # keyed type — checks the keys, not the values
5  not in 0..3           # negated form
```

### Member access

By name:

```fink
point.x
foo.bar.spam
```

By expression — the expression must be resolvable at compile time, or the operand's type must implement `.`:

```fink
[10, 20, 30].(0)         # 10

key = 'x'
point.(key)              # point.x

point.'x'                # string-literal form of .(expr) — useful for keys that aren't valid identifiers
```

### Spread

Destructures on the left, splices on the right.

```fink
[head, ..tail] = [1, 2, 3]

greet = fn name, ..titles: '${name} — ${titles}'

both = [..left, ..right]
merged = {..a, ..b}
```

---

## Precedence and grouping

Parentheses group. Newlines separate statements.

`;` is the inline statement separator — it binds tighter than `,`, so `[add 1, 2; add 3, 4]` is `[(add 1, 2), (add 3, 4)]`, not `[add 1, (2; add 3), 4]`. Use it when you want to keep multiple statements on one line that would otherwise span several:

```fink
15 == (1 + 2) * (2 + 3)

[3, 7] == seq
  add 1, 2
  add 3, 4

[3, 7] == [add 1, 2; add 3, 4]
```

---

## Bindings

ƒink bindings use pattern matching — the left side is a pattern, the right side is the value.

### Left-hand

```fink
foo = 1

[a, b] = [1, 2]
{x, y} = point
{x, y: z} = point        # bind x to point.x and y to point.z
```

### Right-hand

`expr |= pat` evaluates `expr` and binds it to `pat`. The same patterns as `=` work; the only difference is direction. Useful when the value-producing expression is long and the binding name reads better on the right:

```fink
foo
  arg1
  arg2
|= result
```

### Guards

Any pattern position accepts a guard — a boolean expression that must hold for the pattern to match.

```fink
[x, y > 2] = [1, 3]
[x, is_even y] = [1, 4]      # assumes a user-defined `is_even`
```

### Nesting and spread

```fink
[a, [b, c]] = [1, [2, 3]]

{a, b: {c, d}} = {a: 1, b: {c: 2, d: 3}}

[head, ..tail] = [1, 2, 3, 4]
[head, ..middle, end] = [1, 2, 3, 4]
```

#### binding values of sub patterns

```fink
# TODO settle on the idomatic forms
{foo=b: {c, d}} = {a: 1, b: {c: 2, d: 3}}
{b: foo={c, d}} = {a: 1, b: {c: 2, d: 3}}
{b: foo |= {c, d}} = {a: 1, b: {c: 2, d: 3}}

[foo=[bar, spam]] = [[1, 2]]
[foo |= [bar, spam]] = [[1, 2]]
# TODO inconsistent in tests
[a, [b, c] |= d] = foo
```



### Keyed patterns match partially; sequential patterns match exactly

```fink
{a} = {a: 1, b: 2}       # fine — keyed patterns match partially
[a] = [1, 2]             # fails — sequential pattern has extra elements
[a, ..] = [1, 2]         # fine — `..` discards the rest
```

A sequential pattern matches a list of exactly its length unless it ends in a
spread. The two spread forms differ in how many trailing elements they require,
mirroring the range operators (`...` is the larger of the two):

```fink
[a, ..]                  # a, then zero or more — matches [1] and [1, 2]
[a, ...]                 # a, then one or more  — matches [1, 2] but not [1]
[a, ..rest]              # a, then the rest captured (may be empty) into `rest`

[..]                     # matches any list, including []
[...]                    # matches any non-empty list
```

`..` is the loose form (`>= 0` remaining); `...` demands at least one more. Use
a bound spread (`..rest`) when you want the remaining elements as a value.

### String patterns

A template string on the left-hand side captures interpolation holes from a literal-on-the-right.

```fink
'start ${middle} end' = 'start foo end'
# middle == 'foo'
```

---

## Functions

Defined with `fn args: body`. Zero args is `fn: body`.

```fink
add = fn a, b:
  result = a + b
  result
```

A single-line form is also fine when the body is short:

```fink
add = fn a, b: a + b

greet = fn: 'hello'
```

### Pattern-matched parameters

Same pattern language as bindings:

```fink
sum = fn {x, y}: x + y
head = fn [head, ..]: head
```

### Varargs

One trailing `..rest` parameter captures the rest of the arguments as a sequence. (Interpolating a sequence renders it as `[a, b, c]`.)

```fink
log = fn prefix, ..parts:
  '${prefix}: ${parts}'

log 'tags', 'red', 'green'   # 'tags: [red, green]'
```

### `fn match`

Syntactic sugar for `fn args: match args:`. Use when the whole function body is a `match` on the parameter.

```fink
classify = fn match n:
  n > 0: 'positive'
  n < 0: 'negative'
  _:     'zero'
```

is the same as

```fink
classify = fn n: match n:
  n > 0: 'positive'
  n < 0: 'negative'
  _:     'zero'
```

### Higher-order, closures, recursion

Functions are values. They close over their enclosing scope. Module-level functions can refer to each other in any order (mutual recursion):

```fink
is_even = fn n:
  match n:
    0: true
    _: is_odd  n - 1

is_odd = fn n:
  match n:
    0: false
    _: is_even n - 1
```

Mutual recursion only works at module scope. Inside a function body or block, bindings are not pre-declared — referring to a name before it is bound is an error. If you need mutual recursion in a nested scope, hoist the helpers to module level.

---

## Application

Apply arguments to a function by writing them after it, separated by commas. (For `;` see [Precedence and grouping](#precedence-and-grouping).)

```fink
log 'hello'
add 1, 2

add
  mul 2, 3
  mul 3, 4
# same as:
add (mul 2, 3), (mul 3, 4)

add mul 2, 3; mul 3, 4
```

Nested application is right-to-left:

```fink
foo bar spam
# same as:
foo (bar spam)
```

To call a zero-argument function, pass the wildcard `_` as the sole argument:

```fink
greet = fn: 'hello'

greet _                  # calls greet with no arguments
```

### Tagged postfix application

A literal followed by a function name applies the function to the literal. Useful for unit-like wrappers and other post-fix conversions:

```fink
10sec                    # sec 10
10.5min                  # min 10.5
(foo)min                 # min foo
```

### Partial application with `?`

`?` in an expression stands for a hole that, taken together with the expression's scope, becomes a function of one argument.

```fink
add5 = add 5, ?
# same as:
add5 = fn $: add 5, $

inc = ? + 1
# same as:
inc = fn $: $ + 1
```

`?` bubbles up to the nearest scope boundary. The boundaries are:

- a parenthesised group `(...)`,
- a pipe segment (everything between two `|`s, or from a `|` to the start of the statement),
- the right-hand side of a binding (`lhs = rhs` — the bubble stops at `rhs`, never engulfs the `=`),
- a standalone top-level expression.

All `?` in the same scope refer to the same single parameter.

```fink
[?, ?]                   # fn $: [$, $]
{foo: ?, bar: ?}         # fn $: {foo: $, bar: $}

(foo ?.(1), ?.(2))       # fn $: foo $.(1), $.(2)  — one input, used twice
```

Parenthesise to narrow the scope:

```fink
{bar: (? + 2), spam: (? + 3)}
# same as:
{bar: fn $: $ + 2, spam: fn $: $ + 3}
```

---

## Pipes

`|` applies left-to-right. Each pipe segment is its own partial-application scope.

```fink
'hello' | capitalize | log
# same as:
log capitalize 'hello'
```

With partial application, each segment uses `?` for the incoming value:

```fink
add = fn a, b: a + b

result = 2
  | add 3, ?           # add 3 to 2
  | add 10, ?          # then add 10
# result == 15
```

Use `..?` to splat a sequence into multiple arguments:

```fink
[1, 2] | add ..?         # add 1, 2
```

---

## Pattern matching

`match` tries each arm top-to-bottom; the first that matches wins. Bindings from the matching pattern are in scope for the arm's body.

```fink
classify = fn match n:
  0:                  'zero'
  n > 0 and n < 10:   'small positive'
  n > 0:              'large positive'
  _:                  'negative'
```

Deep structural matching:

```fink
describe = fn match point:
  {x: 0, y: 0}:         'origin'
  {x: 0, y}:            'on y-axis at ${y}'
  {x, y: 0}:            'on x-axis at ${x}'
  {x, y}:               '(${x}, ${y})'
```

Sequence and record patterns support spread:

```fink
match items:
  []:              'empty'
  [x]:             'one: ${x}'
  [x, ..rest]:     'head ${x}, rest ${rest}'

match config:
  {}:                  'empty'
  {debug: true, ..}:   'debug mode'
  {..anything}:        'some config'
```

Patterns match by *shape*, not concrete type. A `[..]` pattern matches anything sequence-like — list, set, range. A `{..}` pattern matches anything keyed — record, dict.

String patterns capture holes in a template:

```fink
match 'hello world':
  'hello ${rest}': rest      # 'world'
  _: ''
```

---

## Modules

A file is a module.
Use `import` to use values from other modules.

```fink
{write, stdout} = import 'std/io.fnk'

log = fn ..args:
  write stdout, '${args}\n'

pub main = fn ..args:
  log ..args
  0
```

Path resolution:

- `./foo.fnk` and `../bar.fnk` — relative to the importing file.
- `std/*.fnk` — bundled standard library (e.g. `std/io.fnk`, `std/list.fnk`, `std/set.fnk`, `std/str.fnk`).

### Visibility

A relative path can only name a file inside the same package; an absolute path always crosses out of one. That distinction *is* the package boundary — there is no manifest and nothing to declare.

Names bound at the top level of a module reach the whole **package**: importable by a
relative path, invisible to an absolute one. Marking a binding `pub` makes it
**public** — part of the package's API, importable from anywhere. Bindings
below module level are neither; they never leave the module.

```fink
# package-wide — this package only
helper = fn x:
  x + 1

# public API
pub add = fn a, b:
  a + b
```

`pub` marks the binding, whatever that binding binds — so a destructure
publishes every name in its pattern:

```fink
pub {Some, None} = enum:
  Some _
  None
```

To publish only part of one, mark the names individually:

```fink
{Ok, Err, Retry} = result_types _
pub Ok
pub Err                      # Retry stays package-only
```

Ceremony falls on the API surface rather than on internals, which are usually
the larger set: a library shares helpers across its own files for free, and
says `pub` only where it means to make a promise. Forgetting `pub` surfaces as
a failed import on the consumer's side — noisy, and easily fixed — where an
accidental export would instead be a commitment you cannot quietly withdraw.

A test importing `std/set.fnk` therefore exercises the public API exactly as a
consumer sees it, while `./set.fnk` reaches the same file's internals.

---

## IO

stdio uses simple `read` / `write` calls on file descriptors imported from `std/io.fnk`. Cooperative scheduling, futures, and channels are userland constructs built on the [effects substrate](#effects) — they live in `std/*.fnk`, not as language keywords.

### `main` and stdio

The runner calls `main` with `..args` — CLI argv. `main` returns an exit code. It must be `pub`: the entry point is called from outside the package, so it is part of the public surface like any other externally-reachable name. The fd constants (`stdin`, `stdout`, `stderr`) and the IO functions (`read`, `write`) come from `import 'std/io.fnk'`.

```fink
{stdout, write} = import 'std/io.fnk'

pub main = fn ..args:
  write stdout, 'Hello, world'
  0
```

### Writing to a stream

`write fd, value` writes `value` to `fd` and returns `fd`. The return value enables chaining via the pipeline operator:

```fink
stdout
| write ?, 'foo'
| write ?, 'bar'
```

This writes `foobar` to stdout.

### Reading raw bytes

`read fd, n` reads up to `n` bytes from `fd` (synchronously today):

```fink
bytes = read stdin, 1024
```

---

## Effects

ƒink's effects substrate is intentionally minimal, exposed from `std/effects.fnk`:

- `suspend fn resume: ...` -- capture the current continuation as `resume`, then run the user fn with `resume` as its argument. `resume v` transfers control back to the point just after `suspend ...` with `v` as the suspend expression's value. Multi-shot: `resume` may be called any number of times (or zero -- if user_fn never calls it, that thread of execution ends).
- `unique _` -- mint a fresh `opaque` identity, used to key an effect's own slot in the threaded context.
- `get_ctx_for key` / `set_ctx_for key, value` / `upd_ctx_for key, updates` -- read, write, and merge the slot for `key`. The context is a keyed record; each effect owns a slot keyed by its `unique` identity, so effects never collide. (The raw whole-context primitives are substrate-internal and not exposed.)

Combined, these are enough to express effect handlers, generators, coroutines, schedulers, backtracking, and exceptions as plain ƒink library code.

```fink
{suspend} = import 'std/effects.fnk'

result = suspend fn resume:
  resume 42
# result == 42
```

```fink
{unique, set_ctx_for, get_ctx_for} = import 'std/effects.fnk'

state = unique _
set_ctx_for state, {count: 0}
{count} = get_ctx_for state
```

The `with H: B` syntactic form is still parsed by the language, but the **library shape on top of `suspend` is in flight**. `abort`, named handlers, retry/return semantics, and the rest of the effect-handler vocabulary are being rebuilt as userland code in `std/effects.fnk`. The substrate exists so they can be -- the surface above it is not yet stable.

---

## Block scoping

Every indented body is its own scope; bindings inside don't leak out.

```fink
result = (
  tmp = 10 + 20
  tmp * 2
)
# tmp is not in scope here
# result == 60
```

Record field bodies, match arm bodies, and function bodies behave the same way. Module scope is the only place where bindings are mutually recursive — order of definition does not matter inside a module.

---

## Indentation

Indented lines continue the preceding construct. A decrease in indent ends the construct.

```fink
add
  mul 2, 3
  mul 3, 4

# continuation after a comma is fine
foo bar,
  spam
```

For inline statement separation with `;` see [Precedence and grouping](#precedence-and-grouping).

---

## Further reading

- [execution-model.md](execution-model.md) — how a ƒink program runs.
- [debugging.md](debugging.md) — running ƒink under a debugger.
- [roadmap.md](roadmap.md) — designed features not yet reachable.
- [../CONTRIBUTING.md](../CONTRIBUTING.md) — build, test, contribute.
- [../src/README.md](../src/README.md) — how the compiler is organised.
