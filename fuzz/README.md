# midad-fuzz

A structure-aware fuzzer for the midad front end and interpreter. It generates
programs from the language's grammar rather than mutating bytes, runs each one
through the parser, the checker, the formatter, the project loader and the
interpreter in its own process, and reports a panic, a hang or a signal with the
smallest input that still reproduces it.

```sh
cargo run --manifest-path fuzz/Cargo.toml -- run --seconds 60     # generate, run, shrink, report
cargo run --manifest-path fuzz/Cargo.toml -- run --cases 20000 --seed 1 --quiet
cargo run --manifest-path fuzz/Cargo.toml -- gen --seed 1 --index 44    # the case, to reproduce one
cargo run --manifest-path fuzz/Cargo.toml -- replay --file case.md      # what each stage said
cargo run --manifest-path fuzz/Cargo.toml -- stats --cases 5000         # how far generated cases get
```

Exit status is 0 when nothing new crashed, 1 when something did, and 2 when the
harness itself could not run. `docs/FUZZING.md` is the long form: what the
generator covers, what it does not, and how a case is turned into a report.

`known-defects.txt` lists defects that are already open: a case that matches one
is reported as `KNOWN` and does not fail the run. Delete a line when its defect
is fixed.

## The compiled backends

`--stages parse,check,jit,native` runs the same generated programs past the
interpreter: `jit` compiles them through Cranelift, and `native` builds a real
executable with the C backend and runs it under a budget. The C backend costs one
`cc` per case, so these stages are opt-in and the nightly job runs them with a
small case count. A machine with no C compiler prints a note and the stage does
nothing.
