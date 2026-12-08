# midad: language brief for writing programs in the AI-native language, the language agents write

This is everything you need to write a correct midad program. It is a language
brief only: no build tooling, no repository layout, no discussion of the
implementation.

## What a program is

An midad program is a Markdown file. It must start with YAML frontmatter that
declares the format version; a plain Markdown file without it is never executed.

A complete, runnable program is [brief/evens.md](brief/evens.md); read it
first. It has the frontmatter, a `fn` block and an `exec` block.

Two block tags matter:

- ` ```fn ` holds function definitions.
- ` ```exec ` is the entry point: its statements run in order, top to bottom.

Other fenced blocks (```rust, ```text, ...) are ignored. A file may have several
`fn` blocks and exactly one `exec` block.

## Values and types

| type | written as | example |
| --- | --- | --- |
| `number` | whole numbers | `42`, `-7` |
| `float` | decimals | `3.5`, `2.0` |
| `string` | double quotes | `"hello"` |
| `boolean` | keywords | `true`, `false` |
| `list` | square brackets | `[1, 2, 3]`, `[]` |
| `map` | braces, string keys | `{"a": 1}`, `{}` |
| `option` | `Some(x)` or `None` | `Some(3)` |
| `result` | `Ok(x)` or `Err(e)` | `Ok(1)` |

A variable's type is fixed when it is declared. `let` declares a mutable
variable, `const` declares one that cannot be reassigned.

```
let count = 0;          // mutable
const limit = 10;       // fixed
count = count + 1;      // fine
```

### Type names in signatures

These are the exact words to use for a parameter or return type: `number`,
`float`, `string`, `boolean`, `list`, `map`, `option`, `result`, `any`, `void`.

A function that returns nothing is `void`. A function that may return `None` is
`option`. A function that returns `Ok` or `Err` is `result`. There is no
`Result<T, E>` and no `Option<T>`: the payload is not part of the type, it is
checked when the value is used. `number?` and `string?` also parse, as sugar for
`option`.

### String escapes

Inside a double-quoted string these are the only escapes: `\"` for a quote,
`\\` for a backslash, `\n` for a newline, `\t` for a tab. Any other backslash
sequence is a parse error. There is no `\r` and no `\u`.

## Statements

```
if (x > 0) {
  print("positive");
} else {
  print("not positive");
}

let i = 0;
while (i < 5) {
  print(str(i));
  i = i + 1;
}
```

Every statement ends with `;`. Braces are required. Blocks nest.

A block opens on the line that ends with `{` and closes on a line of its own
that starts with `}`. A whole `if` also fits on one line, with or without an
`else`: `if (x > 0) { print("a"); } else { print("b"); }`.

A statement ends with `;`, not with the end of its line: while a `(`, `[` or `{`
is still open, the next line continues the same statement, so a list, a map or an
argument list can be written one item per line with a comma after each. A line
that opens a block (`if (…) {`, `else {`, `par … {`) is not a continuation.

`if let` unwraps an option or result and runs the block only when it matches:

```
if let Some(v) = maybe(3) {
  print(str(v));
} else {
  print("nothing");
}
```

`if let Ok(...)` and `if let Err(...)` work the same way on a `result`. Both need
a function that returns one; here is the whole thing, since `result` payloads
are not in the type:

```
function half(n: number): result {
  if (n % 2 == 0) {
    return Ok(n / 2);
  }
  return Err("odd");
}
```

```
if let Ok(v) = half(8) {
  print(str(v));
}
if let Err(e) = half(3) {
  print(str(e));
}
```

## Functions

Functions are declared in `fn` blocks with typed parameters and a typed return
value. Inside the block the syntax is `function name(a: number, b: string):
number { ... }`; a function that returns nothing is declared `void` and its body
may end without a `return`. See [brief/evens.md](brief/evens.md) for one that
returns a boolean.

Recursion is allowed. Every path through the body must end in a `return`, or
the function must be declared `void`; otherwise the type checker rejects the
program. A `return` inside an `if`, `while` or `if let` block counts for that
path, and it ends the function there, so a body may return from inside an `if`
and again from its last line. A path that can reach the closing `}` without
returning is the error, and the usual fix is one more `return` after the block.

