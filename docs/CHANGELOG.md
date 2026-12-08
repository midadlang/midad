# Changes

midad is pre-0.1 and breaking changes are cheapest now, so they are made
deliberately and written down here rather than smoothed over. Each entry says
what changed and what to do about it.

## Unreleased

- A program calls C. A `fn` block takes `extern "C" fn add(a: number, b: number): number;`, with `as "mx_add"` when the C symbol differs from the name the program calls; the symbol in quotes is what the object file exports. The checker treats the declaration as an ordinary signature (arity and argument types) and keys the `ffi` grant by the symbol, so `ffi: ["mx_add"]` is what a program needs. What crosses: `number` as a 64-bit `long`, `float` as `double`, `boolean` as a C `int` holding 0 or 1. A `string` in the signature is refused by name (E0306) in both directions, because a midad string is a reference-counted object and there is no conversion yet; the rule that will govern a string crossing (who frees a returned `const char *`, and what happens to one passed in) is written down in `docs/NATIVE.md` before the conversion exists. The interpreter resolves a linked symbol against the process image, the C backend emits the prototype and a direct call, and Cranelift refuses the program by name and says to build with `--backend c`. Tested: `labs` and `isdigit` through the interpreter, the same program on the interpreter and the C backend compared byte for byte, the Cranelift refusal naming the declaration and the backend, the emitted prototype shapes, and the string refusal in both directions.
- Two `for` loops in one file run. Each loop is desugared into hidden names (`__for_i…`, `__for_l…`) and they were numbered by a counter that restarted in every block, so two loops in two blocks of one file were both `__for_i1` and the checker refused the second with E0203 "`__for_i1` is already declared in this scope". A legal program was refused, and two loops in a file is the most ordinary thing a program does. The name now carries the loop's byte offset, which is unique in a file. Found by the fuzz harness; pinned by two tests, one with a loop in each of two blocks and one with two loops in a single block.
- A native build refuses a program with `persist:`. The interpreter loads the `state` block from that file and writes it back after every run; nothing in the native runtime does, so a native binary built from such a program ran, printed the right output and silently lost the state (two runs both started from zero and no file was written). It is refused by name on both backends now, with a message saying to run it interpreted or drop `persist:`. Caught while measuring the render benchmark, not by a test; there is one now.
- Cranelift renders a template that branches or loops. It emitted a template from the flat plan, so a native build refused one that branches or loops by name; it now emits the template's instruction list as blocks, with the output buffer as each block's parameter (the phi a jump target needs) and a loop that keeps its list, its index and the current item in locals the way the language's own `while` does. All three paths render the same bytes, checked by `four_paths.rs` with no refusal allowed, on a loop with a nested `if`/`else`, nested loops, a loop over numbers, a raw hole in a loop and a loop over an empty list. The one native limit is the element type: a native loop variable is a string, number or float, because the native subset has no dynamic values, so a loop over a list of lists is refused by name.
- A string literal written inside a template expression builds on the C backend. It registered a template's literal text but not the string literals in its holes and conditions, so `{{ "hi" }}` or `if x == "a"` failed the build with "string literal missing from the table". Caught by a template loop over a list literal; fixed by collecting those literals too.
- The C backend renders a template that branches or loops. A native build used to refuse such a template by name; it now emits the template's instruction list as C: one buffer per call, appended to as it goes, a real `if` for a jump, a `for` over the list's items for a loop with the loop variable assigned where the body starts (the back edge jumps there), and jump targets as C labels. The interpreter and the C backend render the same bytes, checked by `four_paths.rs` on a template with a loop, a nested `if`/`else` and a second call with an empty list. Cranelift still refuses one by name, which is a refusal, not a wrong answer.
- A native build binds a template's holes by name, and now says so when the map disagrees. The interpreter reads a hole's value from the map you pass, so `html("t", {"name": other})` renders `other`; a native build reads the variable named after the hole, so it would have rendered `name`. That is a silent wrong answer, so a native build refuses a map whose key does not name the variable of the same name. A map held in a variable, which the checker cannot read, gets the same refusal rather than a guess.
- The template compiler is one instruction list now (`Lit`, `Hole`, `JumpIfFalse`, `Jump`, and a loop pair `Iter`/`Next`) that the interpreter runs, instead of a renderer that walked the nodes plus a separate flat plan built by re-rendering with marker characters. Nothing changes for a program: every template renders the same bytes, the flat plan the native backends read is that list without control flow, and `docs/SPRINTS.md` records the shape the backends will emit.
- A `before` block's state reaches a route answered by a handler. What a `before` block declares is the request's state, but a handler only receives the request, so the two could not meet: the state is now copied into `req["ctx"]` after every `before` block runs, and `ctx` exists as an empty map even with no middleware. `lib/midad-web` gains `request.ctx(req, name)`, `ctx_text` and `ctx_id` to read it.
- An HTML form can post to a route. A non-empty body was always parsed as JSON, so `<form method="post">` (which sends `application/x-www-form-urlencoded`) answered 400 "invalid JSON body" and forms needed JavaScript in front of them. A urlencoded body is now parsed into the same `req["body"]` map JSON bodies produce, so `request.text(req, "title")` reads either, and a body of another type is refused with a message naming the two types the server reads. `lib/midad-web` gains `request.query(req, name)` for query-string values.
- `html:NAME` templates take `for name in list`: a line `for x in items` with its children indented under it, rendered once per element, with `if`/`else` nesting inside it and loops nesting inside elements, because indentation is the nesting. The variable is bound for the body only (a hole after the loop is an unknown name, E0241) and it is `any`, the same as `for x in xs` in the language. The iterable must be a list: a number is refused at render time with a message naming what it got. Like `if`, a loop is interpreter-only for now: the C and Cranelift backends render a template from a flat plan of text and hole positions, so a native build refuses a template that branches or loops rather than rendering something else.
- `html:NAME` templates take `if`/`else`: a line `if cond` with its children indented under it, and an optional sibling `else` at the same indentation. Only a boolean is a condition; anything else is refused with a message showing the shape to write (`if x > 1`, not `if x`). Both branches are type-checked, not only the one that runs. The interpreter renders it; a native build refuses a template that branches, because the plan the C and Cranelift backends render from is still a flat sequence and cannot express a branch yet.
- `midad run <file.md> --watch` re-runs the program when a `.md` file next to it (or `midad.toml`) changes. The program runs as a child process, so a program that exits or serves HTTP does not take the watcher with it, and a broken program keeps the watcher alive: the error is printed and the next edit re-runs it.
- `midad fmt` takes a directory now: `midad fmt .` formats every `.md` file under it (the entry file, its imports, vendored libraries), skips `.git`, `target` and `node_modules`, and prints how many of how many changed. `--check` reports each file that would change and exits 1; `--stdout` stays one file. Formatting one file is unchanged.
- A statement no longer ends at the end of its line: while a `(`, `[` or `{` is still open, the next line continues it. So a list, a map or an argument list can be written one item per line, and a trailing comma before the closing bracket is allowed. `let xs = [` … `];` used to be three parse errors; an unclosed bracket now says which bracket is open and what closes it (E0101) instead of "unexpected end of expression".
- `if (c) { a(); } else { b(); }` on one line runs the else branch. It used to run the then-branch and then fail on the `else`; `else if (…) { … }` chains work the same way. A one-line `while` is unchanged.
- `midad fmt` keeps a list, map or call written across lines where it was, indented one level deeper than the statement, and puts the closing bracket back at the statement's level. It used to pull every continuation line back to the left margin.
- `midad-web` `validate.check_int` accepted no JSON integer: it compared `type_of(x)` with `"number"`, a name `type_of` never returns (it says `"int"` or `"float"`). It now checks `"int"`, so a JSON `3` passes and `3.5` is rejected as not a whole number. `type_of` keeps naming the two kinds apart; `number` stays the annotation word for the integer type. Fixed in the library and in both example apps' copies.
- The `ffi_calls_libm` test named Linux shared objects only; it now picks `libSystem.B.dylib` on macOS, so the foreign-call path is tested there too. Not run on a Mac from here.
- The editor's list is the command's list, and a test says so. `midad-lsp` already published what `midad check` prints, because both make the same three checker calls; nothing failed when the two drifted, so a diagnostic could reach the command and not the editor and nobody would know until someone typed the program. `crates/midad-lsp/tests/parity.rs` now starts the server the way an editor does and compares its diagnostics with `midad check --json` for every program the repository ships: 90 files under `eval/`, `examples/` and `lib/`, compared on code, severity, range and message. The `extern "C"` declarations the language's own error tests use are in it too, written out as files and compared both ways, so a string crossing into C or back out of it reaches the editor with the refusal the command prints. A diagnostic added to the checker needs no second implementation to reach the editor; the test is what catches it if it reaches only one of the two.
- `ends_with(s, suffix)` and `lines(s)` join `starts_with` and `split`. `ends_with` is the suffix test a program had to write as `substr(s, len(s) - len(suffix)) == suffix`, which is wrong when the suffix is longer than the string unless the guard is remembered. `lines` is `split(s, "\n")` without its two traps: it takes the `\r` off a CRLF line and drops the empty last line a trailing newline leaves, and nothing else, so `"a\n\nb"` still answers three lines because an empty line in the middle of a file is a line. Both run on the interpreter, the C backend and Cranelift.
- `at_or(xs, i, d)` answers the element at `i`, or `d` when the index is outside the list. `at` answers an option and the checker refuses a program that uses it as a value, so "this element or a default" had no form; `at` is unchanged and the default can be any type. `sort_by(xs, "field")` sorts a list of maps in place by one named field, and refuses, naming the call and the field, when an element is not a map, the field is missing on one of them, or the values are not all ints, all floats or all strings. A named field is the whole of what a key can be until the language has closures. `at_or` runs on all three paths; `sort_by` is interpreter-only and refused by name on a native build for the same reason `sort` is, a native list holding one kind of element.
- `url_encode` and `url_decode` build and read a query string. Encoding passes the unreserved set through and turns every other byte of the UTF-8 form into `%XX`, uppercase, so `"/food?q=" + url_encode(term)` means what it says even when the term has a space, an `&` or an `=`. Decoding reads `+` as a space and `%2B` back to a plus, so the round trip holds for every string, and it stops the program rather than answering something else on a `%` without two hex digits after it or on a run of escapes that is not valid UTF-8. Both run on all three paths.
- A list element on the left of `+` keeps the other side's type. `at(xs, 0) + "v"` was refused by the C backend, which declared the result as a boxed value while the lowering emitted a string, so a program that ran interpreted and on Cranelift would not build with `--backend c`. The declared type now says what is emitted: a non-dynamic side wins, and two dynamic sides are numbers. This does not make `+` on two dynamic values type-safe; a genuinely mixed `+` is still a runtime error rather than a build error.
- A served program can say how long one request may take. The 2000 ms and 50,000,000-step budget for a handler was fixed inside the compiler, so a handler that legitimately needs longer could not get it. It is one process-wide value now, set with `--request-budget <ms>` or `[serve] request_budget_ms` in `midad.toml`, on both the interpreted and the compiled path. The default does not move, and raising it is a decision a person makes on purpose: a single-threaded server that spends more than two seconds in one handler usually has a bug in that handler.
- `midad build .` writes the binary beside the project instead of failing. The default output name was the input path with `.md` trimmed, so a directory argument became a file named `.` and the linker refused it with `cannot open output file .: Is a directory`, in every project directory, for the command each project's own README gives. The name now comes from `[project] name` in `midad.toml`, or from the entry file's stem when the manifest names no project, and the binary is written inside the directory. An explicit `-o` still wins and a file argument behaves as it did.

