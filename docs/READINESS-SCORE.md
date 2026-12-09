# Readiness score

One number for how close midad is to being a language you can put in front of someone else, and the working behind it. Six dimensions, fixed weights that add to 100. Every dimension is a short list of checks, each worth a fixed number of points, and each check prints what it measured and the file it measured it in. The score is the sum of the rows. Nothing here is a feeling, and nothing is rounded to make a round number.

## 68.71 of 100

| dimension | weight | score | what it asks |
| --- | ---: | ---: | --- |
| Install and run | 15 | 12 | can someone go from nothing to a running program on the platforms we name |
| Documentation | 15 | 14.71 | can someone learn the language from the site, and is it still true |
| Tests and CI | 15 | 12 | does the suite catch what breaks, and does a gate stop it |
| The language surface | 20 | 12.5 | can the language express the programs people write |
| Tooling | 15 | 11.5 | diagnostics, a formatter, an editor, a playground |
| Ecosystem | 20 | 6 | does anyone who is not us use it |
| **total** | **100** | **68.71** | |

The arithmetic, in one line: 12 + 14.71 + 12 + 12.5 + 11.5 + 6 = 68.71.

A check earns the share of its points its measurement supports, and a check that cannot be counted earns nothing and says so in its row; no dimension is renormalised to hide a hole. The external numbers - stars, downloads, dependents - were read on 2026-12-06 and every one carries the URL it came from in `docs/readiness-external.json`.

## 1. Install and run - 12 of 15

**Bands**, as a share of the 15 points. **0-25** nothing downloadable: a source build is the only way in. **25-50** one platform has a binary, or the documented commands are stale. **50-75** every platform the release claims has a binary and a checksum, the commands on the install page are the ones the binary takes, and at least one path is exercised by a workflow. **75-100** every documented path is exercised end to end on the platform it names, so a path cannot rot without a red run.

| check | measured, and where it came from | earned |
| --- | --- | ---: |
| release assets complete | 3 of 3 targets carry both the archive and its checksum on v0.2.2 (`.github/workflows/release.yml` matrix, `docs/readiness-external.json`) | 4 of 4 |
| binary proven before it is published | a release step runs `--version`, `midad new` and `midad check` on each of the 3 targets before the upload (`.github/workflows/release.yml`) | 4 of 4 |
| install paths a workflow exercises | 1 of 4 paths: Prebuilt archives, half: the release job runs the binary it just built, not the published archive, so nothing proves the archive unpacks to a binary that runs; With cargo, none: no workflow runs `cargo install midad`; With Homebrew, none: no workflow runs `brew install`; From a checkout, half: CI runs `cargo build --release` on Linux and macOS, which is what `install.sh` does, but the script itself is never run (`website/content/getting-started/install.md`, `.github/workflows/`) | 1 of 4 |
| install page matches the binary | the page's version comes from `{{version}}`, which the site build refuses to render unless the binary agrees; a test runs the binary with no arguments and checks the usage exit code (`website/content/getting-started/install.md`, `website/build.py`, `crates/midad-cli/tests/`) | 3 of 3 |
| **dimension** | **the rows above, added up** | **12 of 15** |

**How to move it.** Run each path on a clean machine in a workflow: download the published archive and unpack it, `cargo install midad`, `brew install midadlang/tap/midad`, and `sh install.sh` from a fresh clone. Each path that gets a job is worth another point on the install-paths row, and downloading and unpacking the published archive in that job is what turns the prebuilt archive from half a point into one.

## 2. Documentation - 14.71 of 15

**Bands**, as a share of the 15 points. **0-25** a README. **25-50** a tutorial and a reference that is written by hand. **50-75** every page is validated at build time, every example is executed, and the reference is generated from the compiler. **75-100** that, plus every capability documented, every gap named on the published limits page, and the claims that can be tested are tests.

