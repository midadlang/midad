<p align="center"><img src="assets/midad-logo-512.png" width="140" alt="midad"></p>

<h1 align="center">midad</h1>

<p align="center">The AI-native language: the language agents write. · <a href="https://midad.dev/ar/">مداد - لغة البرمجة</a></p>

<p align="center"><strong>Try it in the browser:</strong> <a href="https://midad.dev/docs/playground/">midad.dev/docs/playground</a>. Nothing to install.</p>

<p align="center"><img src="assets/demo.gif" width="620" alt="midad check, run and build on one Markdown file"></p>

<p align="center"><strong>Documentation:</strong> <a href="https://midad.dev/">https://midad.dev/</a></p>

<p align="center">
  <a href="https://midad.dev/docs/playground/">Playground</a> ·
  <a href="https://midad.dev/">Website</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#the-language">The language</a> ·
  <a href="#performance">Performance</a> ·
  <a href="#security-model">Security</a> ·
  <a href="#status-and-roadmap">Roadmap</a> ·
  <a href="docs/getting-started.md">Docs</a>
</p>

---

## What it is

midad is a programming language whose source files are Markdown. A `.md` file with
an `midad:` header is a program: the prose is documentation, and fenced blocks are
the program. State, functions, HTTP routes and CLI commands each live in their
own block, in the place a reader would expect to find them.

````md
---
midad: "0.1"
module: hello
---

# Hello

```fn
function total(n: number): number {
  let i = 0;
  let sum = 0;
  while (i < n) {
    sum = sum + i;
    i = i + 1;
  }
  return sum;
}
```

```exec
print(str(total(5)));
```
````

```console
$ midad run hello.md
10
```

The same file can be served over HTTP. Routes are blocks, not decorators:

````md
```route:GET /todos/:id
let id = get(get(req, "params"), "id");
return respond(200, {"id": id});
```
````

A file written before the rename starts with `mdx: "0.1"` instead. That key is
still accepted, so old programs run untouched; a file with both keys is an
error.

A `.md` file without a valid `midad:` header is never executed. It is Markdown,
and `midad check` says so with a diagnostic instead of running it.

## Design goals

- **One file, one program.** Documentation and code cannot drift apart, because
  they are the same artifact.
- **No panics on bad input.** Type errors, overflow, division by zero and bad
  indexes are runtime errors carrying a source span. An HTTP request runs under
  a 50M-step budget and a 2-second wall-clock budget, so a runaway route answers
  an error instead of hanging the server. A plain `midad run` has neither: its
  `exec` block and its commands run until they finish, so an infinite loop there
  runs forever.
- **Capabilities are explicit.** File, network, process and listen access is
  granted per program in the frontmatter and checked before the program runs,
  then again at runtime. There is no ambient authority.
- **Two execution paths, one meaning.** A tree-walking interpreter runs the
  whole language. A Cranelift backend compiles a typed subset to native code,
  and a program it cannot compile is refused with a message naming the call,
  never silently reinterpreted.

## Why this exists

Two things follow from a program being a Markdown file. The prose and the code
cannot drift apart, because they are the same file. And a program you did not
write - a colleague's, a gist, a model's output - says what it may touch in its
frontmatter, before you run it:

```yaml
permissions:
  fs_read: ["data.csv"]
  net: ["api.example.com"]
```

`midad check` refuses a program that reaches for anything it did not declare
(`E0300`: `fs.read` on "x.txt" is not permitted: missing `fs_read` permission),
and the runtime enforces the same list again while it runs. A native build
refuses a wildcard grant outright, because a compiled binary has no permission
table to consult.

That is the case worth caring about: running a small program you got from
somewhere else without handing it your whole machine.

## Install

One line, on Linux or macOS:

```sh
curl -fsSL https://midad.dev/install.sh | sh
```

