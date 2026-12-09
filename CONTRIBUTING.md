# Contributing to midad

midad is a Markdown file that is also a program: fenced code blocks with
`midad:` frontmatter, run by an interpreter or compiled to a native binary. This
file is what a change has to satisfy before it lands.

## Build and test

```sh
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --features midad/native-handlers
cargo clippy --workspace --all-targets --features midad/native-handlers -- -D warnings
```

All four run before every push, and CI runs them again. The `native-handlers`
variant compiles route handlers to C, which is a different code path; a change
that only builds in one variant is a broken change.

`cargo build -p midad-rt` is a separate artifact: a new runtime symbol is an
undefined reference at link time until the staticlib is rebuilt, and that error
reads exactly like a codegen bug.

## Resyncing with main

`CHANGELOG.md` conflicts whenever your branch and main both added an entry under
`Unreleased`, and that is the only conflict a branch should ever have to
resolve by hand. One command does it:

```sh
./scripts/sync-main.sh
```

It merges `origin/main`, keeps both sides of the changelog, takes main's copy of
the three generated pages (see above: a branch never carries its own), and
commits the result on your branch. Anything else that conflicts stops it, so a
real conflict still needs you. It does not run the tests.

`./scripts/check-conflict-markers.sh` fails if a tracked file still carries a
merge conflict marker. It runs in CI and inside `sync-main.sh`.

## Changelog entries

A user-facing change carries a bullet under `## Unreleased` in the root
`CHANGELOG.md`, in the same pull request.

Append the bullet at the **bottom** of its section, just above the heading of the
previous release, never at the top. A bullet inserted at the top makes every
concurrent pull request conflict in the same place: four rebases in one night
came from exactly that, and the bottom of the section is a place two branches
rarely touch at once.

Write it for someone deciding whether to care: what changed, what they have to do
about it, and "What to do: nothing" when that is the answer.

## Merging a pull request

The ruleset on `main` requires two checks, `macos-gate` and `test`, and it does
**not** require your branch to be up to date with `main`
(`strict_required_status_checks_policy` is false). So do not resync a branch to
make a merge button appear: that costs a full CI run and changes nothing.

What the button's absence usually means is that GitHub has not finished
computing mergeability yet. The merge box says "Checking for the ability to
merge automatically…" for five to forty seconds after the checks turn green.
Wait, re-read the box, and the green **Merge pull request** button appears on
its own.

Two traps, both hit in one night:

- A click by element reference reports `clicked: true` and submits nothing.
  Click at the button's screen position instead, then do the same for the green
  **Confirm merge** button in the box that opens.
- The REST API's `merged` field can lag a minute or more behind the page. Do not
  conclude a merge failed from it: the pull request page and the commit list on
  `main` are what settle it.

## Working in more than one worktree

Two worktrees that share a `CARGO_TARGET_DIR` will serve each other stale
artifacts when their `midad-core` types differ, which they do whenever one of
them changes `Type`. The tree then looks broken: `midad-native` reports moves out
of a shared reference, in code you did not touch, and the compiler is describing
the other worktree's `midad-core`.

Either give each worktree its own target directory, which is cargo's default, or
keep the shared cache and `touch crates/midad-core/src/ast.rs` in the worktree
you are building. Cargo recompiles `midad-core` and the errors go away.

Do not "fix" the reported moves. They are not in the source you are looking at.

## Start here

Nothing on this list needs a meeting, and none of it needs the whole language in
your head. Issues labelled `good first issue` are the ones somebody has already
worked out the shape of; this is the kind of work behind them.