- `db.*` works in a Cranelift build (`midad build --native-all --backend
  cranelift`) for everything but `db.query`: `db.open`, `db.exec`, `db.close`,
  `db.begin`, `db.commit` and `db.rollback` now call SQLite through the runtime
  archive, which loads the same fifteen `sqlite3_*` symbols with `dlopen` and
  reports the interpreter's own sentences. A transaction therefore runs compiled:
  `begin immediate`, `commit` and `rollback`, with SQLite's errors under the
  call's name. `db.query` still refuses by name, because it answers a list of
  maps whose values are typed per column and the typed native subset has no
  dynamic value for one; typed collections are what unblocks it, and until then
  a program that reads rows back runs interpreted or on the C backend. A
  parameter list written out at the call binds each value as its own type, so an
  insert with a number and a string in one statement works, while a list held in
  a variable stays one element type the way every native list does. What to do:
  nothing, unless a program relied on the old refusal to keep it off Cranelift.
  `crates/midad-native/tests/four_paths.rs` runs a transaction, a mixed-type
  parameter list and a misused transaction through all three backends and
  compares the output; `docs/DATABASE.md` and `docs/BUILTIN-SUPPORT.md` say what
  each backend answers.
- A project can build C and C++ sources and link them into the program. `[native]` in `midad.toml` lists `sources`, `include`, `libs`, `cflags`, `cxxflags` and `ldflags`: the `.c` files are compiled with `cc`, the `.cc`/`.cpp`/`.cxx`/`.c++` files with `c++`, and the objects are linked into the executable a native build produces, so an `extern "C" fn` declaration resolves. `midad run` builds the same objects into a shared object and loads it, so the interpreted path finds the project's own symbol too. A C++ definition has to be `extern "C"`; one that is not fails at link naming the file and line that defines it, and a declared symbol nothing defines names the `.md` file that declared it. A machine with no compiler is told which package to install. What to do: nothing for a project with no `[native]` section, which builds exactly as before. [What changed](https://midad.dev/changelog/ffi-builds-c-and-cpp/)

