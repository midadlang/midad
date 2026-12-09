# Roadmap

What is planned and not built. Nothing here is a promise of a date. Each item says
what exists today, so the gap is visible. Sources: an external review of
`3a45e02` (the language list in its section 11) and the recommendations the
project owner sent after it.

## Language

1. **Generic and typed collections** (`list<number>`, `map<string, number>`).
   Today `at(list, i)` answers `any`, which is the top friction in
   [friction-log.md](friction-log.md). Typed collections would also let the native
   backends accept more programs.
2. **Records.** A map with string keys is the only record type today. A `type`
   block, checked, compiled to a fixed layout. (A `types` fence exists; it does
   not give records a fixed native layout.)
3. **`test` blocks and `midad test`**: built, so a library ships its tests with
   its code. A file carries `test:NAME` blocks, `midad test` runs them with
   `assert`/`assert_eq`, and an import keeps the tests of the file it imports.
   What is left: the checker does not type-check a test body, and there is no
   setup, teardown, filter or parallel run.
4. **Function values and closures**, for `map`/`filter` helpers and middleware.
5. **Error values with a payload type** (`result<number, string>`); today
   `option` and `result` carry no payload type.
6. **A package manager above the lockfile**: publishing, package names and
   version resolution. [DEPENDENCIES.md](DEPENDENCIES.md) now records what a
   project vendored: `midad.lock` holds the source, the version, the commit and
   the sha256 of every file, `midad vendor --update` refreshes a dependency from
   its source, and `midad check` refuses a copy that does not match. There is
   still no registry, no publishing and nothing that resolves versions.
7. Formatting control (`pad`, precision), time zones, decimals for money.
8. A debugger story: `--trace` with spans, a step-limit flag.

## Diagnostics

- **Structured diagnostics.** Errors have stable codes (`E0100`, `R0001`, ...)
  and spans, and print as text. `midad check --json` answers the same
  diagnostics as JSON, with the code, the span, the message, the two sides of a
  mismatch where the checker knows them, and the fix, and `midad explain CODE
  --json` answers one code the same way. A language server publishes them in an
  editor: `crates/midad-lsp` speaks LSP on stdio and pushes the diagnostics for
  the file being edited ([EDITORS.md](EDITORS.md)). Completion, hover and code
  actions on top of them are not built.

## Safety and resource limits

- **Sandbox.** Permissions are checked statically and at run time; there is no OS
  level sandbox (no seccomp, no namespace, no separate process). `docs/SECURITY.md`
  says what is and is not checked.
- **Resource limits.** Fuel, a wall-clock deadline, call depth, captured output,
  parser nesting and per-operation string and list caps exist. Not built: a
  whole-heap budget, a cap on `read_file` size, a `replace` cap in Cranelift,
  header and connection limits and a slow-read timeout in the server, timeouts
  on blocking builtins.