It picks the archive for this machine, checks the published sha256, and unpacks
`midad` and `libmidad_rt.a` into `~/.local/bin` (`MIDAD_PREFIX` and
`MIDAD_VERSION` override where and which). **Windows is not supported**: the
releases carry Linux and macOS archives only; on Windows, run the same line
inside WSL.

Prebuilt binaries are attached to
[v0.7.0](https://github.com/midadlang/midad/releases/latest), each with a `.sha256`
next to it:

| archive | what it needs |
| --- | --- |
| `midad-x86_64-unknown-linux-gnu.tar.gz` | glibc 2.34 or newer (Ubuntu 22.04+, Debian 12+) |
| `midad-aarch64-unknown-linux-gnu.tar.gz` | glibc 2.39 or newer (Ubuntu 24.04+) |
| `midad-x86_64-apple-darwin.tar.gz` | macOS on Intel |

There is no `midad-aarch64-apple-darwin.tar.gz` in this release: no
Apple-silicon runner was assigned to the job that builds it. On Apple silicon,
build from a checkout instead.

Each archive holds two files: the `midad` binary and `libmidad_rt.a`, the runtime
archive a whole-program Cranelift build links against. Keep them in the same
directory. The compiler looks for the archive next to the running binary first,
then where the build tree was, and `MIDAD_RT_A` overrides both; without it a
`--native-all --backend cranelift` build fails with the paths it tried.

The two floors differ because the jobs build on different runner images; the
numbers above are read off the binaries with `readelf --version-info`, not
assumed. On macOS, `brew install midadlang/tap/midad` installs the same prebuilt
binary from [midadlang/homebrew-tap](https://github.com/midadlang/homebrew-tap); its
`Formula/midad.rb` carries the version and the four checksums of the release it
was last updated for, and that file is the source of truth for which one. `packaging/homebrew/midad.rb` in this repo is the
template that update is made from.

Unpack it, put `midad` on your `PATH`, and you have a project running in two
commands. Nothing in this block needs a checkout or a network:

```console
$ tar xzf midad-x86_64-unknown-linux-gnu.tar.gz
$ export PATH="$PWD:$PATH"
$ midad --version
midad 0.6.0

$ midad new notes                  # a project that runs offline
$ cd notes && midad run .          # prints hello world, serves 127.0.0.1:8787
```

Or build from source: Rust (stable) and `cc`, about a minute. Go and Node are
only needed for the benchmark suite.

```console
$ cargo build --release
$ export PATH="$PWD/target/release:$PATH"

$ midad check examples/todo_api.md                    # type-check, lint, audit permissions
examples/todo_api.md: ok

$ midad run examples/greeter.md                       # prints: hello 55 neutral
$ midad run examples/sales_report.md                  # run from the repo root
$ midad run examples/todo_api.md                      # REST API on 127.0.0.1:8787
$ midad run examples/html_page.md                     # an HTML page from an `html:` template
$ midad run app.md --native-handlers                  # route handlers as compiled code (cargo install midad --features native-handlers)
$ midad fmt examples/greeter.md                       # format in place
$ midad vendor lib/midad-web --into examples/notes-app/lib/web --version v0.7.0
                                                      # copy a library in, and
                                                      # record it in midad.lock
$ midad build hello.md -o hello                       # bundle interpreter + source
$ midad build hello.md --native-all -o hello-native   # C backend when cc is available
$ cargo test
```

The `examples/` paths in that block come from a checkout; the release archive
holds the binary and `libmidad_rt.a` only. What a downloaded binary can make for
itself is the project `midad new` writes.

Any `.md` file whose frontmatter starts with `midad: "0.1"` is a program. The
editor extension associates `.midad.md`, which lets a program sit next to plain
Markdown in the same folder without the editor treating them the same; both
suffixes run.

## The language

| Block | What it declares |
| --- | --- |
| ` ```exec ` | Top-level statements, run by `midad run` |
| ` ```fn ` | Typed functions: `number`, `float`, `boolean`, `string`, `list`, `map`, `option`, `result`, `void` |
| ` ```state ` | Program state, optionally persisted to a file |
| ` ```route:METHOD /path ` | An HTTP route; `:name` captures a segment, a trailing `*` matches the rest |
| ` ```command:name ` | A CLI subcommand |
| ` ```test:name ` | A test, run by `midad test` |
| ` ```native:name ` | A foreign function bound to a shared library, behind the `ffi` permission |
| ` ```ai:intent ` | An intent block. Today a call answers its declared `fallback:` and no model is called: there is no provider in this build |

Errors are values. `option` and `result` carry `Some`/`None` and `Ok`/`Err`,
with `if let`, `?` propagation and `unwrap_or`. Parsing user input never aborts
the program: `int.parse(s)` and `float.parse(s)` return an option.

The standard library covers strings, lists, maps, JSON (`json.parse` once, then
`json.at` to walk it), dates (`time.now`, `time.iso`, `time.parse`,
`time.add_days`, UTC with an optional fixed offset), file and HTTP access, and HTTP serving with request and
response headers, static files and catch-all routes.

A string can carry values: `"price {price:.2f}"` inserts `price` with two
decimals, `"n {n}"` inserts it the way `str(n)` does, and `{{` / `}}` write a
literal brace. That is the whole format language, on purpose: no width, no
padding, no alignment, and a lone `{` is a compile error rather than a silent
literal.

A program can be several files. `imports:` in the frontmatter names other `.md`
files, and a directory with a `midad.toml` is a project that `midad run .` can
start:

```yaml
---
midad: "0.1"
module: ledger
imports:
  - ./lib/rows.md
  - ./lib/money.md
---
```

An imported file contributes its declarations and nothing else: its `exec`,
routes and commands never run, and its `permissions:` are ignored, so a library
cannot widen what the program that imports it is allowed to do.

`midad new` lays a project out the same way: `main.md` is the entry file and
the only file that serves, `routes/` holds the handlers it mounts, `lib/` holds
your own modules, `vendor/` holds libraries copied in by `midad vendor`, and
`tests/` holds programs that check the project. An imported file outside those
folders is a `W007` warning, not an error; a one-file program stays at the root.

Each imported file is a module, reached through its name: `rows.row(...)`,
`money.total(doc)`, `html("view.page")`. The name is the file's `module:`, or
what an import line asks for with `as`. Inside its own file a module keeps
writing its own declarations unqualified. Two files may both declare `add`;
`rows.add` and `cart.add` are different names, and `midad check` suggests the
qualified spelling when you forget it.

The files are merged before checking, so the interpreter and both native
backends see one program. [examples/ledger](examples/ledger) is a working project, and it is in
the parity gate: all three paths print the same output.
[examples/notes-app](examples/notes-app) is a framework-sized one: routes in
`main.md`, state in `lib/store.md`, and everything else from
[lib/midad-web](lib/midad-web), a small web framework written in midad itself
(responses, request reading, validation, view) and vendored into the app the way
a project without a package manager vendors anything.
[examples/links-app](examples/links-app) is the second app on the same framework,
with a different shape: it redirects, it generates codes, and it counts visits.
[lib/midad-units](lib/midad-units) is the other shape a library takes: no routes,
one rule. It turns «طبق ملوخية»، «plate molokhia»، «٤ حبات محشي» and «نص كيلو»
into grams against a dish's own unit and serving weight, and
[its DOCS.md](lib/midad-units/DOCS.md) writes that rule out table by table so it
can be ported to another language without reading the midad.

**Known limit:** each app carries its own copy of the four framework files
(`lib/web/`), because midad has no package manager and an import that climbs out
of a project directory does not travel (`W002`). That is three copies of the same
files today. `python3 bench/framework_copies.py` runs in CI and fails if they
drift apart, so they cannot silently disagree. Each copy is recorded in its app's
`midad.lock` (source, version and a sha256 per file), `midad check` refuses a copy
that no longer matches it, and `midad vendor --update` refreshes one from where it
came from. A registry, package names and version resolution are still on the
roadmap: [docs/DEPENDENCIES.md](docs/DEPENDENCIES.md).

Full guide: [docs/getting-started.md](docs/getting-started.md).

## Performance

Two execution paths, and they are not the same product. The **compiled** path
(`midad build --native-all`) is the fast one; the **interpreter** is the
fallback that runs a `.md` with no build step and serves routes, and it is one
to three orders of magnitude slower.

Read the two midad columns apart, because they are two different products. The
interpreter column is what `midad run` does, which is what a server or a script
uses. The compiled columns are what `midad build` produces, and they are at or
ahead of Go on four of the seven rows: fib (1.6x), JSON (27x), string appends
(12x) and lists (1.8x), level within noise on the addition loop, and behind on
map puts and splits. Map puts are not like for like: `keys(m)` comes back in
byte order here, because a midad map is ordered, and the Go program iterates an
unordered map and never sorts, so that row is the price of a guarantee Go does
not make rather than a slower map. The interpreter is the opposite story: faster than Go on string appends
and JSON, and 55x to 122x behind on anything that runs a loop or a call, because
every iteration is a tree walk. The worst of that is `fib`, which is call-shaped:
loops closed from 238x to 122x this week, calls have not been touched yet.

Rows under about 3 ms are mostly process startup, so do not read them as
throughput. A program that serves compiles its named route handlers to C and
calls them through the request arena, which is what the server rows in
[BENCHMARKS.md](BENCHMARKS.md) measure. It is the default and needs a C compiler
on the machine that runs the server: without one, or when the C backend refuses a
handler by name, the server says so in one line and runs that program on the
interpreter instead. `--no-native-handlers` asks for the interpreter on purpose.
Nothing here claims the interpreter is faster than Go.

Measured on a single vCPU sandbox, three runs each, median, whole process,
against Go 1.26.6 and Node v22.23.5 doing identical work. Full method, raw
tables and caveats: [BENCHMARKS.md](BENCHMARKS.md).

| workload | interpreter | native (Cranelift) | native (C) | Go | Node |
| --- | --- | --- | --- | --- | --- |
| 20,000,000 additions | 935 ms | 12.7 ms | 8.8 ms | 7.6 ms | 57.9 ms |
| `fib(27)` | 138 ms | 2.4 ms | 1.6 ms | 2.5 ms | 32.1 ms |
| 200,000 string appends | 6.6 ms | 1.6 ms | 0.6 ms | 7.4 ms | 26.0 ms |
| 20,000 pushes into a list | 17.5 ms | 1.3 ms | 0.9 ms | 1.6 ms | 30.2 ms |
| 20,000 puts into a map | 21.9 ms | 7.3 ms | 9.5 ms | 5.0 ms | 44.3 ms |
| building 2,000 JSON records | 16.1 ms | 10.4 ms | 1.5 ms | 40.5 ms | 35.1 ms |
| 200 splits and joins | 8.9 ms | 2.9 ms | 2.7 ms | 2.5 ms | 30.2 ms |

| HTTP, 1 keep-alive connection | 81,422 req/s | (same server) | (same server) | 59,052 req/s | 43,237 req/s |
| HTTP, 8 keep-alive connections | 90,803 req/s | (same server) | (same server) | 69,757 req/s | 46,758 req/s |

The map row was re-measured on 4 December 2026 with the keys fix in 927e8a7,
and its C column rose from 5.4 ms to 9.5 ms because the old number was produced
by a backend that returned keys in hash order. Fast and wrong is not a
benchmark result.

What those numbers are and are not. One machine, one vCPU, one session, three
runs per cell, median; the workloads ran in three batches to fit a time limit,
each batch the same suite and the same binaries. They move between sessions:
the addition loop measured 6.3 ms and 8.0 ms for the same binary on the same
day, so treat a gap under about 15% as a tie. The Go and Node columns are the
versions named above, and the C backend row is partly the C compiler's work,
because `cc -O2` does the codegen.

The HTTP rows were re-measured together on 4 December 2026, the three servers
interleaved in one session, after the server stopped paying for a thread hop it
did not need and stopped paying for a web framework it used one function of.
midad now leads: 1.38x Go's `net/http` at one keep-alive connection and 1.3x at
eight, and 1.9x Node at both. The row that stood here before, where midad
trailed Go, came from a session in which this machine ran Go at 105,600 req/s;
the same Go server measures 59,052 here, so the two sessions are not comparable
and the rows above replace that one. 5 seconds per run, keep-alive, load
generated by `crates/midad-bench`, zero errors, and the server's own CPU per
request is 8.2 us at one connection against Go's 12.4.

Those rows are milliseconds, so much of each Go time is process startup. The
workload that removes that is `heavy`: two billion iterations, about two
seconds of real work.

| `heavy`, 2e9 iterations | time | against Go |
| --- | --- | --- |
| midad, C backend (`--backend c`) | **875 ms** | **1.8x faster** |
| Go | 1589 ms | |
| midad, Cranelift | 2276 ms | 1.43x slower |
| Node | 2420 ms | |

A later re-run of the same workload, after the rename that touched only
frontmatter keys, gave 901 ms against Go's 1562 ms: 1.7x. Across sessions the
ratio sits between 1.7x and 1.8x, and 1.8x is what the table above records.

The C backend emits the typed program as C and compiles it with `cc -O2`, so an
optimizing compiler does the strength reduction Cranelift does not do (constant
`% 7` and `% 13` become multiply-and-shift). It is the default for
`--native-all` when a C compiler is on `PATH`; a construct it does not cover
falls back to the Cranelift path and the build says so. `--backend cranelift`
forces the old path, `--backend c` refuses to fall back. It compiles all eight benchmark
workloads; every one prints the same line as the interpreter, and a test
rebuilds the suite through it and checks the values.

| workload | C backend | Go | |
| --- | --- | --- | --- |
| 20,000,000 additions | 5.6 ms | 6.3 ms | |
| `fib(27)` | 1.1 ms | 1.7 ms | |
| 200,000 string appends | 0.4 ms | 5.3 ms | |
| 20,000 pushes into a list | 0.7 ms | 0.9 ms | |
| 20,000 puts into a map | 3.3 ms | 3.2 ms | level |
| building 2,000 JSON records | 1.0 ms | 28.5 ms | the JSON is a literal in the generated C |
| 200 splits and joins | 1.8 ms | 1.7 ms | level |

What those numbers do **not** say: the C backend needs a C compiler at build
time, there is no collector (so programs that build many short-lived values pay
in peak memory), and routes, commands and FFI are still refused by name rather
than compiled. A `state` block and an `ai:intent` that declares a `fallback:` do
compile; an intent with no fallback is refused by name. Those, plus the Cranelift path for the
rest, are the honest boundary of "1.8x faster than Go on a sustained numeric
loop" — 1.8x in the session above and 1.7x when re-run after the rename; an
earlier session measured 2.0x for the same workload, and the spread is the
machine, not the program.

## Security model

- Permissions are declared per program (`fs_read`, `fs_write`, `net`, `env`,
  `listen`, `db`, `ffi`, `ai`, `eval`) and enforced twice: statically by
  `midad check`, then at runtime.
- Native builds refuse wildcard grants, because the compiled runtime has no
  permission table to consult.
- Static file serving refuses `..` and symlink escapes; routes run under a step
  budget and a per-request time budget.
- A program fault is an error with a span, not a panic: the interpreter reports
  it and keeps the process alive. A native build stops the process on a trap
  rather than unwinding across the C boundary, by design. Fuzzing and stress
  testing live in the tree (`crates/midad-core/tests/fuzz_*.rs`, plus the
  server tests); their findings are not published yet.

**No third-party security audit has been performed.** The review in
[docs/REVIEW.md](docs/REVIEW.md) was written by the authors of this project, and
it is not an audit. Treat this as pre-1.0 software.

## Status and roadmap

Status: **early, not production-ready.** The tree is at 0.7.0, and 0.7.0 is the
last release. The language is settled enough to write real programs; the tooling
and the native backend are still filling in.

Done:

- Interpreter with the full language, a static checker and a permission audit
- Cranelift native backend: JIT, AOT functions, whole-program AOT for the typed
  subset with `print`, `int`/`float` conversion and collection printing
- HTTP server: routing, params, query, headers in and out, static files,
  catch-all routes, JSON bodies, `before` blocks that run middleware on every
  request and hand the route its per-request state, and routes that mount a
  library's handler (`route:GET /items api.list`)
- `option`/`result` with `?`, `if let` and `unwrap_or`
- `html:` templates that take their hole values as a map, so a view is callable
  from anywhere (`html("view.page", {"title": t})`)
- Multi-file projects: `imports:` with cycle, duplicate and missing-file
  errors, permissions that do not flow, and a `midad.toml` entry manifest
- Measured benchmark suite against Go and Node

Next:

- Native coverage for a route written with an inline body, and for the rest of
  the Cranelift builtin set (`docs/NATIVE.md` counts it)
- Fuzzing on the parser, checker and JSON path; Miri or a sanitizer run; server
  stress tests
- `try`/`catch` or a `result` channel for the remaining fallible builtins
- String interpolation
- A real `ai:intent` provider, behind the same permission model
- Typed collections, records, `test` blocks, structured diagnostics, a sandbox,
  whole-heap limits: [docs/ROADMAP.md](docs/ROADMAP.md)

## Documentation

- [docs/IDENTITY.md](docs/IDENTITY.md): what this language is for, what it does
  not solve, and what we would have to prove
- [docs/PHILOSOPHY.md](docs/PHILOSOPHY.md): the four rules this project holds
  itself to, and how to check each one

| | |
| --- | --- |
| [CHANGELOG.md](CHANGELOG.md) | What changed, and what to do about it |
| [docs/getting-started.md](docs/getting-started.md) | Write your first program |
| [docs/tutorial.md](docs/tutorial.md) | One program, built in eleven steps, with real output at each step |
| [docs/cookbook.md](docs/cookbook.md) | Recipes: sum, split, CSV, par, result, option, files, json, routes, ffi |
| [docs/architecture.md](docs/architecture.md) | For changing midad: pipeline, crates, and how to add a feature |
| [SPEC.md](SPEC.md) | Language specification, and what is not met yet |
| [BENCHMARKS.md](BENCHMARKS.md) | Measured numbers, method and limits |
| [docs/RESOURCES.md](docs/RESOURCES.md) | Cores, threads and memory today, the gaps, and the plan |
| [docs/LLM-BRIEF.md](docs/LLM-BRIEF.md) | The language brief a writer gets, and nothing else |
| [docs/LLM-EVAL.md](docs/LLM-EVAL.md) | One measured run: can a model write midad first time |
| [docs/macos.md](docs/macos.md) | Install and run on macOS, and what is unverified there |
| [docs/LIMITS.md](docs/LIMITS.md) | What does not work yet, for a bigger project |
| [docs/MEMORY.md](docs/MEMORY.md) | What frees, what does not, and the measured numbers |
| [docs/REVIEW.md](docs/REVIEW.md) | Author review: what was found and fixed |
| [docs/friction-log.md](docs/friction-log.md) | What still gets in the way, and what was fixed |
| [docs/vps-deploy.md](docs/vps-deploy.md) | Run a routed site on a server |

## License

MIT, copyright 2026 Mohamed Elbayoumi. See [LICENSE](LICENSE).