| Start with | What a first change looks like |
| --- | --- |
| A builtin a backend refuses | `docs/BUILTIN-SUPPORT.md` has a row per builtin and a column per backend. Pick one the interpreter has and a backend refuses by name, add it to that backend, and add the test that runs it on that backend. The measured table and its counts move together. |
| A missing example | `examples/` is the set CI holds to identical output on the interpreter, the C backend and Cranelift. A small program that shows one thing well, passing `python3 bench/examples_parity.py --check`, is a real contribution. |
| A limit that is out of date | `docs/LIMITS.md` is meant to be honest. An entry that is no longer true is a docs bug, and the fix names the code that made it untrue. |
| A diagnostic with no fix | `midad explain CODE` prints what the code means and what to do about it. A code whose second half is thin is a small, self-contained change; `docs/DIAGNOSTICS.md` is generated from it. |
| A page in the web library | `docs/web/` is ten pages on the server framework, and the build runs every example on them. A page that is missing a case you hit is a page worth adding. |
| A case for the fuzzers | `crates/midad-core/tests/fuzz_structured.rs` and its neighbours take inputs and assert the parser and interpreter do not panic. `fuzz/` generates whole programs from the grammar and runs them in a child process, so a panic, a hang and a signal are all findings ([docs/FUZZING.md](docs/FUZZING.md)). A shape that used to break is a case that stays. |

Two things make a first pull request easy to land: it changes one thing, and it
says which file it changed and why. The four commands under "Build and test" run
before you push; the docs tests will hold you to any number you write, so write
the number the tool prints.

## Rules

- **No `unwrap` or `expect` outside tests.** The workspace denies both
  (`unwrap_used`, `expect_used` in `Cargo.toml`). A test file may carry
  `#![allow(clippy::expect_used)]`.
- **A new builtin is written once per engine that claims it, and tested on each
  of them.** `crates/midad-native/tests/four_paths.rs` runs the same program
  through the interpreter, Cranelift, the C backend and the native binary and
  compares bytes. A builtin that lands in one engine and not another is the most
  common defect in this repository. `eval/coverage_cranelift.py` reports which
  builtins each backend builds and which it refuses.
- **A native backend refuses what it cannot do exactly, by name.** Refusing is
  correct; approximating is not. `docs/LIMITS.md` lists what each backend
  refuses.
- **Benchmarks are measured, never estimated.** Same session, interleaved with
  the comparison program, median of three, on one vCPU. State the losses in the
  same table as the wins. A claim that a number improved needs the before and
  after numbers from the same session.
- **A doc claim that a test can check belongs in a test.** The permission list,
  the stale sentences and the link targets are held by
  `crates/midad-cli/tests/docs_claims.rs`. If you write a sentence that a test
  could check, add it there.
- **Changelog discipline.** A user-visible change gets an `## Unreleased` bullet
  in the same commit, written for someone using the tool rather than someone
  reading the diff. Published entries are dated snapshots: never rewrite one, add
  a new bullet that supersedes it.
- **A changelog entry is a page of its own.** Every user-visible change gets one
  file in `website/content/changelog/`, named by the slug you want in its URL,
  with `title`, `description`, `date` and `pr` in the frontmatter; the build
  refuses the page, by name, when one of them is missing or the wrong shape.
  Write it for a reader who was not there: one short paragraph, then a line that
  starts "What you can do now:". Link it from the `CHANGELOG.md` bullet for the
  same change, so the changelog file stays the index and the page holds the
  detail.
- **Sprints.** Work is logged in `docs/SPRINTS.md` with what was measured before
  and after.

## Where things live

| Path | What |
| --- | --- |
| `crates/midad-core` | parser, checker, interpreter, permission model, SQLite |
| `crates/midad-cli` | the `midad` binary: `check`, `run`, `build`, `fmt`, `explain`, `spec`, `ast`, `vendor`, `new`, and the server behind `midad run --listen` |
| `crates/midad-native` | Cranelift backend, C backend, the C runtime header |
| `crates/midad-rt` | the runtime a compiled binary links: values, strings, HTTP, JSON |
| `crates/midad-net` | where a program may connect: the address rules both the interpreter and a compiled binary ask |
| `crates/midad-bench` | the benchmark programs |
| `docs/` | the spec, the limits, the security model, the review and the sprint log |
| `eval/` | the task set, the reference solutions, the coverage report |

## Docs

`docs/README.md` is the map. `docs/LIMITS.md` is the honest list of what does not
work, and it is meant to stay honest: a limit that stops being true is a bug in
the docs, not a stale detail. `docs/SECURITY.md` says what is checked and what is
not. Do not describe the project as audited.

