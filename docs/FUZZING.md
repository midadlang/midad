# Fuzzing

`crates/midad-fuzz` is the harness. It generates programs, runs each one through
the parser, the checker, the formatter, the project loader and the interpreter in
its own process, and reports a panic, a hang or a signal instead of letting it
pass as a diagnostic. It is not a coverage-guided fuzzer: there is no libFuzzer
target and no corpus, which is still a gap in [SECURITY.md](SECURITY.md).

```sh
cargo run -p midad-fuzz -- run --seconds 60
cargo run -p midad-fuzz -- run --cases 20000 --seed 1 --quiet   # what CI runs on a PR
cargo run -p midad-fuzz -- gen --seed 1 --index 44              # print one case
cargo run -p midad-fuzz -- replay --file case.md                # what each stage said
cargo run -p midad-fuzz -- shrink --file case.md                # the smallest input
cargo run -p midad-fuzz -- stats --cases 5000                   # how far cases get
```

## What it generates

A case is a pure function of `--seed` and the case index, so a crash reported
from CI replays byte for byte on any machine with `gen`.

| Shape | What it is |
| --- | --- |
| `valid` | a program the checker should accept: typed declarations, loops, templates, functions, `par`, string holes, and edge-case builtin calls |
| `near-valid` | a well-typed program with one piece knocked out |
| `program` | blocks, statements and expressions chosen from the grammar: random blocks, nesting, type annotations, routes, commands, `before`, `state`, `types`, `ai:intent`, `native:`, mistyped tags |
| `template-depth` | an `html:NAME` template nested by indentation, deeper than a hand-written page |
| `frontmatter-yaml` | YAML shapes only a generator produces: an alias that points at itself, merge keys, anchors multiplying each other, flow collections nested thousands deep, duplicate keys |
| `markdown` | a byte order mark, CRLF line ends, fences inside fences, one line tens of thousands of characters long |
| `truncated` | a valid-shaped program cut at a random character boundary |
| `noise` | unicode sprinkled into a program: combining marks, a right-to-left mark, a zero-width joiner, an astral emoji, a NUL |
| `damaged` | a program with a run of characters removed |
| `junk` | bytes that are not a program at all |

Identifiers come from a pool that includes Arabic and CJK names, a combining
mark and a zero-width joiner. Numbers include `i64::MAX`, its negation and
literals past it; strings include multi-byte characters and a megabyte of `a`;
expressions include chains of a thousand operators and parentheses nested past
the parser's cap. The interpreter is reached by the `valid` shapes, which is why
`stats` exists: a generator that only exercises the parser looks busy and tests
nothing.

## What it does not cover

- No coverage guidance, so a path nothing in the generator reaches stays
  unreached.
- The C backend, Cranelift and the native binary are not run. They need `cc` and
  a release build of `midad-rt`; the interpreter and the checker are what a
  broken input hits first.
- The server is not run: no HTTP request is sent. `route:` blocks are parsed and
  checked, and the interpreter answers them only through `run_main`.
- SQLite, the network and FFI are refused by name in the sandbox, so their
  failure paths are not exercised.
- Nothing runs with permissions: every case runs with the grants stripped, the
  same way the playground sandbox runs one.
- No corpus of real user programs is used; the shapes are generated.

## A finding

The parent process spawns the case and treats three answers as findings: exit
101 with a `FUZZ-PANIC` line (a panic, with the file and line), a signal (an
abort, a stack overflow, an allocation failure), and a case that outlives
`--timeout-ms` (a hang). The input stays on disk the whole time, so the report
directory holds `case.md`, the shrunken `smallest.md`, and `report.txt` with the
stderr tail and the exact command that reproduces it.

`known-defects.txt` lists signatures of defects that are already open, in the
form `kind|stage|detail`. A case that matches one is reported as `KNOWN` and
does not fail the run, so CI stays green while a defect is being fixed and still
catches the next one. Delete the line when the defect is fixed: the case then
fails again, which is what a regression should look like.

## In CI

`.github/workflows/fuzz.yml` runs 8,000 cases at seed 1 on every pull request,
and a fifteen-minute exploratory run at a different seed every night. Both are
bounded, so a hang costs one timeout and not the job.

## Known defects, as of 2026-12-09

- An `html:NAME` template nested about 1,644 levels deep overflows an 8 MiB stack
  in the parse stage, and the process aborts instead of answering with a
  diagnostic. 407 levels do it on a 2 MiB stack. Indentation is the nesting, so
  the depth is a number the source carries without the source being long, and
  neither the expression cap (256) nor the block cap (64) applies to it.
  Reproduced through `project::load` as well.
- Two `for` loops in two different blocks of one file are refused with E0203
  (`__for_i1` is already declared in this scope): the parser desugars each loop
  into `__for_i1`/`__for_l1` numbered per block, and the checker sees the second
  as a redeclaration. Not a crash, so the harness does not fail on it; found by
  `midad-fuzz stats`, which reports the share of cases the checker accepts.
