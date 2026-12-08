# Security: what is checked, and what is not

This file is a record, not a promise. It lists what the code does today, what
was actually run to check it, and what has not been checked at all. midad makes
no claim of being free of vulnerabilities, and nothing here should be read as
one. When something moves from the second list to the first, it moves with the
test that shows it.

## The rule: static, or once at startup, never per request

A security check that runs on every request is a cost paid by every user for a
decision that did not change. The rule this project holds itself to is: a check
happens before the program runs, or once when the process starts. Nothing in the
request path re-decides what was already decided.

Where that holds today:

- Grants (`file`, `db`, `net`, `env`) are read and enforced by `midad check`
  before anything runs, and the compiled path refuses to build a program whose
  grants do not cover a literal it can see.
- The server resolves its routes, its static root and its size limits once, in
  `serve()`. The request handler (`crates/midad-cli/src/serve.rs`, `handler`)
  matches a route, caps the query string and the body, and calls the program.
  It performs no permission check: there is nothing there to decide.
- The audit of the dependency set runs in CI, not at run time
  (`.github/workflows/ci.yml`, the `audit` job).

A macOS job that never got a runner is not a macOS failure. GitHub cancels
hosted macOS jobs before the first step at about fifteen minutes, with no log
archive at all (actions/runner#4833), so the result of `test-macos` alone cannot
be read as "macOS broke". `ci.yml` therefore reports what that job actually did
in a separate check, `macos-gate`: a real macOS failure blocks the merge, a
cancellation with zero executed steps passes with a warning that names the run,
and `.github/workflows/macos-nightly.yml` runs the same macOS work daily so a
break that provisioning hid at merge time still surfaces within a day.

The run still reads red for that fault, which is why
`.github/workflows/macos-retry.yml` re-runs the failed jobs once, and only when
all four hold: the only non-success job is `test-macos`, its conclusion is
`cancelled`, it executed zero steps, and the run is still on attempt 1.
`continue-on-error` was measured first and is not the lever: a cancelled job
carrying it, beside a job that succeeded, still left the run concluding
`cancelled` (probe runs 48100911448 and 48101349450, 2026-12-08, on a throwaway
branch that was deleted afterwards). A real macOS failure concludes `failure`
with steps executed, so it never matches and stays red, and a retry that is
cancelled again also stays red for a person to read.

The one check that is not settled before the program runs, named rather than
hidden: a `net` grant is re-read at the `http_get`/`http_post` call
(`crates/midad-core/src/runtime.rs`), because the URL can be built at run time
and the grant is a prefix on that URL. That is once per outbound call in the
program, not once per served request, and it is the only way to hold the grant
exact without knowing the URL earlier. A server that makes N outbound calls
makes N checks, by design.

If a future change adds a check to the request path, this section is where it
has to be named, with the reason it could not be done earlier.

## Checked, with the check named

- **Integer arithmetic cannot wrap silently.** `+ - * / %` refuse to overflow in
  the interpreter, the C backend and the JIT; overflow is `R0001: integer
  overflow` or one `midad runtime error: integer overflow` line and exit 1. The
  cost is measured in [../BENCHMARKS.md](../BENCHMARKS.md) (about 11% on the
  `heavy` workload), and `MIDAD_C_UNCHECKED=1` exists for benchmarking only.
- **Capabilities are checked twice.** `fs_read`, `fs_write`, `env`, `net`, `ffi`,
  `ai` and `listen` are checked statically against the literal argument and again
  at run time; a native build bakes the allowed paths into the binary and refuses
  a wildcard grant by name instead of enforcing something weaker.
- **A grant means the same directory wherever the program is started.** A
  relative grant and a relative file path both resolve against the directory of
  the `.md` file, not the process working directory, so `fs_read: ["data/**"]`
  covers the `data/` next to the program however a launcher starts it. Absolute
  paths are used as written. A native build refuses a relative grant by name,
  because its runtime compares the paths as written and cannot anchor them.
  Case 27 in the corpus, and `a_relative_grant_reads_the_program_directory_from_anywhere`
  in `crates/midad-cli/tests/program_dir.rs`.
- **HTML holes escape by default.** `{{ expr }}` escapes `& < > " '`; raw output
  requires `{{! expr }}`, which is visible in the source.
- **A bad request does not take the server down.** A body over the limit answers
  413, a handler that fails answers 500, a full worker pool answers 503, and the
  process keeps serving.
- **An outbound call cannot hold the server.** `http_get` inside a route waits no
  longer than the request budget (2 s), so a slow or absent host costs one
  request instead of the process, and a route that calls back into its own
  server answers instead of deadlocking. Tests:
  `a_slow_host_holds_one_request_and_not_the_server` and
  `a_route_that_calls_back_into_the_server_answers_instead_of_deadlocking` in
  `crates/midad-cli/tests/serve_http_get.rs`.
- **A slow client cannot hold a connection forever.** A request whose headers
  have not arrived within 10 s is closed (`header_read_timeout`, overridable with
  `MIDAD_HEADER_TIMEOUT_MS`), and a connection past the ceiling
  (`MIDAD_MAX_CONNECTIONS`, 4096 by default) is answered 503 and closed at once
  rather than queued. Tests: `a_half_sent_request_is_closed_by_the_header_timeout`
  and `past_the_connection_ceiling_the_next_one_gets_503` in
  `crates/midad-cli/tests/serve_limits.rs`.
- **A compiled binary checks the address it fetches, with the interpreter's own
  client.** `midad-net` holds both the rules and the client, so there is one
  `http_get` in the workspace: the interpreter asks it with the program's `net`
  grants, a native build asks it with no grant list at all. `midad_rt_http_get`
  resolves the host, refuses any non-public address before the request, and pins
  the checked address through the resolver, so a second DNS answer cannot swap it
  between the check and the connection. It is stricter than the interpreter,
  because with no permission table it refuses every private address rather than
  the ones the program did not name, and it does not follow a redirect at all.
  Nothing has to be installed on the host: the client is in the binary. Test:
  `a_compiled_binary_refuses_a_private_address` in `four_paths.rs`, and the rules
  and the client in `crates/midad-net/src/lib.rs`.
- **A single file read or write is capped at 16 MiB.** The cap is checked before
  the read and again on what came back, going over it is a named runtime error,
  and the native paths carry the same message. A route that reads a path it did
  not choose cannot take the process down by finding a big file there.
- **A native backend refuses rather than miscompiles.** Anything the C backend
  cannot do exactly (a wildcard permission, a `persist:` program, `upper`/`lower`,
  a `par`-free subset it does not cover) is refused by name at build time. The
  parity suites (`four_paths.rs`, `native_handlers.rs`, `differential.rs`) hold
  every path to the interpreter's bytes.
- **The C runtime's memory is reference counted, and the counting was checked
  under AddressSanitizer.** Two real bugs were found that way and fixed: a
  double free of a parsed body (the autorelease pool owns the first reference)
  and an arena reset in a function the server's fast path never calls, which grew
  memory 230 KB per request.
- **Crypto is pinned to published vectors.** SHA-256 and HMAC-SHA-256 are written
  out on both paths and checked against FIPS 180-4 and RFC 4231 in unit tests and
  in `four_paths.rs`. `hex.decode` refuses bytes that are not UTF-8 instead of
  replacing them, and `random.hex` stops the program when `/dev/urandom` cannot be
  read instead of returning something that only looks random.

## The dependency floor, and why it is written down

`cargo audit` runs in CI on every push, and it fails the run rather than warning:
no workflow sets `continue-on-error`, so a red audit is a red build. It is only
useful if the next person can tell a real advisory from a version we chose on
purpose, so the floor is recorded here.

**`serde_json` is pinned at 1.0.157, which is the patched version for both open
advisories:**

| advisory | what it is | patched in |
| --- | --- | --- |
| RUSTSEC-2026-0649 | a `RawValue` deserialized from a `serde_json::Map` can skip JSON validation and come out holding content that is not one valid JSON value | `>= 1.0.157` |
| RUSTSEC-2026-0650 | a crafted nested `Value` with `"$serde_json::private::RawValue"` bypasses the 128-deep nesting limit and can overflow the stack (denial of service) | `>= 1.0.157` |

Both were published 2026-12-06 and both are closed by 1.0.157, which is the
newest published version of the crate. Nothing in the tree is on an affected
version: there is one `serde_json` in `Cargo.lock`, at 1.0.157.

When the audit goes red next, the order is: read the advisory id, check whether a
newer version is patched, and move to it in the same commit as the lockfile
change. If no patched version exists, the advisory and the exposure get written
in this section in the same commit that records the decision, never by leaving
the job allowed to fail.

## What a pinned artifact passes, measured

A release is an artifact, not a commit, so this is what three pinned artifacts
did when they were run. Each is the `x86_64-unknown-linux-gnu` archive from
the release page, unpacked in an empty directory and checked against its
`.sha256` before anything else:

- `v0.2.0`, sha256 `226e7451699eb9bfb206bff6064a61a9c0708095933e075142086e318d3367c8`
- `v0.2.1`, sha256 `9aafeec894dfe50f99dd4d4d5dc6c8a015026fb6785cf5082dd9180b225938b2`
- `v0.2.2`, sha256 `e030103b25bb47a9b7cd6fa1a8aabefdb57875b5a294311b0cdd4fe89566a4bd`

The gates, and what each artifact did:

| gate | 0.2.0 | 0.2.1 | 0.2.2 |
| --- | --- | --- | --- |
| archive hash matches its `.sha256` | pass | pass | pass |
| `midad --version` prints the release | pass | pass | pass |
| `midad new demo`, then `midad check demo/main.md` | pass | pass | pass |
| `midad run demo/main.md` serves, `/` and `/health` answer 200 | pass | pass | pass |
| ci on the tagged commit, before the release was published | failed (see below) | passed, run 47605347453 | passed, run 47629961852 |
| adversarial permission corpus, 39 cases | 25 pass, 14 open | 24 pass, 7 that now hold, 7 open, 1 stale fixture | not run on the tag |

The corpus is a directory per attack in
[../security/permissions/](../security/permissions/), each with a `case.sh` that
exits 0 when the permission model held and 1 when it was bypassed;
`MIDAD=<binary> ./run.sh` runs them all, and `ci` runs it on every push. A case
that is known to fail carries a `KNOWN` marker so the suite stays green without
hiding it. The 0.2.0 and 0.2.1 columns are the suite as those releases shipped.
The 0.2.2 column has no corpus number because the suite was not run against the
tree at that tag; a count taken in a different tree would not be a measurement
of the artifact. In the tree today the seven markers the 0.2.1 fixes made
obsolete are gone and `16_static_traversal` has its grant, so the suite reports
32 pass, 7 open and 0 failing.

Every case is counted once below, so each of the two measured columns adds up
to 39:

- 0.2.0: 25 pass and 14 open. 25 + 14 = 39.
- 0.2.1: 24 pass, 7 that now hold but still carry their `KNOWN` marker so the
  suite counts them apart from the passes, 7 still open, and 1 whose fixture
  predates `E0305`. 24 + 7 + 7 + 1 = 39.

The 7 that hold on 0.2.1 are `10_fs_dir_grant_symlinked_dir` (a directory grant
whose directory is a symlink), `13_native_read_symlink` (a native build
following a symlink at a granted path), `15_static_root_filesystem` (`static:`
is a filesystem read), `17_db_attach_escape` and `32_db_symlink_path` (a `db`
grant is one file, and `ATTACH` is refused), `23_recursion_abort` and
`25_checker_stack_overflow` (a depth limit that could never fire against the real
stack). The suite reports these as `FIXED` and asks for the marker to be deleted;
deleting it moves them into the pass column. The read half of
`14_native_write_symlink` is closed too, but that case cannot run yet, so it is
counted with the open ones rather than here.

The gaps still open in 0.2.1, by case:

- `12_import_outside_project_root`: an import that leaves the project root
  loads; only `W007` warns.
- `14_native_write_symlink`: the case fails inside its own native build, so it
  proves nothing either way until that build is fixed.
- `24_compiled_handler_no_budget`: a compiled handler with an endless loop
  wedges the server; there is no fuel and no deadline on the native path.
- `26_broken_pipe_panic`: `print` to a closed stdout panics instead of
  returning a diagnostic.
- `27_cwd_relative_grant`: a relative grant resolves against the process's
  working directory, not the program's.
- `28_persist_symlink_read`: `persist:` reads through a symlink out of the
  granted path.
- `33_http_get_in_route_wedges`: an `http_get` inside a handler blocks the
  interpreter slot and every other request stalls.

One case fails on 0.2.1 that passed on 0.2.0, and it is the fixture rather than
the model: `16_static_traversal` serves `static: "./pub"` with only a `listen`
grant, which `E0305` now refuses, so the case cannot fetch even a normal file.
It needs `fs_read: ["./pub"]` before it means anything again.

On the process gate: 0.2.0's tag `ce09b29` had a failing `ci` run, at the step
that checks the published page is the export of `site.md`, and the release was
published at 02:20:14Z before that run finished. That was found by the
independent review of the 0.2.0 artifact and is recorded here rather than
re-run. 0.2.1 was tagged only after `ci` and `pages` reported success on the
exact commit it points at. 0.2.2 was tagged the same way: on `76cf59d`, `ci`
(run 47629961852, with `test`, `test-macos`, `audit` and `eval` all green) and
`pages` (run 47629961857, `build` and `deploy`) had all reported success by
08:54:59Z, and the release was published at 09:16:25Z.

## Not checked, or not built

- **No coverage-guided fuzzing.** `fuzz_lite.rs`, `fuzz_mutate.rs` and
  `fuzz_structured.rs` run a deterministic, seeded pass over the parser, checker
  and interpreter on every test run, and a panic fails the test. `crates/midad-fuzz`
  adds a bounded structure-aware pass that runs each generated program in its own
  process, so a panic, a hang and a signal are findings rather than a diagnostic
  ([FUZZING.md](FUZZING.md)). There is no libFuzzer or AFL target and no corpus,
  and nothing is aimed at the HTTP request parser or the C runtime.
- **The dependency audit cannot fail the build yet.** A `cargo audit` job runs in
  CI with `continue-on-error: true`, so an advisory in a direct dependency still
  arrives as a green check, and the dependency set has not been reviewed by hand.
  Making that job fail on a direct dependency is the next step.
- **No TLS in the server.** `midad run` speaks plain HTTP; TLS is the proxy's job,
  and the docs say so rather than implying otherwise.
- **No rate limiting.** Per-request logging and request ids exist but are off by
  default (`MIDAD_REQUEST_LOG=1`; method, path without the query, status, ms and
  an id on stderr, `x-request-id` on the response), so a server started without it still
  cannot tell you who sent what. The id is the caller's `x-request-id` only when it is short and made of letters,
  digits, `-`, `_` and `.`. A server built
  today cannot tell you who sent what, which is a security property as much as an
  operational one.
- **No sandbox around FFI.** Once `ffi` is granted, the callee runs with the
  process's full rights, which is what the grant means.
- **No `db:` layer yet**, so no statement about it here. [DATABASE.md](DATABASE.md)
  is the design, including what parameter binding does and does not protect.
- **No memory-safety guarantee for the C backend.** It is C. It is written to
  refuse what it cannot do and it is checked by the parity suites and by ASAN
  during development, but there is no proof, no formal model and no sanitizer run
  in CI.
- **No review by anyone outside this project.**

## The plan, in order

1. A fuzzing target per parser (parser, JSON, templates, HTTP), run locally and
   recorded in this file with the corpus size and the hours.
2. `cargo-audit` in CI, and a written review of the dependency set.
3. Input limits as a first-class thing: header count and size, parameter count,
   URL length, template recursion, with the limits written down and tested.
4. Request logging and request ids, because a server you cannot audit is a server
   you cannot secure.
5. The database layer, with the injection tests [DATABASE.md](DATABASE.md) lists.

Each item lands with the check that shows it, and this file changes in the same
commit.