- `time.iso(ms, offset)` and `time.date(ms, offset)` take an optional fixed
  offset, written `"+02:00"`, `"-05:00"` or `"Z"` (and `"UTC"` for zero), so a
  page can render a local time without doing the arithmetic itself. Zero still
  prints `Z`, so every existing call answers the same string it did before.
  Anything else is refused at runtime with the text that was passed: a zone name
  such as `"Africa/Cairo"` needs rules this build does not carry, and a guessed
  offset is wrong for half the year. An offset beyond 14 hours is refused too,
  because no place is. Nothing changes on the native backends, which still
  refuse `time.*` by name. The carrier decision for real zones is in
  docs/TIME.md.

- `time.zone(ms, name)` renders an instant in a named zone and
  `time.parse_zone(text, name)` reads a local time in one, both from the
  machine's IANA time zone database (the TZif files under
  `/usr/share/zoneinfo`, or `TZDIR`), parsed in `midad-core` with no new
  dependency and no bundled data. A local time that does not exist because the
  clocks went forward is `None`; one that happens twice resolves to the earlier
  instant. A name the database does not have is a runtime error that names the
  zone, and a machine with no database refuses every zone the same way rather
  than falling back to UTC. The interpreter answers both; the native backends
  still refuse `time.*` by name. See docs/TIME.md.