A parameter typed `fn` takes the name of a function: `function twice(f: fn,
x: number): number { return f(f(x)); }` is called as `twice(double, 3)`. The
name has no parentheses and must be written out; it cannot be stored in a list,
returned, assigned with `let` or computed. There are no closures. Each distinct
function you pass gets its own checked copy, so the types come from the call:
`twice(shout, 3)` with a string function is a type error. See
[../examples/function_refs.md](../examples/function_refs.md).

## A parallel loop

`par` runs independent iterations on worker threads and adds up one accumulator:

```
let total = 0;
par i in 0..n with total {
  total = total + i;
}
```

The body may use `i`, the accumulator and its own locals, and nothing else from
outside: the iterations must not share state. The accumulator must be a number
and may only be updated as `total = total + something`. `return` and another
`par` are not allowed inside the body. The interpreter runs the same loop
serially and prints the same number.

## Operators

`+ - * / %` for arithmetic, `+` also concatenates strings, `== != < <= > >=` for
comparison, `&& || !` for booleans. `/` always yields a float, so `7 / 2` is 3.5;
integer division is `idiv(a, b)`, which floors, so `idiv(-7, 2)` is -4.
Parentheses group as usual.

## Builtins

All 72, with the argument types and the return type taken from `midad spec
--json`. `None` is a value, not a builtin. A call that answers `void` mutates in
place and answers nothing, and a call that answers `any` needs a cast before it
is used as a number or a string.

