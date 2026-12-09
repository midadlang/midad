# What does not work yet, for a bigger project

A plain list, so you find the wall before you hit it. Nothing here is a plan;
[RESOURCES.md](RESOURCES.md) and [../SPEC.md](../SPEC.md) hold the intentions.

## Structure

- **Imports exist, a package manager does not.** `imports:` in the frontmatter
  joins files into one program and each file's declarations are reached through
  its `module:` name (or an `as` alias). A dependency is a directory of `.md`
  files copied in with `midad vendor`; it is recorded in `midad.lock` with its
  source, version, commit and the sha256 of every file, `midad vendor --update`
  refreshes it from that source, and `midad check` refuses a copy that no longer
  matches the lockfile ([DEPENDENCIES.md](DEPENDENCIES.md)). What is still
  missing is everything above that: no registry, no publishing, no package
  names, no version resolution, no transitive graph. An import may name any
  `.md` file, including one
  outside the project directory: that file loads and `W007` warns, and the entry
  file's `permissions:` is still the only grant, so neither the imported file's
  own grants nor where it sits on disk gives it anything the entry did not
  already have.
- **No types of your own.** No structs, records, enums or classes. A map with
  string keys is the only record.
- **No generics, no closures, no function values.** A function name can be an
  argument for a `fn` parameter and nothing else. See "Functions are arguments,
  not values" below.
- **Tests are blocks, not a framework, and there is no debugger.** A `test:NAME`
  block and `midad test` run `assert`/`assert_eq` next to the code they are
  about; what is missing is a type-check of the body, setup and teardown, a
  filter and a parallel run. `midad check`, `midad fmt` and running the program
  are the rest of the tooling.

## Types

- **Lists and maps are untyped.** `at(list, i)` returns `any`, so every read
  needs `int(...)` or `str(...)` before it is arithmetic or a comparison. This
  is the most common friction in practice; see [LLM-EVAL.md](LLM-EVAL.md).
- **Numbers are `number` (i64) and `float` (f64)** and nothing else. No decimal,
  no big integers, no unsigned.
- **`option` and `result` carry no payload type.** `number?` parses as sugar for
  `option`; the payload is checked when used, not when declared.
- **Map key order is byte order of the key, not insertion order.** `keys()` returns
  sorted keys in the interpreter and in the C backend (pinned by `keys-sorted` in
  `four_paths.rs`, with mixed case and a prefix key). Iteration over a map is not
  separately pinned: use `keys()` when order matters.
- **No string formatting control.** `print` adds the newline; there is no
  padding, precision or alignment.

## Backends

The C backend (`midad build --native-all`, the default when `cc` exists) covers a
subset and refuses the rest by name rather than miscompiling it:

- the `native:NAME` bridge, which the interpreter loads with `dlopen` and a
  compiled binary has no way to load at run time. C and C++ through an
  `extern "C" fn` declaration and `[native]` in `midad.toml` are a different
  thing and do build on the C backend (see [FFI.md](FFI.md)); Cranelift refuses
  them by name and points at `--backend c`
- a route written with an inline body (a route answered by a named handler does
  compile; see "A native build cannot serve HTTP" below)
- `read_file` and the other blocking builtins
- `eval_source`
- assigning a different type to an existing variable
- a local variable whose name is a C keyword (`short`, `int`, `free`, ...)

A `state` block is a file-scope cell in a C build, and an `ai:intent` call
lowers to the intent's own `fallback` value, because a native binary has no
model to call; an intent with no fallback is refused by name. A function named
`main` is emitted as `mxf_main` rather than refused, and the binary runs the
`exec` block and then the entry function (`entry:` or `main`), like the
interpreter.

`db.*` is not on that list: the C backend covers all of it, and a Cranelift
build covers all of it except `db.query`, each loading the system's SQLite at
run time. `db.query` refuses by name there, because it answers a list of maps
whose values are typed per column and the typed subset has no dynamic value for
one.