## 0.1.1 - 2026-12-04

### Breaking changes (read before upgrading from 0.1.0)

1. **`/` is real division.** `7 / 2` is now 3.5, not 3, on every path. Integer
   division is `idiv(a, b)`, which floors (`idiv(-7, 2)` is -4). `midad check`
   warns W008 at every `/` between two numbers. `x /= 2` on a `number` variable is
   now a type error. Details: "`/` is real division" below.
2. **Integer overflow is refused on the Cranelift backend.** It used to wrap
   silently (`9223372036854775807 + 1` printed a negative number). It now stops
   with `integer overflow`, like the interpreter and the C backend. A tight
   arithmetic loop is slower for it (a 300-million-iteration add, multiply and
   remainder loop went from 217 ms to 327 ms; `heavy` +4%, measured in
   BENCHMARKS.md).
3. **Runtime errors have one format.** Compiled programs (C and Cranelift) now
   print one line, `midad runtime error: <message>`, and exit with status 1. The C
   backend used `mdx: <message>` and status 70, and Cranelift could abort with a
   signal. The interpreter keeps its source-located `R0001` diagnostic and exit 1.
   Anything that matched the old text or the status 70 must change.
4. **Mixing a number and a float is a compile error (E0230)**, as it was, and now
   says how to convert: `float(a) == b`. Nothing changed in behaviour; it is
   listed so no one expects an implicit conversion.
5. **Exponent literals (`1e21`) are refused** with a clear message. They never
   parsed; only the message changed.

Also new: functions as arguments (`fn` parameters), `for x in xs`, and clearer
diagnostics for `?:`, `for x of`, `for (x in)`, `for i in 0..3`. Fixed: the four
execution paths disagreed on overflow, string order, float text, float negation,
`chars` and `unwrap_or` on an error in the C backend, and `int()` of a huge float
crashed Cranelift binaries.

### Fixed: the four execution paths disagreed

A differential pass over arithmetic and printing found these; each now has a
test that runs the same program on the interpreter, Cranelift and C and
requires the same answer, or a refusal on all three.

- Cranelift wrapped on integer overflow (`9223372036854775807 + 1` printed
  `-9223372036854775808`) where the interpreter and C refused. It now refuses on
  `+`, `-`, `*`, unary `-`, and the smallest number divided by -1.
- The C backend compared strings wrongly (`"a" < "b"` was false). It now
  compares in byte order, like the interpreter.