- `len(x: list|string|map) -> number` The number of elements, characters or keys.
- `read_file(x: string) -> option` Reads a file as text; `None` when it cannot be read. Needs `fs_read`.
- `write_file(x: string, y: string) -> result` Writes text to a file and answers `Ok(bytes written)` or `Err(the OS message)`. Needs `fs_write`.
- `http_get(x: string) -> option` Fetches a URL and answers the body as text, or `None`. Needs `net`.
- `http_post(x: string, body: string, content_type: string) -> option` POSTs the body with that content type and answers a 2xx body as text, or `None`. Needs `net`. A redirect answers `None` and the body is not sent twice.
- `json_get(x: string, y: string) -> option` Reads one key out of JSON text; `None` when the text or the key is missing.
- `html(x: string) -> string` Renders an `html:NAME` template, optionally binding its holes from a map.
- `str(x: number|float|string|boolean|list|map|option|result|any) -> string` Any value as a string; lists and maps come out as compact JSON.
- `int(x: number|float|string) -> number` A number from a number, a float or a whole-number string. A bad string is a runtime error.
- `int.parse(x: string) -> option` A number as an option: `None` for anything that is not a whole number.
- `float.parse(x: string) -> option` A float as an option: `None` for anything that is not a number.
- `int_or(x: string, y: number) -> number` A number from a string, or the fallback when it cannot be parsed.
- `float_or(x: string, y: float|number) -> float` A float from a string, or the fallback.
- `float(x: number|float|string) -> float` A float from a number, a float or a numeric string.
- `abs(x: number|float) -> any` The value without its sign, of the type it was given.
- `min(x: number|float, y: number|float) -> any` The smaller of two numbers of one type; an int with a float is refused.
- `max(x: number|float, y: number|float) -> any` The larger of two numbers of one type; an int with a float is refused.
- `round(x: number|float) -> number` The nearest whole number, halves away from zero, as a number.
- `floor(x: number|float) -> number` The nearest whole number at or below, as a number.
- `ceil(x: number|float) -> number` The nearest whole number at or above, as a number.
- `print(x: number|float|string|boolean|list|map|option|result|any) -> void` Writes a value and a newline to standard output.
- `push(x: list, y: number|float|string|boolean|list|map|option|result|any) -> void` Adds one element to the end of the list, in place; the call answers nothing.
- `at(x: list, y: number) -> any` The element at an index, as `any`. A bad index is a runtime error.
- `at_or(x: list, y: number, z: any) -> any` The element at an index, or `z` when the index is outside the list. A negative index answers `z` too.
- `idiv(x: number, y: number) -> number` Integer division, floored: `idiv(-7, 2)` is `-4`. A zero denominator is a runtime error.
- `set_at(x: list, y: number, z: number|float|string|boolean|list|map|option|result|any) -> void` Replaces the element at an index, in place; the call answers nothing.
- `remove_at(x: list, y: number) -> any` Removes the element at an index, in place, and answers the element it removed.
- `get(x: map, y: string) -> any` The value for a key, as `any`; `None` when the key is absent.
- `has(x: map, y: string) -> boolean` Whether a map has a key.
- `put(x: map, y: string, z: number|float|string|boolean|list|map|option|result|any) -> map` A new map with a key set to a value.
- `del(x: map, y: string) -> map` A new map without a key.
- `keys(x: map) -> list` The keys of a map, in byte order.
- `Some(x: number|float|string|boolean|list|map|option|result|any) -> option` Wraps a value in a non-empty option.
- `Ok(x: number|float|string|boolean|list|map|option|result|any) -> result` Wraps a value in a successful result.
- `Err(x: number|float|string|boolean|list|map|option|result|any) -> result` Wraps a reason in a failed result.
- `is_some(x: option) -> boolean` Whether an option holds a value.
- `is_none(x: option) -> boolean` Whether an option is empty.
- `unwrap_or(x: option|result, y: number|float|string|boolean|list|map|option|result|any) -> any` The value inside an option or result, or the fallback.
- `is_ok(x: result) -> boolean` Whether a result is `Ok`.
- `is_err(x: result) -> boolean` Whether a result is `Err`.
- `json.parse(x: string) -> any` Parses JSON text into a value; `None` when the text is not JSON.
- `json.at(x: number|float|string|boolean|list|map|option|result|any, y: string) -> any` Reads one key out of a parsed JSON value.
- `json.stringify(x: number|float|string|boolean|list|map|option|result|any) -> string` A value as JSON text.
- `respond(x: number, y: number|float|string|boolean|list|map|option|result|any, z: number|float|string|boolean|list|map|option|result|any) -> map` A response for a route: status 100 to 599, a body, and optionally headers.
- `respond_html(x: number, y: string) -> map` A response whose body is sent as HTML.
- `eval_source(x: string) -> map` Runs a string as a program and answers a map with its output. Needs `eval`.
- `split(x: string, y: string) -> list` Splits a string on a non-empty separator.
- `lines(x: string) -> list` The lines of a string: the `\r` of a CRLF file taken off, and no empty last line for text that ends in a newline.
- `trim(x: string) -> string` The string without leading and trailing whitespace.
- `contains(x: string|list, y: number|float|string|boolean|list|map|option|result|any) -> boolean` Whether a string contains a substring, or a list an element.
- `is_null(x: number|float|string|boolean|list|map|option|result|any) -> boolean` Whether a value is `null`: a SQL `NULL` from `db.query`, a JSON null, or the `null` literal. Not true of `None`.
- `type_of(x: number|float|string|boolean|list|map|option|result|any) -> string` The runtime kind: `int`, `float`, `string`, `bool`, `list`, `map`, `option`, `result`, `null`.
- `chars(x: string) -> list` A list of one-character strings.
- `join(x: list, y: string) -> string` Joins a list of strings with a separator.
- `upper(x: string) -> string` The string in upper case. A native C build refuses it.
- `lower(x: string) -> string` The string in lower case. A native C build refuses it by name, and `--native-all` builds it with Cranelift instead, so it runs natively either way.
- `replace(x: string, y: string, z: string) -> string` Every occurrence of a substring replaced with another.
- `substr(x: string, y: number, z: number) -> string` A slice: start index and length.
- `sort(x: list) -> void` Sorts the list in place; the call answers nothing.
- `sort_by(x: list, y: string) -> void` Sorts a list of maps in place by the field named `y`; the call answers nothing. Refused when an element is not a map, the field is missing on one of them, or the values are not all ints, all floats or all strings: with no closures there is no key to pass, so a named field is the whole of what a key can be.
- `starts_with(x: string, y: string) -> boolean` Whether a string starts with a prefix.
- `ends_with(x: string, y: string) -> boolean` Whether a string ends with a suffix.
- `url_encode(x: string) -> string` Percent-encodes a string for a query string: the unreserved set passes through and every other byte of the UTF-8 form becomes `%XX`, uppercase.
- `url_decode(x: string) -> string` The inverse, reading `+` as a space; a `%` without two hex digits and escapes that are not valid UTF-8 stop the program.
- `db.open(x: string) -> number` Opens a SQLite database and answers a connection. Needs `db`.
- `db.close(x: number) -> any` Closes a connection.
- `db.query(x: number, y: string, z: list) -> list` Runs a query with bound parameters and answers a list of row maps, at most 10,000.
- `db.exec(x: number, y: string, z: list) -> number` Runs a statement with bound parameters and answers the affected row count.
- `db.begin(x: number) -> any` Opens a transaction on a connection.
- `db.commit(x: number) -> any` Commits the open transaction.
- `db.rollback(x: number) -> any` Rolls the open transaction back.
- `crypto.sha256(x: string) -> string` The SHA-256 of a string, as hex.
- `crypto.hmac_sha256(x: string, y: string) -> string` The HMAC-SHA256 of a message under a key, as hex.
- `crypto.pbkdf2_sha256(x: string, y: string, z: number, w: number) -> string` PBKDF2-HMAC-SHA256 from a password, a salt, an iteration count and a key length.
- `hex.encode(x: string) -> string` The bytes of a string as hex.
- `hex.decode(x: string) -> option` Hex as a string, or `None` when it is not valid hex.
- `random.hex(x: number) -> string` Random bytes as hex: the argument is how many bytes.
- `time.now() -> number` The current time in milliseconds since the epoch.
- `time.iso(x: number, offset?: string) -> string` An ISO-8601 timestamp with milliseconds, in UTC or in the fixed offset you name (`"+02:00"`, `"-05:00"`, `"Z"`). A zone name such as `"Africa/Cairo"` is a runtime error: no zone database is bundled.
- `time.date(x: number, offset?: string) -> string` The date part, `YYYY-MM-DD`, in UTC or in that offset.
- `time.parse(x: string) -> option` A timestamp string as an option of milliseconds.
- `time.add_days(x: number, y: number) -> number` A time in milliseconds moved by a number of days.
- `time.zone(x: number, zone: string) -> string` An ISO-8601 timestamp in a named zone, at the offset that zone has at that instant. The rules come from the machine's tz database; a name it does not have is a runtime error that names the zone.
- `time.parse_zone(x: string, zone: string) -> option` A local time read in a named zone, as an option of milliseconds. `None` when that local time does not exist because the clocks went forward; a local time that happens twice resolves to the earlier instant.
- `fs.read(x: string) -> string` Reads a file as text and fails with a runtime error when it cannot. Needs `fs_read`.
- `fs.write(x: string, y: string) -> result` Writes text to a file and answers `Ok(bytes written)` or `Err(the OS message)`. Needs `fs_write`.
- `env.get(x: string) -> string` An environment variable as a string. Needs `env`.