## Numbers on the site

The published numbers are generated, and every one of them has a command that
reproduces it. Do not edit a generated page by hand, and do not commit one
either: the pages below are regenerated on main after every merge by
`.github/workflows/generated.yml`, which opens a pull request when a number
actually moved.

| Page | Written by | Checked by |
| --- | --- | --- |
| `docs/SCOREBOARD.md`, `docs/scoreboard-history.json` | `python3 bench/score.py` | `cargo test -p midad --test scoreboard_sync` on a pull request (it asserts the branch left them alone) |
| `docs/READINESS-SCORE.md` | `python3 bench/readiness.py` | the `this change left the generated pages alone` step in `.github/workflows/ci.yml` |
| `docs/readiness-external.json` | `python3 bench/readiness.py --online` | nothing automatic: it is a dated read of GitHub and crates.io, and each entry carries its URL and the date it was read |
| the reference pages, `limits`, `security` and the releases pages | `python3 website/build.py` | `.github/workflows/pages.yml` |
| `site/index.html` | `cd site && ../target/release/midad run site.md export` | the `the published page is the export of site.md` step in `.github/workflows/ci.yml` |

Why the first two are not a pull request's business: a branch that commits them
conflicts with every other open branch the moment one of them merges, and a
conflicted branch gets no merge ref and no CI run at all. That cost a full run
per branch per merge, which is more than the pages are worth. Main carries them
instead, and a pull request that touches one is refused by name.

A claim can also live in a file generated *from* the page that holds it.
`site/site.md` carries the landing copy, so a sentence changed in
`site/landing.html` is also in `site/index.html`, the export of `site.md`. Change
the source, then regenerate every export of it; the ci step named above fails
until you do, and it names the file.

The same rule covers the two committed exports, `site/index.html` and
`site/launch/index.html`: run the site build in the same pull request that
changes a content page, and commit the export it rewrites. A pull request that
changes `website/content/` and leaves an export alone does not fail, and that is
how the launch page came to be missing a command page: the content grew and the
export did not. Re-export it rather than leaving it for the next person, whose
diff will then carry your change and get blamed for it.

`bench/score.py` dates what it prints from the commit that last touched the
artifact it measured, so the numbers move when a commit changes a line it counts
(`crates/**/*.rs`, `README.md`, or a document in `doc_stats()` such as
`SPEC.md`), or touches `BENCHMARKS.md` or `bench/examples-parity.json`. To read
the numbers, or to see what your change does to them, run the generators and
throw the output away:

```sh
cargo build --release          # the Safety probes run the binary
python3 bench/score.py         # rewrites docs/SCOREBOARD.md and the history
python3 bench/readiness.py     # rewrites docs/READINESS-SCORE.md
git checkout -- docs/SCOREBOARD.md docs/scoreboard-history.json docs/READINESS-SCORE.md
```

The last line is the one that keeps your branch mergeable. A shallow clone is
not a shortcut here: the generator writes "no history: shallow clone" into the
page, which is a confusing half hour if you are reading it.

If you do find a conflict in one of those pages, it is a branch that ignored
this: take main's copy, re-run both generators on the merged tree, and commit
neither.

One thing reads as a broken test and is not. `cargo test -p midad --test
scoreboard_sync` on a branch fails with "the scoreboard is stale", because with
nothing set it compares the pages against the generators, which is the
comparison main makes and a branch is expected to be behind. The fix is never to
regenerate: the check that matters on a branch is the one CI runs, and you can
run either mode yourself with `MIDAD_GENERATED_CHECK`:

```sh
MIDAD_GENERATED_CHECK=pr cargo test -p midad --test scoreboard_sync    # what a pull request runs
MIDAD_GENERATED_CHECK=skip cargo test -p midad --test scoreboard_sync  # what a push to main runs
```

`pr` asserts you left the three files alone and names any you touched, `skip`
compares nothing, and unset compares the pages against the generators.

## Reporting a bug

A program that does not run, the output you expected, the output you got, and the
`midad --version`. For a wrong answer on a compiled path, say which backend.