- The C backend printed floats with 17 digits (`1 / 3` as
  `0.33333333333333331`). It now prints the shortest text that reads back as the
  same number, like the interpreter. The same applies to `midad build --native FN`.
- The C backend returned 0 for the smallest number `%` -1; it refuses with
  `integer overflow`, like the interpreter.
- The bytecode VM could not negate a float: `-3.9` stopped with "operator cannot
  combine int and float" while both native backends printed it.

Cost, measured: the Cranelift overflow checks slow a tight add, multiply and
remainder loop by about 50% (217 ms to 327 ms, median of 7 interleaved runs of
300 million iterations, one box). Cranelift numbers in BENCHMARKS.md were taken
before the checks and are not re-measured.

### Fixed in the C backend (found by the list, map, option and result diff cases)

`chars(s)` generated a call to a function that did not exist, so any program using it failed at link time; it now splits by Unicode character like the interpreter. `unwrap_or(Err(..), d)` returned `0` or an empty value instead of `d` on a string, number or float default; it now returns `d`. Both are covered by `four_paths.rs`. Backends may still decline a program at build time as unsupported (for example Cranelift for map `len`); the new tests allow that refusal but fail on a build that errors any other way.

### One runtime-error scheme on every path

A refused operation now looks the same on the interpreter, the C backend and Cranelift: the message core is identical (`integer overflow`, `division by zero`, `` `int`: not an integer ``, `` `int`: out of range ``, ...), native binaries print one line `midad runtime error: <message>` and exit with status 1 (the C backend used `mdx: ...` and 70; Cranelift aborted with a signal on some traps). The interpreter keeps its source-located diagnostic (R0001) and exit 1. `int()` of an out-of-range float crashed Cranelift binaries with SIGILL; it now refuses. `four_paths.rs` asserts the status, the line shape and the message on all three.

### Mixing number and float

`1 == 1.0`, `1 + 1.0` and `1 < 1.0` stay compile errors (E0230) on every path: midad has no implicit number-to-float conversion, and a silent one would be a rule to learn. The error now says to convert one side, for example `float(a) == b`.

### Better diagnostics for constructs midad does not have

Exponent literals such as `1e21` now say exponent notation is not supported and to write the number out; before, the error was a vague "expected `)`".

`c ? a : b` now says midad has no `?:` and shows the `if` form. `for x of xs`,
`for (x in xs)`, `for i in 0..3` and `for x in 3` each name what to write. One
bad line no longer produces a second, unrelated error: a failed `let` does not
turn every later use into "unknown variable", a value that fails to type-check
still binds its name, and a bad statement in `exec` no longer also reports "no
entry point".

### Functions as arguments

A parameter typed `fn` takes the name of a function: `twice(double, 3)`. There
are no closures and no function values. Each distinct function passed gets one
ordinary, separately type-checked copy of the callee before checking, so all
four execution paths run plain code and agree. Permissions stay static. Not
supported: storing, returning, `let`-binding or computing a function name, and
captured variables. New codes E0341 to E0346 and warning W009 (a function with a
`fn` parameter that is never called is not checked). Example:
`examples/function_refs.md`. Nothing that ran before changes: `fn` was not a
valid type name.

### Breaking: `/` is real division, and `idiv(a, b)` is integer division

`7 / 2` used to print 3. It prints 3.5 now, on every path. Integer division is
`idiv(a, b)`, which floors rather than truncating: `idiv(-7, 2)` is -4 and
`idiv(7, -2)` is -4, the same answers Python gives. A zero denominator is still
`division by zero`, and the one pair that cannot be divided, `idiv` of the
smallest number by -1, is `integer overflow`.

What to do: a `/` that meant an integer quotient becomes `idiv(a, b)`. A `/`
that wanted a real quotient keeps `/`, and its result is a `float`. `midad check`
warns `W008` at every `/` with two number operands, because that is exactly
where the old meaning was. `x /= 2` means `x = x / 2`, so on a `number` variable
it is now a type error rather than a silent integer divide.

Two examples changed with it: `examples/links-app/lib/store.md` (base32 decode,
which wanted integers) and `examples/inventory/report.md` (tax in whole units).

This also fixes a command bug found on the way: `midad run` and `midad build`
refused to run whenever any diagnostic existed, warnings included, so the
snake_case lints could stop a program from running. Warnings are advice now, and
only errors stop a run or a build.

### Added: `for x in xs`

