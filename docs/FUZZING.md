# Fuzzing

`fuzz/` is the harness, its own workspace: it is a test tool, not part of the language, so it is out of the root workspace build and out of the production line count the scoreboard reads. It generates programs, runs each one through
the parser, the checker, the formatter, the project loader and the interpreter in
its own process, and reports a panic, a hang or a signal instead of letting it
pass as a diagnostic. It is not a coverage-guided fuzzer: there is no libFuzzer
target and no corpus, which is still a gap in [SECURITY.md](SECURITY.md).

```sh
cargo run --manifest-path fuzz/Cargo.toml -- run --seconds 60
cargo run --manifest-path fuzz/Cargo.toml -- run --cases 20000 --seed 1 --quiet   # what CI runs on a PR
cargo run --manifest-path fuzz/Cargo.toml -- gen --seed 1 --index 44              # print one case
cargo run --manifest-path fuzz/Cargo.toml -- replay --file case.md                # what each stage said
cargo run --manifest-path fuzz/Cargo.toml -- shrink --file case.md                # the smallest input
cargo run --manifest-path fuzz/Cargo.toml -- stats --cases 5000                   # how far cases get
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
- The compiled backends are opt-in, not part of the default stages: `--stages
  parse,check,jit,native` runs the same generated programs through Cranelift and
  through the C backend as a real executable. The C backend costs one `cc` per
  case, so the per-pull-request run leaves it out and the nightly job runs it.
- `extern "C"` declarations are not generated: the language does not have them on
  this branch yet, so a case that names one only reaches the parser's refusal.
- The server is not run: no HTTP request is sent. `route:` blocks are parsed and
  checked, and the interpreter answers them only through `run_main`.
- SQLite, the network and FFI are refused by name in the sandbox, so their
  failure paths are not exercised.
- Nothing runs with permissions: every case runs with the grants stripped, the
  same way the playground sandbox runs one.
- No corpus of real user programs is used; the shapes are generated.

## The compiled backends

`--stages parse,check,jit,native` takes the same programs past the interpreter.

- `jit` compiles every function through Cranelift (`midad_native::compile`). It
  compiles and does not call: a trap in compiled code (an integer division by
  zero, an overflowing add) traps the process by design "for now", so calling
  every generated program would turn documented behaviour into signals.
- `native` builds an executable with the C backend (`build_program_executable`,
  which writes C, runs `cc` and links the runtime archive) and runs it with a
  budget. A signal or a hang from that binary is a finding; a non-zero exit is
  not, because a program is allowed to refuse at runtime, and a backend that
  answers `NativeError` has refused the program rather than crashed on it.
- About a quarter of the generated cases get this far: the rest carry a diagnostic
  or fall outside the native subset, which is a refusal and not a finding. A
  generator family that the backends accept every time would raise that share.
- A tenth of the generated programs are an `extern "C"` family: one to three
  declarations over `number`, `float` and `boolean`, with and without
  `as "symbol"`, and a call to the first, which is what reaches the link step. A
  share of them carry the shapes the checker must refuse, a string in either
  direction and an `as` without a quoted symbol.
- An `extern "C"` declaration needs the `ffi` grant keyed by the symbol, and a
  declaration nothing calls links fine: the undefined symbol only appears when the
  program calls it. So the assertion that matters is a program that calls an extern
  whose symbol nothing defines, whose build must fail at the link step with
  `undefined reference`. If such a program ever builds, the stage prints
  `FUZZ-NATIVE-LINKED` and fails, because that is a program that compiles and then
  breaks at the linker.
- Cranelift refuses an extern program by name and says to build it with
  `--backend c`. That refusal is excused only when the message names the C backend
  and the program passed the checker, so the interpreter could have run it;
  anything else about such a program is a finding, and a program with no extern
  keeps the old behaviour where a subset refusal is a refusal.
- A machine with no C compiler prints `FUZZ-SKIP no C compiler on PATH` and the
  stage does nothing, the way the C backend's own tests skip. It is a note, not a
  failure.

## A finding

The parent process spawns the case and treats three answers as findings: exit
101 with a `FUZZ-PANIC` line (a panic, with the file and line), a signal (an
abort, a stack overflow, an allocation failure), and a case that outlives its
budget (a hang). The budget starts at `--timeout-ms` and grows by one base unit
for each megabyte of source, up to a ceiling of twenty seconds: the generated
deep templates reach six megabytes, and one of those takes three seconds to
parse, check, format, load and run, which is healthy work rather than a hang. A
program that really does loop forever still hits the wall, because the ceiling
is well under any honest run. The input stays on disk the whole time, so the
report directory holds `case.md`, the shrunken `smallest.md`, and `report.txt`
with the stderr tail and the exact command that reproduces it.

`known-defects.txt` lists signatures of defects that are already open, in the
form `kind|stage|detail`. A case that matches one is reported as `KNOWN` and
does not fail the run, so CI stays green while a defect is being fixed and still
catches the next one. Delete the line when the defect is fixed: the case then
fails again, which is what a regression should look like.

## In CI

`.github/workflows/fuzz.yml` runs 2,000 cases at seed 1 on every pull request,
in a thirty-minute job, and 8,000 cases at seed 2 every night. Both are bounded
by case count, so the same cases run on every machine and a hang costs one
budget rather than the job. The pull-request count is the one that fits a
runner: 8,000 cases and a cold build together outran the twenty-minute job the
harness first shipped with, and the nightly run carries the volume. A third
job, nightly only, runs 2,000 cases through `jit` and 200 through `native`: the
C backend costs one
`cc` per case, so its case count is small and the point is that the path runs.

## What it found, and what is still open

- **Fixed: a template nested deep enough to overflow the stack.** An `html:NAME`
  template nested about 1,644 levels deep overflowed an 8 MiB stack in the parse
  stage and aborted the process (407 levels on a 2 MiB stack, 8,583 in a release
  build), through `project::load` as well. Indentation is the nesting, so the
  depth was a number the source carried without the source being long. The cap is
  `html::MAX_TEMPLATE_DEPTH` (64 levels), and
  `crates/midad-core/tests/template_depth.rs` holds a case at the cap and one
  past it.
- **Open, not a crash: two `for` loops in two different blocks of one file are refused with E0203
  (`__for_i1` is already declared in this scope): the parser desugars each loop
  into `__for_i1`/`__for_l1` numbered per block, and the checker sees the second
  as a redeclaration. Not a crash, so the harness does not fail on it; found by
  `midad-fuzz stats`, which reports the share of cases the checker accepts.