| check | measured, and where it came from | earned |
| --- | --- | ---: |
| page validation | every page is checked for one H1, a description, a canonical URL, a table header, a language on every code block and a link target that exists, and the site workflow builds twice and compares the bytes (`website/build.py`, `.github/workflows/pages.yml`) | 3 of 3 |
| examples executed | 123 examples across the site's pages, each run at build time with its output compared against the text printed next to it (`website/content/`, `website/build.py`) | 3 of 3 |
| reference generated from the compiler | 5 reference pages from `midad spec` and `midad explain`, one page per diagnostic code (103 codes), and the CLI page from the binary's own usage text (`website/build.py` (`build_generated`), `midad spec --json`, `midad explain --json`) | 3 of 3 |
| surface and gaps covered | 18 of 18 capabilities have a page; 6 of 10 gaps are named in docs/LIMITS.md (not named there: `test` blocks and a test runner, a debugger, time zones and local time, structured diagnostics in JSON for editors); the checklist is stale for `test` blocks and a test runner, a debugger (`website/content/`, `docs/LIMITS.md`) | 1.71 of 2 |
| claims tested | 10 claim tests in `docs_claims.rs` (permissions, sentences, links), and 4 test files that hold a document to the thing that generates it (`crates/midad-cli/tests/`) | 2 of 2 |
| shipped library documented | `lib/midad-web` holds 10 pages (README.md, answer.md, client.md, demo.md, passwords.md, request.md, responses.md, session.md, validate.md, view.md); 10 of them have a page on the site, linked from its navigation (`lib/midad-web/`, `website/content/web/`, `website/build.py` (`NAV`)) | 2 of 2 |
| **dimension** | **the rows above, added up** | **14.71 of 15** |

**How to move it.** The library is on the site: all 10 pages of `lib/midad-web` are reachable from it, so the two points that were sitting at zero are back. What is left is small: name structured diagnostics and time zones on the published limits page, where neither appears today.

## 3. Tests and CI - 12 of 15

**Bands**, as a share of the 15 points. **0-25** a handful of smoke tests. **25-50** unit tests over the parser and the runtime. **50-75** integration and cross-backend parity tests, run on every push. **75-100** that, plus a second operating system that gates, a coverage number, and fuzzing.

| check | measured, and where it came from | earned |
| --- | --- | ---: |
| suite size | 772 tests in 78 integration files; 16303 test lines against 30243 lines of Rust outside `tests/` (0.54 lines per line) (`crates/*/tests/`, `crates/*/src/`) | 4 of 4 |
| gates on every push | 10 of 10: clippy, warnings as errors, the whole test suite, native-handler parity, framework copies identical, example parity across backends, the permission corpus, the site build and its determinism, every prerendered page is visible, the eval reference solutions, the committed site page is the export of site.md (`.github/workflows/ci.yml`, `.github/workflows/pages.yml`) | 4 of 4 |
| a second operating system | the macOS job runs clippy and the whole suite with no `continue-on-error`, so a macOS-only failure fails the run (`.github/workflows/ci.yml` (`test-macos`)) | 3 of 3 |
| coverage | no coverage tool is configured (`.github/workflows/`, `Cargo.toml`) | 0 of 2 |
| fuzzing | 3 structured-mutation test files (fuzz_lite.rs, fuzz_mutate.rs, fuzz_structured.rs); no coverage-guided fuzzer (the harness in `fuzz/` builds its own cases) (`crates/midad-core/tests/`, `fuzz/`) | 1 of 2 |
| **dimension** | **the rows above, added up** | **12 of 15** |

**How to move it.** Add a coverage measurement (`cargo llvm-cov` or `tarpaulin`) so the share of the code the suite reaches is a number instead of a guess: that is the two points sitting at zero. Fuzzing is three structured-mutation test files, and a coverage-guided fuzzer would earn the other point.

## 4. The language surface - 12.5 of 20

**Bands**, as a share of the 20 points. **0-25** an expression evaluator. **25-50** scripts: values, control flow, functions. **50-75** programs that serve: modules, routes, templates, files, typed errors, checked arithmetic. **75-100** that, plus the constructs a mainstream language is expected to have: records, generics, closures, a package manager, a debugger. Each item on the checklist is worth the same; an item that exists but only on some backends is worth half.

| check | measured, and where it came from | earned |
| --- | --- | ---: |
| the checklist, item by item | 17.5 of 28 checklist items; 1 of them counts half because it works on some backends only (SQLite: parameterised queries and transactions). 10 items are absent: user-defined records or structs, enums or sum types, generics or typed collections, closures and function values, a package manager with a lockfile and a registry, `test` blocks and a test runner, a debugger, decimals for money, time zones and local time, structured diagnostics in JSON for editors. The tree no longer says this is missing for: `test` blocks and a test runner, a debugger (`website/content/` for what exists, `docs/LIMITS.md` and `docs/ROADMAP.md` for what does not) | 12.5 of 20 |
| **dimension** | **the rows above, added up** | **12.5 of 20** |

**How to move it.** The ten absent items are the roadmap's own list. Records, generics and closures are worth the most because each one unblocks programs the language cannot express today; a package manager with a lockfile is what turns `vendor` into something a stranger can depend on.

## 5. Tooling - 11.5 of 15

**Bands**, as a share of the 15 points. **0-25** a compiler with messages. **25-50** stable diagnostic codes and a formatter. **50-75** that, plus an editor integration that diagnoses and a playground a stranger can try in a browser. **75-100** all four, published, and tested.