`get` and `json_get` return an option, so they combine with `if let Some(v) =`
and with `unwrap_or(get(m, "k"), default)`. `at`, the payload of an option, and
the value bound by `if let` are `any`: wrap them in `int()`, `str()`, `float()`
or `len()` before using them as a number or a string. `is_some`, `is_none`,
`is_ok` and `is_err` take an option or a result.

## Two complete examples

Read these as files rather than as quoted blocks, so nothing is lost in
nesting:

- [brief/evens.md](brief/evens.md) prints `30`: a function, a `while` loop, an
  `if`, and integer arithmetic.
- [brief/names.md](brief/names.md) prints `ADA`, `GRACE`, `ALAN` and then
  `ada | grace | alan`: `split`, `at`, `len`, `trim`, `upper` and `join`.

## Things that trip people up

- Every statement needs its `;`. Missing one is a parse error.
- A variable must be declared with `let` or `const` before it is used.
- Types are fixed: do not assign a string to a variable declared as a number.
- `print` takes one argument and adds the newline itself.
- `len` works on strings, lists and maps; there is no `.length` property.
- A list holds `any`, so every read needs a cast before it is arithmetic or a
  string: `total = total + int(at(nums, j));`, `if (str(at(words, i)) == "cat")`.
  `at` alone gives you a value the checker will not let you add or compare.
- `for x in xs {` loops over a list; `x` is a list element, so it needs the same cast as `at`:
  `for n in nums { total = total + int(n); }`. Over a range, use `par i in A..B with total {`.
- A `fn` block defines functions; code that should run goes in `exec`.
- One statement per line, except a whole block on one line: `if (x > 0) { print("a"); }`
  parses, and so does `while (i < n) { i++; }` and `if (c) { a(); } else { b(); }`.
  Multi-line blocks keep `{` last on its line.
- A statement can span lines while a bracket is open, which is how a list, a map
  or a call is written one item per line:
  `let xs = [` then `  1,` per line, then `];`. A trailing comma before the
  closing bracket is allowed.
- The `?` operator is only valid inside a function that returns `option` or
  `result`; it unwraps or returns the `None`/`Err` early.