- **A map of strings runs on all three paths.** A map literal whose values are
  strings builds under Cranelift as well as under the C backend and the
  interpreter, and `get`, `has`, `len`, `keys`, `put` and `del` print the same
  text on all three. `get` answers an option, including for a key that is not
  there, which answers `none` rather than trapping. `put` and `del` answer a new
  map and leave the one they were given alone on every path; the bare statement
  form is refused by the checker (E0261), because the map it answers would be
  thrown away (#39).
Anything on that list runs in the interpreter and needs `--backend cranelift`
or plain `midad run`. Cranelift in turn refuses `par` ("`par` is only supported
by the C backend"); it builds `state` blocks and an `ai:intent` that has a
`fallback:`, which earlier revisions of this page said it did not. Its builtin
coverage is measured in [BUILTIN-SUPPORT.md](BUILTIN-SUPPORT.md), one row per
builtin and one column per backend; the counts live there and are not repeated
here.

## Concurrency

- **`par` is the only parallel construct.** No threads you can create, no
  channels, no atomics, no locks, no `async`/`await` in the language.
- **The interpreter runs `par` serially.** Same answer, no speedup.
- **The HTTP server runs one interpreter instance per core** (override with
  `MIDAD_WORKERS`, 1 turns the pool off), each behind its own mutex, so a
  CPU-bound route holds one instance and the others keep answering. A request
  that finds every instance busy gets 503. A program with a `state:` block, or
  one served by native handlers, runs a single instance. See
  [READINESS.md](READINESS.md) for what several workers do to a program that
  writes a shared document.
- **No speedup has been measured on more than one core.** On one vCPU the `par`
  form costs 33% more than the serial loop; the cause is an open question in
  [../BENCHMARKS.md](../BENCHMARKS.md).

## Memory

- **The native C runtime counts references and frees what it made.** Every
  string, list, map and option payload carries a count; a variable, list slot,
  map slot or state cell that keeps one takes its own reference, and gives it
  back when it is overwritten or when its scope ends. A statement that allocates
  gives its temporaries back when it ends. Measured on the template workload,
  peak RSS is 1.6 MB at 100,000 renders, the same at 200,000 and at 400,000, with
  the runtime's own counter at zero live objects on exit. The allocating runtime
  that came before was 16.7 MB, 32.0 MB and 62.6 MB on the same three counts
  ([../BENCHMARKS.md](../BENCHMARKS.md) has the table).
- **The Cranelift whole-program backend frees what a loop body allocates, since
  0.2.5.** The allocating loop in `bench/memory/loop.md` runs two hundred million
  iterations in 31.9 s with its resident set flat at 2032 kB, and the same three
  constructs measured at two iteration counts show no growth. On 0.2.4 the same
  program leaked 672 bytes an iteration and the kernel killed it at about 2.8
  million iterations on a 2 GB machine: a block exit jumped past the release of
  what the block had built, and the runtime's builders left a reference on every
  container they pushed to. Both bugs, the before tables and the after numbers
  are in [MEMORY.md](MEMORY.md), and
  `crates/midad-cli/tests/memory_loop.rs` fails the build if either comes back.
- **A native server keeps the memory its largest request took.** A compiled route
  handler allocates from a per-call arena that is reset, not freed, so a request
  that builds tens of megabytes leaves the process that much heavier for as long
  as it runs: 6.6 MB before one such request, 77.5 MB after it, and 20,000 small
  requests later still 77.7 MB. The memory is reused, not returned
  ([MEMORY.md](MEMORY.md)).
- **A value the program keeps still holds memory**, which is the point: a list of
  200,000 renders costs what a list of 200,000 strings costs.
- **The interpreter caps what one operation can build, not the whole heap.** A
  string may not pass 64 MiB (`a + b`, and `replace` when it would), and a list
  built with `push` may not pass 4,194,304 elements; either is a runtime error
  the program sees, not a process killed by the OS. Before this, forty
  `s = s + s` steps ran out of memory. This is a per-operation cap, not a
  budget: many values under the cap still add up. A single file read or write is
  capped at 16 MiB, the same ceiling `http_get` puts on a body, checked before
  the read and again on what came back; over the cap is a named runtime error, so
  a route that reads a path it did not choose cannot take the process down. The C
  backend and Cranelift apply the same caps to `+`, `push` and `replace` (same
  error text, pinned by `string-cap`, `list-cap` and `replace` in
  `four_paths.rs`), and a native `read_file` over the cap traps with the same
  message. Not measured: what the extra compare costs on a hot append loop.
- **No whole-heap budget**, so there is no bounded-memory mode.
- **Source nesting is capped.** An expression nested more than 256 levels (each
  parenthesis or list costs about two) and blocks nested more than 64 deep are a
  diagnostic (`E0100`, `E0102`). Before this a few thousand `(` overflowed the
  stack and aborted the process. A long flat chain counts one level per
  operator, so `1 + 1 + ...` past 256 terms is the same diagnostic: it never
  nests, but it is a tree that deep, and the checker and the interpreter walk
  that tree by recursion. An `html:NAME` template nests at most 64 levels,
  because indentation is the nesting and the template compiler recurses once per
  level: deeper is a diagnostic (`E0253`), where before about 1,644 levels
  overflowed an 8 MiB stack and aborted the process in the parse stage.

## Network

- **`http_get` refuses private and local addresses.** The `net` grant names a
  host as text; the address it resolves to is checked too, and loopback,
  private, link-local (including `169.254.169.254`), carrier-grade NAT,
  multicast and reserved ranges are refused, for IPv4, IPv6 and v4-mapped IPv6.
  `"*"` never allows one. A program that needs a local service names it in
  `net` as an IP literal or `localhost` (`"http://127.0.0.1:8080"`). The checked
  address is pinned for the request, so DNS cannot answer differently between
  the check and the connection.
- **`http_get` is an in-process client** (`ureq` with rustls). There is no `curl`
  to install, proxy environment variables and `~/.curlrc` are not read, and the
  checked address is pinned through the client's resolver. Redirects are followed
  by hand (3 hops, absolute or root-relative `location` only), each hop checked
  against `net`. A body over 16 MiB, a 4xx/5xx, or any failure answers `None`.
  The user agent is `midad`. Cost, measured: the release binary grew from
  9,429,984 to 11,612,536 bytes (+23%) and Cargo.lock from 152 to 177 packages.
  The hostname pin has no offline test (it needs a name that resolves to a local
  address); the literal, redirect, status and refusal paths are tested against a
  local server in `tests/http_client.rs`.
- **The native runtime's `http_get` is the interpreter's client, with a stricter
  address rule.** `crates/midad-net` holds the one client: in-process (`ureq` with
  rustls), so a host needs nothing installed, and the proxy environment and
  `~/.curlrc` are never read. It refuses any URL whose host resolves to a
  non-public address, with no exception list: a native program has no permission
  table (see below), so it cannot tell a host the program named from one it did
  not, and it refuses every private address even when the interpreter would allow
  a granted one. The checked address is pinned through the client's resolver, so a
  second DNS answer cannot swap it. A redirect is not followed, because a hop
  cannot be re-checked without a permission table; the interpreter follows up to
  three, each one re-checked. Cost, measured on one stripped static binary: a
  program that never calls `http_get` is 900,472 bytes, the same program with one
  `http_get` call is 5,071,056 bytes, so the client costs about 4.2 MB and only a
  program that fetches pays it. Test:
  `a_compiled_binary_refuses_a_private_address` in `four_paths.rs`.

## Uploads

- **A file part's bytes cannot be a string.** A multipart body's text fields
  land in the body map exactly as a urlencoded form's do, but a file part lands
  as `{filename, content_type, size, part}`, where `part` is a handle. `upload(part, path)`
  is the only way to the bytes, and it writes them under the program's
  `fs_write` grant through the same check `fs.write` uses.
- **A handle lives only inside its request.** The server stores a request's
  parts under an epoch it allocates and drops when the response is built, and
  taking a part removes it, so a handle that a client keeps and sends again
  names nothing rather than the next request's bytes.
- **The caps are the body's and the file's.** A body over 1 MiB is a 413 before
  a program sees it, and `upload` refuses a part over 16 MiB, the same ceiling
  `write_file` has. There is no streaming: the whole body is read before the
  route runs, so a 1 MiB upload is the largest a request can carry.
- **The C backend and Cranelift refuse `upload` by name**, as they refuse the
  other builtins that need the interpreter's capability checks. `docs/BUILTIN-SUPPORT.md`
  carries the measured row.

## Request parsing

- A query string over 8,192 bytes, more than 128 fields (1,024 in a form body),
  a field name over 256 bytes or a query value over 4,096 bytes is a 400. A `%`
  not followed by two hex digits, or escapes that decode to non-UTF-8, is a 400
  (it used to stay literal). A repeated name keeps the last value.
- `HEAD` runs the matching `GET` route and sends no body. A program cannot
  declare a `HEAD` route: the five methods a route may name are GET, POST, PUT,
  PATCH and DELETE, and `route:HEAD` is `E0170`. Header size and count are
  hyper's defaults.

## Static files and caching

`static:` serves a file with its content type and no cache header: no
`Cache-Control`, no `ETag`, no `Last-Modified`. That is the decision for 1.0,
not a gap. A language whose promise is that a grant is checked before a file is
touched should not quietly serve a cached copy the program did not ask for, and
`midad run` is the same command in development and in production, so a
`max-age` would make an edit invisible for as long as it was set. A program that
wants caching answers the file from a route and sets the header itself, and a
program that serves fingerprinted filenames is doing the same thing by hand.
`serve_form.rs` pins it: a served file carries `X-Content-Type-Options: nosniff`
and no cache header.

## Native builds and `persist:`

A native build refuses a program with `persist:` by name. The interpreter loads
the `state` block from that file at startup and writes it back after every run;
nothing in the native runtime does, so a binary built from such a program used to
run, print the right output and silently lose the state (two runs of the same
binary both started from zero, and no file was written). Until the native runtime
persists, the refusal is the honest answer.

## `persist:` and the file grants

The persisted file is decided on real paths the way `fs_read` and `fs_write` are.
The frontmatter path must be covered by both grants (E0304), and at run time the
slot decides: a symlink standing at the persisted name is refused on load instead
of read, so the state cannot come from a file the grant never named. `persist()`
writes `<path>.tmp` and renames it over the target; that temporary name is not
the one the grant covers, so a symlink standing there is refused as well, and the
write cannot be carried outside the grant. Corpus case
`28_persist_symlink_read` is the regression test for the load side.

## HTML templates

`html:NAME` blocks are Pug-style: indentation is the nesting, `{{ expr }}`
inserts a value with HTML escaping on, `{{! expr }}` inserts it raw, and
`html("NAME")` renders the template to a string, and `html("NAME", {"k": v})`
binds those names for the holes, so a template can be called from anywhere
instead of only where its data happens to be in scope. What they do not have:

- **No typed parameters.** The second argument is a map of values, so every
  bound hole is typed `any` inside the template: a hole that expects a list and
  gets a number fails at render time, not at check time. A misspelled hole name
  is still a static error (`E0241`) when the map is written out at the call,
  because its literal keys are bound for the hole check. Pass a map held in a
  variable and the holes go unchecked entirely.

- **Every backend renders a template that branches or loops.** The interpreter
  runs the template's instruction list, the C backend emits that list as C (one
  buffer, a real `if`, a `for` over the list's items), and the Cranelift backend
  emits it as blocks with the output buffer as each block's parameter.
  `four_paths.rs` checks that the three render the same bytes for a template
  with a loop, nested loops, a nested `if`/`else`, a raw hole in a loop and a
  loop over an empty list. One native limit: a loop variable is a string,
  number or float, because the native subset has no dynamic values, so a loop
  over a list of lists is refused by name on a native build.
- **A native build binds a template's holes by name.** The interpreter reads a
  hole's value from the map you pass, so `html("t", {"name": other})` renders
  `other`. A native build reads it from the variable named after the hole, so on
  a native build the map must map each key to the variable of that name;
  `html("t", {"name": other})` is refused by name there instead of silently
  rendering `name`.
- **No partials, includes or layout inheritance.** One template cannot use
  another; `html("NAME")` is the only way in and only from program code.
- **No filters or pipes.** `{{ ... }}` holds the language's own expression
  syntax and nothing else.
- **No unescaped-by-default mode.** `{{ expr }}` escapes `& < > " '`. Markup
  you built yourself goes in through `{{! expr }}`.
- **No whitespace control.** Text is emitted exactly as written: no trimming and
  no pretty-printing, so nested elements come out on one line.
- **Rendering is shared, not reimplemented.** A template compiles to one
  instruction list (`html::program`), which the interpreter runs and the C
  backend emits; the flat plan is that list without control flow. A template
  produces the same bytes on every path. `examples/html_page.md` is checked for
  exactly that by `bench/examples_parity.py`, and `four_paths.rs` for a template
  that branches and loops.
- **Sibling lines must share one indentation.** A dedent that lands between two
  levels is an error (`E0253`), not something to guess at.

## Runtime behaviour

- **A runtime error aborts the program** with a span, not a resumable error.
  `result` is a value you build yourself; nothing in the runtime produces one
  except your own code.
- **`midad run` stops a program that is not a server after 120 seconds**, and
  after 10 billion steps if the clock check cannot reach them first: an `exec`
  block with an infinite loop ends with `R0001: time budget exhausted`, naming
  the limit and the way past it. `--no-limit` removes both, which is what the
  bench harness passes because there the run time is the measurement. A program
  that serves is exempt - routes or a granted `listen` address mean it is meant
  to keep running - and an HTTP request keeps its own smaller budget: 50M steps
  and 2 seconds, which a program that needs longer raises for the whole process
  (see the next bullet). `MIDAD_RUN_BUDGET_MS` sets the deadline in milliseconds.
- **A native program has no step budget and no deadline.** `midad build
  --native-all` produces a program that runs until it returns or the operating
  system stops it.
- **A program that needs longer than two seconds per request says so at
  startup.** `--request-budget <ms>`, or `request_budget_ms` under `[serve]` in
  `midad.toml` (the flag wins when both are there), raises the wall clock and the
  step allowance with it at 25,000 steps per millisecond: the default pair is
  2000 ms and 50,000,000 steps, so 10,000 ms is 250,000,000 steps. It is one
  value for the process, not a value per route. Raising the clock without the
  steps would leave a handler stopped at fifty million steps holding the ten
  seconds it asked for, so the two move together. The default is deliberate: a
  route that runs for two seconds is usually a route that should have been a
  background job, and nothing about it changes for a program that does not ask.
- **A compiled route handler served by `midad run` gets the request budget the
  interpreter gets**: the same steps and the same deadline, from the same
  `RequestBudget` the server was started with, not the 120 second run budget. It spends one step per loop iteration and checks the
  numbers every 1024 iterations, so a loop that never ends answers `500` with
  `step budget exhausted (possible infinite loop)` and the server goes on serving
  the next request. Two things that budget does not cover:
  - **A handler blocked inside an external call is not bounded by it.** The check
    happens between loop iterations, so a slow `http_get`, a database query or a
    write to a stalled pipe holds its worker for as long as the call takes; the
    interpreter's deadline interrupts a builtin between steps, a compiled handler
    cannot.
  - **A `par` worker thread takes the whole request budget, not a share of it**,
    so a call whose `par` body loops can spend the budget once per worker thread.
    Each thread is still bounded; the total for the request is not.
- **Blocking builtins block a runtime thread.**
- **`ai:intent` blocks only run their `fallback:`**; there is no LLM provider in
  this build.
- **Every time value is UTC.** `time.now()` is epoch milliseconds and `time.iso`
  prints a `Z` timestamp, and no builtin takes a zone: there is no zone
  argument, no zone database in the binary and no local time anywhere in the
  five `time.*` builtins. A program that has to show a local date adds the
  offset itself before formatting.

## Integer safety

- **Checked by default in every backend.** `+ - * / %` refuse to overflow: the
  interpreter stops with `R0001: integer overflow` or `division by zero`, and
  every compiled build (C and Cranelift) prints one line,
  `midad runtime error: integer overflow` (or `division by zero`), and exits 1.
  A compiled program no longer dies on SIGFPE and no longer wraps
  around to a wrong number.
- **The checks cost something.** On the 2e9-iteration `heavy` workload the C
  backend takes 1543 ms with checks and 1393 ms without (about 11% slower), min
  of 5 runs on one vCPU. `MIDAD_C_UNCHECKED=1 midad build ...` restores the old
  behaviour for benchmarking only; do not ship a binary built that way.
- **`int()` refuses rather than guesses.** A string that is not a whole number,
  or a float outside the i64 range, is an error instead of a zero or a
  saturated maximum. For input that may be bad, use `int.parse(s)` (an option)
  or `int_or(s, n)` (a fallback); both now work in the interpreter, the C
  backend and the JIT.
- **`float` arithmetic is unchecked.** `f64` overflow becomes `inf`, not an
  error, and there is no integer type wider than i64.

## The database layer

- SQLite only. PostgreSQL and MySQL are designed in `docs/DATABASE.md` and not
  built.
- `db.query` answers at most 10,000 rows, then refuses with an error that says
  to add a `limit` or aggregate in SQL. The cap is the same number in the
  interpreter and in a compiled build.
- A parameter can be a string, a number, a float, a boolean or null. A list or a
  map in `params` is an error naming the position, not a stringified value. A
  written-out parameter list may mix those types; a list held in a variable is
  one element type in a native build, because a native list is.
- Identifiers cannot be bound in any SQL dialect, so a table or column name built
  from input is still a name built from input. `docs/DATABASE.md` says so.
- Not built: a caller-set row cap, a prepared-statement cache, a per-connection
  timeout, and a `db.tx` callback form.

## Not built at all

- WebAssembly target, JS target, mobile targets.
- **Completion, hover, code actions and formatting in an editor.** A language
  server exists and does one of the four: `crates/midad-lsp` publishes the
  checker's diagnostics for the file being edited over LSP on stdio
  ([EDITORS.md](EDITORS.md)). It advertises nothing else, so an editor colours a
  program with the grammar in `editors/vscode` and underlines what the checker
  refuses; formatting is `midad fmt` from the command line. The grammar is not
  published to the marketplace, and this repository ships no VS Code client for
  the server, so VS Code shows nothing until that client is built.
- **A diagnostic an editor can repair itself.** `midad check --json` answers one
  object per diagnostic with its code, file, line, column, end position,
  severity, message and fix. The language server publishes the code, the range,
  the severity and the message and leaves the fix out, so the shortest repair is
  in `midad check` and in `midad explain CODE`, not in the editor.
- A formatter beyond `midad fmt`.
- Incremental builds; every `--native-all` build calls `cc` on the whole program.

## Directory grants

`fs_read: ["data/"]` (or `"data/**"`, the same thing) allows every path under
`data/`, and the same for `fs_write`. The interpreter decides each call on real
paths: the target, or for a write to a file that does not exist yet its parent
directory, is canonicalized and must sit inside the canonical grant directory,
so `..` and a symlink that leaves the directory are refused, and so is a path
that cannot be resolved or that contains a NUL. The target's own final name is a
slot as well: a symlink standing there is refused even when the file it points at
does not exist yet, because a link that resolves to nothing would otherwise stay
inside the grant as text while the write or the open landed wherever it points.
0.2.0 and 0.2.1 followed that link; 0.2.2 refuses it. A relative grant is relative to
the directory the program runs in. The granted directory itself is a slot: a
symlink standing at it is refused, so a grant only ever covers a real
subdirectory, while a grant under a symlinked parent still works. A computed target (`read_file(p)`) is
accepted by the checker when a directory grant exists, and checked at run time.
The grant directory itself is not a file and is not matched.

An exact grant (`fs_read: ["/srv/app/config.json"]`) names one file and is
decided the same way at run time: the grant's parent directory is canonicalized
and its own name kept, and the target must resolve to exactly that. A symlink
standing at the granted name is therefore refused instead of followed, a grant
under a symlinked directory still works, a granted file that does not exist yet
can still be written, and one that does not exist answers `None` on read. `*`
means what it always meant, and `midad check` does not warn about `*` yet.
A native build enforces both shapes of `fs_read` and `fs_write` grant the way
the interpreter does. It carries the granted paths in its table, resolves the
target's parent, and compares locations: an exact grant must name that same
slot, and a directory grant covers a target whose resolved parent sits under the
resolved granted directory. A symlink standing at the granted directory, or at
the target's own name, is refused, and a write into a granted directory that is
not there is refused with the interpreter's sentence, naming the directory. A
refusal never says whether a path outside the grant exists: the permission
sentence is the same whether the target is there or not. `db` is the exception:
its runtime opens one path, so a directory grant there is still refused by name.

The directory rule and the refusal rule arrived in the same change, though the
design had put directory grants in a later step: a directory grant is the only
way a compiled program can reach a target the checker could not decide, so it is
also the only way the run-time "refused" and "does not resolve" answers can be
told apart. Measured cost, one granted file read 20,000 times on this machine:
+0.28 us per read on the interpreter and +0.87 us per read on a compiled path
against an exact grant. Not covered: a file that is replaced by a
symlink between the check and the open (a race), which needs `openat`-style
handling and is not built.

## Wildcard permissions do not compile

`fs_read: ["*"]` (and the same for `fs_write`, `net`, `env`, `db`) is honoured
by the interpreter, which checks each call at runtime, and refused by the native
backends, which bake the allowed paths into the binary and cannot enforce a set
that has no members. `db: ["*"]` is therefore refused by a native build too.

## `db` grants

A `db` grant is a file grant: it is decided on real paths the way `fs_read` is,
so `./data/app.db` and `data/app.db` are one file, a directory grant such as
`db: ["data/"]` covers every database under it, a symlink standing at the
granted name is refused instead of opened, and the directory rule above applies
unchanged: a symlink standing at the database file the call names is refused
even when the file it points at does not exist yet, so `db.open` cannot create a
database outside the grant through one. A grant names one database file, so
the connection refuses `ATTACH` and `DETACH`: without that, one line of SQL
opens a database at any path the process can reach, which is a file the
permission block never named. `db.exec` still runs arbitrary SQL inside the
database it was granted, which is what the grant is for. The message is "a native build cannot enforce
`fs_read: ["*"]`: grant exact paths or hosts, or run the program interpreted".

The same rule reaches one level up: a computed target such as
`read_file(path)` passes the static checker only with `"*"` or a directory
grant (`E0300`), and a native build refuses both, so a program that reads a path
chosen at runtime runs interpreted only. A literal path is what compiles.
`examples/sales_report.md` is the worked example.

## A native build cannot serve HTTP

`midad build --native-all` produces one executable that runs the `exec` block
and the functions it calls. It does not listen on a socket: use `midad run` for
anything that serves.

What a native C build does give you is the handler itself. A route answered by a
named handler (```route:GET /links/:id show```) compiles to an exported function
with the ABI a server can call:

```c
MxMap *mx_route_show(MxMap *req);  /* one map in, one map out */
```

The caller owns the request map and the response map; the runtime drains
everything the call made before it returns, because the caller is outside the
runtime and has no pool. A route written with an inline body has no such
function and is still refused by name, and so is a handler that is not
`function h(req: map): map`. The Cranelift backend still refuses a program with
routes.

`command:` blocks are different, and the C backend builds them: the executable
dispatches on `argv[1]` the way `midad run file.md <command>` does, binds `args`
to the words after the command name as a list of strings, runs only that command
(`exec` does not run), and exits 2 with ``unknown command `name` `` on stderr
for a name it does not have. The Cranelift backend does the same: each command
body is compiled to a function of one parameter, `args`, and the generated C
main dispatches to it.

## How a native C binary frees

The C runtime counts references. Every string, list, map and option payload
carries a count; a new object starts with one reference, which belongs to the
statement that made it, and a variable, list slot, map slot or state cell that
keeps the object takes its own. Overwriting a slot, leaving a scope or freeing a
container gives those references back, and a statement that allocates gives its
temporaries back when it ends. Nothing is left to collect later, so a native C
binary that loops a million times holds one render at a time instead of a million
(16.7 / 32.0 / 62.6 MB before, 1.6 MB flat after, [../BENCHMARKS.md](../BENCHMARKS.md)).

What that does not do:

- A value the program still holds stays. A list of 200,000 renders is 200,000
  strings, which is what the program asked for.
- The counts are plain integers until a program uses `par`, where the runtime is
  compiled with atomic counts. `par` pays a little more per retain than a serial
  program does.
- Nothing frees what a program never lets go of: a `state` cell holds its value
  for the life of the process, by design.

## Native builds and `upper` / `lower`

A native C build refuses `upper(s)` and `lower(s)` by name. The interpreter maps
the whole of Unicode (Rust's `to_uppercase` and `to_lowercase`) and the C runtime
carries no case tables, so the alternative was mapping ASCII and quietly
disagreeing on every other script. The refusal is a compile-time message naming
the function, not a wrong answer at run time. `trim`, `contains` and `replace` are
supported and match the interpreter byte for byte, including `trim` over the
Unicode space characters.

## A statement that throws a container's result away

A native C build refuses `put(m, k, v)` written as a statement. It answers a new
map in the interpreter, so a bare statement discards the answer and leaves the
map alone; the C runtime grows it in place, so the same statement would change
what the interpreter does not. The refusal says so. `push`, `set_at` and `sort`
are statements by definition (they change their first argument and answer
nothing), so a native build runs them.

## Functions are arguments, not values

A parameter typed `fn` takes the name of a function (`twice(double, 3)`, see
SPEC 6.2). It is done by writing one ordinary copy of the callee per function
passed, before the checker runs. That keeps all four backends identical and
keeps permissions static, and it has these limits, which are by design:

- No closures: nothing captures a variable.
- A function name cannot be stored in a list or map, returned, bound with `let`
  or computed. There is no run-time function value, so there is no `map(xs, f)`
  over a list of functions and no callback table chosen by data.
- `fn` has no signature. Wrong argument types surface as ordinary type errors
  inside the copy, with a note saying which function it was made for.
- A function with a `fn` parameter is only checked once it is called; a
  `W009` warning marks one that never is.
- Every distinct function passed makes another copy, so a function called with
  many different names grows the compiled program by that many copies.
- There are no builtin `map`, `filter` or `sort_by`: lists are untyped, so a
  general one would need the same untyped-list casts the language already
  asks for. Write the loop, or write the small `fn` helper you need.

Run-time function values (a function in a list, returned from a function) would
need a function type in the checker and an indirect call in each backend, and
closures would also need captured environments and effect tracking. Neither is
planned.

- **Recursion has a depth limit, and the stack is sized to hold it.** A program
  that calls itself stops with `call depth limit (4096) exceeded` instead of
  aborting the process with a stack overflow. The number is not a promise about
  memory: `midad` runs the interpreter on a thread whose stack is
  `4096 * 64 KiB`, and `MIDAD_MAX_DEPTH` changes both together, so a bigger
  limit gets a bigger stack rather than moving the abort further out. A server
  sizes each worker's stack the same way, so one recursive handler answers with
  a diagnostic and the process keeps serving. Both native backends count their
  own calls the same way, from the same variable, so a recursive function in a
  compiled program stops with the same message instead of overflowing the stack.