| check | measured, and where it came from | earned |
| --- | --- | ---: |
| diagnostics | 103 codes, 97 of them named by a test, one page per code; no JSON form (`docs/ROADMAP.md` says it is not built) (`crates/midad-core/`, `crates/midad-cli/tests/error_codes.rs`, `midad explain --json`) | 3.5 of 4 |
| formatter | `midad fmt` and `midad fmt --check`; page yes, directory test yes (`website/content/cli/fmt.md`, `crates/midad-cli/tests/fmt_dir.rs`) | 3 of 3 |
| language server | `crates/midad-lsp` publishes the checker's diagnostics over stdio on `didOpen`, `didChange` and `didClose`; no completion, hover, code actions or formatting, and no editor client shipped for it (`crates/midad-lsp/`, `docs/EDITORS.md`) | 2 of 4 |
| playground | a playground page is published (`website/content/playground.md`) | 2 of 2 |
| editor grammar | a TextMate grammar and a language configuration in `editors/vscode/`, installed by copying the folder; not published to the marketplace (`editors/vscode/`) | 1 of 2 |
| **dimension** | **the rows above, added up** | **11.5 of 15** |

**How to move it.** The language server diagnoses and does nothing else: completion, hover, code actions and formatting are the two points still on that row, and a VS Code client that starts it is what makes it visible in the editor most people use. The playground is published and earns its two points; the editor grammar earns half until it is published to the marketplace.

## 6. Ecosystem - 6 of 20

**Bands**, as a share of the 20 points. **0-25** nothing outside the project uses it. **25-50** a few outside users and one third-party library. **50-75** libraries written by other people and programs in the wild that depend on it. **75-100** a package registry with dependents, contributors who are not the author, and a project someone else ships.

| check | measured, and where it came from | earned |
| --- | --- | ---: |
| third-party libraries | 1 third-party libraries in `lib/`; the one library there (`midad-web, midad-units`) is written in midad by this project (`lib/`) | 4 of 4 |
| dependents | 0 third-party reverse dependencies across 4 published crates; the only dependents are midad's own crates (crates.io reverse-dependency API, `docs/readiness-external.json`) | 0 of 4 |
| people outside the project | 0 stars, 0 forks, 0 watchers, 0 contributors who are not the owner (GitHub API, `docs/readiness-external.json`) | 0 of 4 |
| install channels | 2 of 4: crates.io, a Homebrew tap (`packaging/homebrew/`, `editors/vscode/`, `docs/readiness-external.json`) | 2 of 4 |
| downloads | 126 downloads across the four published crates since the first release; they cannot be separated from the project's own release runs (crates.io API, `docs/readiness-external.json`) | 0 of 4 |
| **dimension** | **the rows above, added up** | **6 of 20** |

**How to move it.** This dimension moves when someone who is not us writes a program in midad. The measurable first steps are the ones already in reach: publish the editor extension, and put the language in front of a community that can try it without installing anything, which the playground page now makes possible.

## What could not be measured

These are the measurements this page does not have. Each one is named here instead of being guessed at, and none of them is counted in the total in either direction.

- **A stranger installing it unaided.** No one who is not the author has installed midad yet, so no path has been observed from the outside. The install rows count what is exercised by a workflow, which is the closest measurable thing.
- **Whether a reader understands the documentation.** There is no reader feedback, no search log and no comprehension study. The documentation rows count what the build can prove: pages validated, examples executed, reference generated.
- **Line coverage.** No coverage tool is configured, so the share of the code the tests reach is not a number we have. The suite's size is measured; its reach is not.
- **How much of a real program the language can express.** The surface checklist counts constructs, not the fraction of a real application they add up to. No conformance corpus exists to measure that.
- **Code in the wild.** Searching public code for midad programs needs an authenticated code search, which was not run; stars, forks, dependents and downloads are what the ecosystem rows rest on.

## How to disagree

Every number above is one row, and every row names the file it was measured in. To argue with the total, point at a row: a check that measures the wrong thing, a measurement that is out of date, or a weight that puts too much on one dimension. Change the row and rerun `python3 bench/readiness.py`; the document is generated, and a test fails when it and the generator disagree.

This is not the same score as `docs/SCOREBOARD.md`. That one measures the health of the code with its own areas and weights; this one measures whether the language is ready for someone else to use. Neither is an average of the other, and a good score on one does not imply the other.

Generated by `bench/readiness.py` from the tree it runs in. External numbers read 2026-12-06 from https://api.github.com/repos/midadlang/midad, https://api.github.com/repos/midadlang/midad/releases, https://api.github.com/repos/midadlang/midad/contributors, https://crates.io/api/v1/crates/midad.