A list is now walked without an index:

    let total = 0;
    for n in nums {
      total = total + int(n);
    }

`x` is one element of the list, so it is a list element like `at(nums, i)` and
needs the same cast before arithmetic or comparison. The loop is spelled out at
parse time as a `while` over a hidden index with `at`, which is why `break` and
`continue` work in it, why it runs on the interpreter, the bytecode VM, the C
backend and Cranelift, and why the index is advanced at the top of the body:
`continue` cannot skip it and spin forever. The list expression is evaluated
once, not once per iteration.

Nothing that parsed before parses differently.

## 0.1.0 - 2026-12-04

### Fixed: a `while` loop whose bound was not a literal ran zero times

A top-level loop like

    let n = 3;
    let i = 0;
    while (i < n) {
      i = i + 1;
    }
    print(str(i));      // printed 0

printed `0` and exited with status 0. No diagnostic, no error, just a wrong
answer. The compiled path (`crates/midad-core/src/vm.rs`) recorded the jump
slot before emitting the loop condition, so patching the jump overwrote the
condition's first instruction. The loop then tested a value that was never
pushed, the value stack was empty, and the executor's `unwrap_or(false)` read
that emptiness as "condition is false" and left the loop.

What was affected: any `while` in a block the bytecode compiler accepted whose
condition was not `variable <op> literal`. `while (i < 3)` worked because it
takes the fused compare, and `while (i < len(xs))` worked because a call made
the block fall back to the tree walker. Loops inside functions were unaffected
for the same reason: a `return` made the compiler decline the block. That is
why the benchmark suite, which loops inside functions over literal bounds, never
saw it.

What to do: nothing, if you are on this commit or later. If you are on an
earlier one, upgrade; do not paper over it by rewriting the bound as a literal.

Two changes: the jump slot is now taken after the condition is emitted, and the
compiled path refuses an empty value stack with an internal error instead of
inventing `false`, because an invented value is what made a compiler bug look
like an answer. Six tests in `crates/midad-core/tests/runtime.rs` pin the bound
shapes (literal, variable, `const`, call, float, `<=`, `!=`, decrementing,
nested, and the same loop inside a function), plus the sibling conditions that
share the code path (`if`, `&&`, `||`).

### `get(map, key)` on a missing key returns `None`

`get` returned a null value for a key that was not there. It now returns an
empty option, which is what `docs/LLM-BRIEF.md` documented and what the C
backend already did, so the interpreter was the odd one out.

Why it matters: the obvious way to read an optional field failed.

    unwrap_or(get(get(req, "headers"), "x-user"), "anonymous")

gave null instead of `"anonymous"`, and the next `+` on it failed with
`operator cannot combine string and null`.

What to do:

- Reading a key you know is there needs no change: `get` still returns the value
  itself, not `Some(value)`.
- Reading a key that may be absent: `unwrap_or(get(m, "k"), default)`,
  `is_none(get(m, "k"))`, or `if let Some(v) = ...`.
- `is_null(get(m, "k"))` no longer holds; `is_null` still exists for the
  runtime's internal missing-value cases.

`unwrap_or`'s own semantics are unchanged: it replaces an empty option, not a
null.

### `html("NAME", {"k": v})` binds a template's holes

A template used to render in the caller's scope, so it could only be used where
its data happened to be named the same. The second argument binds names for the
holes, and the checker binds the map's literal keys so a misspelled hole is
`E0241` at check time. Old calls without a map still work.

### `before` blocks: middleware and per-request state

A `before` block runs on every matched request, in the same scope its route then
runs in, so what it declares is the request's state and a `return respond(...)`
in it answers the request. A `before` block in an imported file is refused
(`E0319`); a `before` block with no routes is `E0255`.

### A route can mount a handler: `route:GET /items api.list`

A library could not offer a route, because routes belong to the file that serves
them. It still does not decide what is served, but it can supply the code: the
fence names a function, the body is empty, and the function takes one `map` and
returns a `map`. `E0257` if the signature is wrong, `E0256` if there is no such
function, `E0173` if a route has both a handler and a body. A `before` block
still runs first.

### Imports carry namespaces

An imported file's declarations are reached through its `module:` name
(`money.total(...)`, `store.count`, `html("view.page")`), or an `as` alias. A
bare name that two files declare is an error, not a silent choice.

### The name

First version with a name. Before this the language was called `mdx`; the
frontmatter key `mdx: "0.1"` is still accepted.
