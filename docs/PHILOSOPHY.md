# Philosophy

Four rules. Each one is a promise about how this project works, and each one
comes with something a reader can check instead of taking on trust. Where a page
or a demo breaks one of them, that is a bug: name the rule and open an issue.

## 1. Stability before invitation

We do not ask anyone to build on midad until we can promise that the parts that
work will keep working.

Until that promise exists, the honest thing is to say what works and what does
not, in one place, and keep it current. `docs/LIMITS.md` is that place, and the
site renders it unedited rather than summarising it. A change that breaks a
program is written in `docs/CHANGELOG.md` under **Breaking changes**, with what
to do about it.

What we will not do is tell you a part of the language is safe to depend on
because a demo used it. If it is not in the promise, it is in the list of limits.

To check: read `docs/LIMITS.md`, then run your program. A page that claims more
than the binary does is a bug in the page.

## 2. The example is the invitation

We do not ask anyone to trust a claim about the language. We show a program that
runs.

Every example in `examples/` is executed by the build on the interpreter and on
both native backends, and the outputs are compared. An example a backend cannot
build is reported and counted in `bench/examples-parity.json`, never skipped
quietly, and a disagreement between backends fails the build.

That is why an example is written to be run, not to be read: it carries its
output, and the build checks the output it claims.

To check: `python3 bench/examples_parity.py --check`.

## 3. Accuracy before the number

Nothing numeric is published before it is measured, and the machine that
measured it is named.

`BENCHMARKS.md` says so at the top of the page: every number in it was measured
on the sandbox this project is built in, and nothing is estimated or
extrapolated from a different machine. The scoreboard is not typed by hand:
`bench/score.py` writes `docs/SCOREBOARD.md`, and the build fails when the
committed page is not what the generator produces from the tree at HEAD.

A number with no artifact behind it gets deleted, not re-quoted or reconciled by
hand. When two artifacts disagree, we say which two and why, instead of picking
the friendlier one.

To check: `python3 bench/score.py --check`.

## 4. Speed is not an excuse

If quality breaks, the speed was worth nothing.

The fast path is the one that has to earn it. The Cranelift backend compiles a
typed subset of the language, and a program it cannot compile is refused with a
message naming the call, never silently reinterpreted. The interpreter is the
slower path and runs the whole language, which is why it is the one that decides
what the language means.

The same rule applies to the work around the language. A failing case in the
permission corpus carries a marker and prints what it is, so the suite can stay
green without the gap disappearing from the record. A target with no archive
built for it is not offered on the install page. Nothing ships because it is
late.

To check: `.github/workflows/ci.yml`, and what each job in it actually runs.

## Where they meet

These rules do not always agree. A faster backend that refuses more programs is
rule 4 losing to rule 1; a new page that describes a feature the binary does not
have is rule 2 and rule 3 both broken. When they conflict we stop and write down
which one gave way, and why, rather than settling it quietly.