- **Option narrowing** (issue #8): after `if (not is_some(x)) { return ...; }` the
  rest of the block still needs `if let`, so validating several lookups nests.
  A way to narrow by early return is open. `unwrap_or` exists.
- **`db` transactions** are `db.begin`/`db.commit`/`db.rollback` in the
  interpreter, in the C backend and in a Cranelift build, which answers every
  `db.*` call except `db.query` (refused by name, waiting on typed collections).
  There is no `db.tx` handle.
- **HTTP client**: the interpreter's `http_get` is in-process now. Open: return
  status, headers and a typed error instead of `None`; the native runtime still
  shells out to `curl`.
- **Native permission table**: a read-only table emitted at build time and checked
  in the native runtime, so native programs can enforce exact paths at run time
  and, later, directory grants.
- **Server hardening**: done: `nosniff` and `no-referrer` headers by default,
  opt-in request log with ids, query and form limits with a 400 on a malformed
  `%`, `HEAD` answered from a GET route. Not done: `Content-Security-Policy`,
  header size and count limits, a connection cap, a slow-read timeout.
- **Supply chain**: `cargo audit` runs in CI (advisory); a pinned toolchain and
  MSRV, release checksums and signatures, and a plan for `serde_yaml` (archived
  upstream) are not done.

## Verification

- **Parity tests.** `four_paths.rs`, `differential.rs`, `native_handlers.rs` and
  the examples parity script compare the interpreter and the native paths.
  [BUILTIN-SUPPORT.md](BUILTIN-SUPPORT.md) is the measured table (name,
  permission, backends) and `midad spec --json` carries every builtin's parameter
  sets and return type, but they are two sources: not built is one table the
  checker, the backends and the tests all read, and edge-case inputs (empty
  string, non-UTF-8, `i64::MIN`, NUL, negative index) in every parity suite.
- **AI evaluation benchmark.** [LLM-EVAL.md](LLM-EVAL.md) describes a first
  evaluation; a repeatable benchmark (fixed tasks, several models, pass rate and
  error-code feedback loops, published method and limits) is not built.
- **CI on macOS** runs the suite (advisory); Windows is unsupported and the README
  should say so.

## From the owner's technical review (Arabic, Dec 5)

Recorded as written down, not as commitments. Items already listed above are not
repeated.

**Type system.** Generic `List<T>` and `Map<K,V>`; type inference to cut
annotations and conversions; interfaces or traits; algebraic data types and
pattern matching; better `option` and `result` to reduce run-time errors.

**One execution architecture.** A single intermediate representation that every
backend consumes; the same semantic rules for all paths; automatic parity tests
per feature and backend; the support limits of each backend documented; an
optimizer independent of the backend; a WebAssembly backend. Today the
interpreter, the C backend and Cranelift each implement the semantics; the
parity suites are the only thing holding them together.

**Security architecture.** Compile-time and run-time permissions separated; a
capability-based API; tests over every file, network and process operation; a
real sandbox for untrusted programs; FFI treated as its own security boundary;
limits on memory, CPU, time and operation count; no permission bypass through
libraries and dependencies; security regression tests and continuous fuzzing.
Static permission checking is not a substitute for isolating execution.

**AI-native layer.** An official interface through which a model creates programs,
reads type and function definitions, learns a program's permissions, calls the
execution tools, receives structured errors, and repairs and retries. Structured
diagnostics with code, location, expected type, actual type, suggested fix and
related context. A machine-readable language specification (grammar, types,
standard functions, limits, permissions). An independent AI evaluation framework
comparing models writing midad against Python, Go and TypeScript: first-attempt
success, repair attempts, type errors, solution quality, time, tokens, tool
calls, and success editing existing projects; with models that did not take part
in building the language and tasks and prompts frozen before the run.

**Memory and resources.** Evaluate reference counting, garbage collection and
ownership; fewer temporary allocations; faster string and collection operations;
memory profiling; clear memory measurements; no leaks in long-running programs;
tested in real applications and not only microbenchmarks.

**Concurrency.** A clear model before large applications: async/await, structured
concurrency, thread-safe shared state, message passing, cancellation, timeouts,
determinism where possible, kept simple enough for a person or a model to follow.
Today `par` is the only construct and the interpreter runs it serially.

**Developer ecosystem.** Priority high: language server (diagnostics only:
`crates/midad-lsp`), a VS Code client for it and a marketplace extension, debugger, package manager with source, version
and hash verification, dependency lockfile, testing framework, AI coding
integration. Priority medium: profiler, documentation generator.

**Reference applications**, each built, tested and compared with other languages
on speed, RAM, binary size, compile time, development time, maintainability and
stability: a REST API with a database, a CLI, a web application, a data pipeline,
a concurrent processing application, a small AI tool or agent, and a long-running
program handling files and many requests.

**Markdown identity.** Documentation tied to functions and types, executable
examples in the docs that are tested, generated API documentation, a check that
examples match the implementation, ordinary Markdown left alone (not every
Markdown file is a program), an editing experience that moves between prose, code
and errors.

**Phases proposed:** (1) language foundation: types, unified semantics, parity
tests, native coverage, errors and memory; (2) security and reliability: fuzzing,
independent security testing, sandbox, limits, stress and long-running tests; (3)
AI-native tooling: machine-readable spec, structured diagnostics, AI API, LSP,
evaluation benchmarks, coding-agent integration; (4) ecosystem: package manager,
lockfile, debugger, test framework, profiler, standard library; (5)
general-purpose validation: reference projects, independent comparisons, tests
with new developers, documented cases where midad has a real advantage.

**Questions the review asks to settle:** whether Markdown is always the primary
representation or an AST/IR format exists with Markdown as the source interface;
the final memory model; whether all backends become functionally equivalent;
whether AI-generated programs can run in a sandbox with no undeclared permission;
what makes a professional choose midad over Go, Rust or TypeScript; whether lower
development and maintenance cost with midad and AI can be shown against other
languages. The review's own advice: do not compete with every language at once;
build the advantage where general-purpose programming, secure execution and
AI-assisted development meet, and prove it with independent experiments.

## Understandable to a model, not only to a person (Dec 6)

The owner's direction: midad has to be better, faster and more understandable to
an AI, and it has to be **extremely hard for a model to get project structure and
execution wrong**. That second half is the acceptance test for everything below:
a task that a model completes on the first try in Python and fails in midad is a
defect in midad, not in the model.

What that means concretely, in the order the work goes:

1. **Structured diagnostics.** Every refusal carries a stable code, a place, the
   two sides of the mismatch and the fix, in a shape a program reads.
   *Built:* `midad check --json`, `docs/DIAGNOSTICS.md` for all 104 codes, and a
   test that fails if a code is emitted and not documented. *Next:* the same for
   `build` and `run`, and `expected`/`actual` filled at the rest of the
   type-level codes.
2. **One canonical project layout, enforced.** `midad new` produces it, `midad
   check` refuses a deviation with a code and the exact fix rather than a
   plausible-but-wrong run. One way to do each thing: one place for routes, one
   for functions, one import form, one entry point. Where the language has two
   spellings today, the checker warns and names the one to keep.
3. **A machine-readable language spec**, generated from the parser and checker
   tables, so it cannot drift from the implementation. *Built:* `midad spec
   --json` answers the language version, the nine types, the operators, the 74
   builtins, the diagnostics table and the project layout. *Next:* the grammar,
   the permission model and the limits, which the spec still prints as prose.
4. **An AI-eval harness.** A frozen set of small tasks (a route that reads JSON,
   a file that sums a column, a CLI with two commands), each with a pass test,
   run by a model against midad and against Python, Go and TypeScript. The number
   that matters is first-try success, then attempts-to-green, then the size of
   the diff a model needs. Measured, on the same day, with the prompts and the
   transcripts kept so a later run compares like with like.

Speed stays in the same queue, not behind this: on the benchmarked route the
compiled server is at parity with Go rather than behind it (conditions and the
table in [../BENCHMARKS.md](../BENCHMARKS.md)), and the open items there are the
interpreter and the cost of a very large response body.
