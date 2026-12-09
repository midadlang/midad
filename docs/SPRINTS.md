# Sprints

The numbers in this log are the numbers as of the sprint that measured them, and
they are left as written. The current values live in the generated pages:
[../BENCHMARKS.md](../BENCHMARKS.md), [SCOREBOARD.md](SCOREBOARD.md),
[BUILTIN-SUPPORT.md](BUILTIN-SUPPORT.md) and [DIAGNOSTICS.md](DIAGNOSTICS.md).

## Checklist for every change

Before a change is called done, in this order:

1. `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`, then both again with `--features midad/native-handlers`.
2. The health check, a local step with no account or service: `npm install unshit` once in a scratch directory, copy the tree there without `target/` and `.git/`, then `npx unshit score .` and `npx unshit scan . --no-cache`. Record the score and any new finding next to the change. unshit reads TypeScript best; on this Rust tree its useful output is the size and import-cycle findings (baseline Dec 5, unshit 0.11.1: 99/100, nine warnings: eight oversized files and one runtime/vm import cycle).
3. A measured before and after for any speed claim, same session, with the table in BENCHMARKS.md updated.
4. CHANGELOG and this log updated, then a push.

Work is organised in sprints. A sprint starts from a round of feedback, and every
item is reproduced before it is built: a claim that cannot be reproduced is
recorded as such rather than fixed on faith. The `Source` column says where an
item came from, so a fix is never attributed to the wrong round.

`his tester` means the item came from the owner's feedback round, which is
written by him after testing with another assistant on macOS. `own` means it was
found here while reproducing the list: the friction the tester would hit next.

Status values: `shipped`, `building`, `planned`, `not reproducible`.

### 0.2.2 shipped, three ways past a grant closed (Dec 6)

0.2.2 went out as five crates plus four release archives, tagged at `76cf59d`
after `ci` and `pages` reported success on that commit, which is the rule 0.2.1
introduced. `midad` 0.2.2 is on crates.io, published 09:16:25Z.

It closes three holes that 0.2.0 and 0.2.1 shipped, all in one family: a check
that held for a literal path and not for a name that pointed somewhere else.

- A directory grant decided a target that did not exist yet by resolving its
  parent and keeping its own name, so a symlink standing at that name stayed
  inside the grant as text and the write landed on its target.
- `persist:` had the same shape twice: the state file was loaded from whatever a
  symlink pointed at, and `persist()` wrote `<path>.tmp`, a name no grant covers.
- A route answered by a compiled handler spent no steps, so one request to a loop
  that does not end held the runtime every other request waits for.

0.2.2 also anchors a relative grant and a relative path to the directory of the
`.md` file, so a grant cannot mean something different depending on where the
process started, and `midad run` now prints the warnings `midad check` prints.

The lesson from the third hole is the lesson from A3 and A6 in 0.2.1 again: the
limit was enforced in the interpreter and not in the compiled path, and the
parity suites compare answers rather than budgets. Every hole in this family has
been a lane that was not covered, not a rule that was wrong.

### 0.2.0 shipped, 0.2.1 cut for the holes in it (Dec 6)

0.2.0 went out as five crates plus four release archives, tagged at `ce09b29`.
Two things were wrong with how it went, and both are fixed in 0.2.1:

- **It was published before its CI finished.** The release was created at
  02:20:14Z while the `ci` run on `ce09b29` was still going, and that run failed
  at "the published page is the export of site.md". A tag that races its own
  verification tells a user the artifact is checked when it is not. From 0.2.1
  on, the tag is created only after the `ci` run on the exact commit reports
  success, and the run id goes in the release report.
- **The artifact carried three live permission holes.** An independent verifier
  reproduced them with the downloaded 0.2.0 binary, so they are facts about what
  was published, not about main:

| hole | what it did in 0.2.0 | fixed in |
| --- | --- | --- |
| A4 `static:` | `static: "/"` with no filesystem grant served `/etc/passwd` (1775 bytes) while `midad check` said ok | `83daf4e`, E0305 |
| A5 `db` | a `db` grant did not bound the connection: `ATTACH DATABASE` created a database outside the granted path | `9a098ae` |
| A3 native grants | a symlink at a granted path was followed for `fs_write` in a compiled binary | `38e0bd4` |
| A6 directory grants | a directory grant whose directory is a symlink covered the target tree | `26e0c44` |

The interpreter was correct on A3 and A6; the native backends and the `db` layer
were not. That asymmetry is the lesson worth keeping: a rule enforced in one lane
is not a rule, and the parity suites only compare answers, not refusals.

0.2.1 also carries the recounted scoreboard (`72243fb`: 91 codes, 561 tests,
86/100) and drops `midad-bench` from the release, because a public crate with no
user is a liability rather than a feature.

### Cookies and sessions in the framework (Dec 5)

`lib/midad-web/session.md` adds the piece issue #3 asked for next: `cookie(req, name)` parses the `Cookie` header (a value may contain `=`, so only the first one splits name from value), `set_cookie(...)` builds a `set-cookie` header with `HttpOnly` and `SameSite=Lax` always on and `Max-Age`/`Secure` when asked, `sign(secret, sid)` answers `sid.<hmac>` over `crypto.hmac_sha256`, `verify(secret, value)` answers the id or none, and `fresh(created, max_age)` checks the age through `time.now()`. The signature compare walks the whole string, and a malformed or wrongly signed cookie answers none rather than failing the request. Five tests in `crates/midad-core/tests/session.rs`, which read the module file itself.
Next: a request id and a request log line in the server, which is the other open item in that issue.

## Sprint 1

Goal: clear the first feedback round, macOS first, without breaking any path.

| # | Item | Source | Status | What shipped |
|---|------|--------|--------|--------------|
| 5 | `ffi_calls_libm` named Linux shared objects, so the FFI test could not run on macOS | his tester | shipped | The test picks its libraries per OS: `libSystem.B.dylib` for both calls on macOS, `libm.so.6` and `libc.so.6` elsewhere. Passes on Linux; **not run on a Mac from here**. |
| 2 | `midad-web` `validate.check_int` rejected every JSON integer | his tester | shipped | `check_int` compared `type_of(x)` with `"number"`, which `type_of` never returns. It checks `"int"` now: `3` passes, `3.5` is refused, a numeric string still parses. Fixed in the library and in both example apps' copies, with the CI copies check green on the final commit. |
| 1 | Multi-line list, map and call arguments; one-line `if`/`else` | his tester | shipped | A statement now spans lines while a `(` `[` or `{` is open, so a literal or an argument list can be written one item per line, and a trailing comma is allowed. An unclosed bracket says which bracket and what closes it (E0101). `if (c) { a(); } else { b(); }` runs the else branch, and `else if` chains work. Tested on the interpreter, the C backend and Cranelift. |
| — | `midad fmt` pulled continuation lines back to the left margin | own | shipped | Found while reproducing item 1: the formatter indented a multi-line literal as if each line were a new statement. It now indents a continued list, map or call one level deeper than the statement and puts the closing bracket back at the statement's level. |
| 4 | `for`/`if` inside html templates, `midad run --watch`, `midad fmt .` for a project | his tester | shipped | All three are in. `midad fmt .` formats every `.md` under the directory and leaves `.git`, `target` and `node_modules` alone, with `--check` and a summary line. `midad run --watch` runs the program as a child process and re-runs when a `.md` file next to it or `midad.toml` changes, and a broken program keeps the watcher alive. Templates take `if`/`else` and `for name in list`, indentation as the nesting, a boolean-only condition, the loop variable scoped to its body and `any` like the language's own `for`. Both are interpreter-only until the plan becomes an instruction list (row below): a native build refuses such a template by name instead of rendering something different. |
| — | The native template plan is still flat, so a template that branches or loops is refused on both native backends | own | planned | The remaining half of item 4, found while building it. `plan` has to become an instruction list (`Lit`, `Hole`, `JumpIfFalse`, `Jump`, and a back-edge for `for`) and the C and Cranelift backends have to emit real branches and loops, with `four_paths.rs` proving the three paths agree. Until then the refusal is the contract. |
| 3 | Native parity for state, routes, commands, imports, `split`, `join`, `keys`, plus a memory strategy for the C backend | his tester | planned | Reproduced first, and most of the claim does not hold: `state`, `imports`, `split`, `join` and `keys` already build and run natively on both backends. The real gap is routes and commands, and the C backend's memory. Plan below. |

Parked, not on `main`: the language-server project overlay (`load_with`) sits on
branch `lsp-wip`, because the LSP work is paused and `main` stays as it is. The
server that ships now (`crates/midad-lsp`, `docs/EDITORS.md`) does that splice in
its own crate, so the overlay is superseded rather than needed: nothing in
`midad-core` had to change.

## Sprint 2

Goal: the owner's second feedback round from the macOS tester, reproduced first,
then built. Order is his: (1), finish (2), (4), (3), then (5) as a design only.
v0.1.2 closes the part that ships: (1), (2), (4).

| # | Item | Source | Status | What shipped |
|---|------|--------|--------|--------------|
| 1 | `native.rs:130` asserted the ELF magic on an object file, so `aot_object_compiles_and_exports_entry` failed on macOS, where Cranelift emits Mach-O | his tester | shipped | Reproduced by reading the test: it compared the first four bytes with the ELF magic on every target. The header check is per target now (`MH_MAGIC_64` on macOS, ELF elsewhere) and the length is checked before slicing, so a short object cannot panic the assertion. Passes on Linux; **not run on a Mac from here**. |
| 2 | html control flow: loops, then the native instruction list and parity | his tester | shipped | The instruction list landed: one traversal compiles a template to `Lit`/`Hole`/`JumpIfFalse`/`Jump`/`Iter`/`Next`, the interpreter runs it, the flat plan the native backends read is that list without control flow, and the marker-character trick `plan` used is gone. Six tests pin the list's shape (targets in range, a loop's back edge inside its own body, expression order). `if`/`else` and `for name in list` render on the interpreter (Sprint 1, item 4). The C half of the native work landed: the C backend emits the instruction list as C (one buffer, a real `if`, a `for` over the list's items, labels for jump targets, the loop variable assigned where the body starts so the back edge re-assigns), and `four_paths.rs` proves the interpreter and the C backend render the same bytes for a template with a loop, a nested `if`/`else` and an empty second call. It also caught three bugs on the way: template literals were registered only for templates without control flow, two calls to one template emitted duplicate C labels, and the loop variable was never assigned the current item. A native build now also refuses a hole map whose key does not name the variable of the same name, which it used to ignore. Cranelift landed after it: the same instruction list emitted as blocks, the output buffer as each block's parameter, a loop keeping its list, index and item in locals. `four_paths.rs` now has rows for a loop with a nested `if`/`else`, nested loops, a loop over numbers, a raw hole in a loop and a loop over an empty list, with no refusal allowed on any path. Two bugs fell out of that work: a string literal written inside a template expression failed the C build (its literal table covered the template's text but not its expressions), and the C backend's own memory growth on repeated renders is the known `c_runtime.h` never-frees item, not a template problem. A native loop binds a string, number or float: the native subset has no dynamic values, so a loop over a list of lists is refused by name. |
| 4 | `midad-web`: middleware state in a shared `req["ctx"]` that an imported handler can read; `request.query(req, name)`; `application/x-www-form-urlencoded` bodies so an HTML form works without JavaScript | his tester | shipped | All three reproduced. A `before` block's declarations lived only in the route's scope, and a route answered by a handler receives only the request, so the state could not reach it; `req["ctx"]` is now filled after every `before` block and exists empty without middleware. `request.query` did not exist and does now. Every non-empty body was parsed as JSON, so a form post answered 400 "invalid JSON body" (a test proved it: the same request answered 400 before the change and 200 after); a urlencoded body is now parsed into the same `req["body"]` map, and any other type is refused with a message naming the two types the server reads. |
| 3 | Native commands: `build --native-all` emits `main(argc, argv)` dispatching to each `command:NAME`, then a per-request / per-loop-body arena in the C runtime | his tester | half shipped | Reproduced: both backends refused a program with commands. The C backend builds them now: `main(int argc, char **argv)` dispatches on `argv[1]`, `args` is the words after the command name as a list of strings, only that command runs, and an unknown name prints ``unknown command `x` `` and exits 2, which is the interpreter's behaviour. `commands_dispatch_like_the_interpreter` holds it to that. Cranelift builds them too: each command body is compiled to a function taking `args`, and the generated C main dispatches on `argv[1]` to it, with `midad_rt_args_from` building the list from the process arguments; `commands_dispatch_like_the_interpreter_on_cranelift` holds it to the interpreter on all four cases. The memory half shipped as item 6: `c_runtime.h` counts references now, so a long-lived native server holds what it is using rather than everything it ever made. |
| 6 | C-backend memory: reference counting in the C runtime, and an emitter that owns incref on copy and decref on overwrite and scope exit | first item after v0.1.2 | shipped 2026-12-04 | Peak resident memory of the template workload was linear, 16.7 MB at 100,000 renders, 32.0 MB at 200,000, 62.6 MB at 400,000, because the C runtime allocated and never freed. The runtime counts references now: every string, list, map and option payload carries one, a variable, list slot, map slot or state cell that keeps an object takes its own, and a statement that allocates gives its temporaries back when it ends. A `split` piece is a view into its source, so the pieces share one block that holds the source string; a list of pieces is flagged and moved out of the block before it grows. Returns retain across the release of the function's scopes and hand the value to the caller's pool; `par` compiles the counts atomic. The same three counts are 1.6 MB, 1.6 MB and 1.6 MB, with the runtime's counter at zero live objects on exit. Time did not regress: on medians of five alternating runs of the old and new runtime, `s1` went 76.6 ms to 61.6 ms and the template row 66.3 ms to 58.5 ms, and the workloads that do not allocate per iteration did not move. Found on the way, both older than this change: the C backend evaluates operands and call arguments right to left where the interpreter and Cranelift go left to right (visible when a call reads and writes `state`, `/tmp` evidence in the sprint notes), and `upper`, `lower`, `trim`, `contains` and `replace` were emitted by the backend with no definition in the runtime header, so cc failed on a program the interpreter runs. `trim`, `contains` and `replace` are defined now; `upper` and `lower` are refused by name, because the interpreter maps all of Unicode and the C runtime carries no case tables. |
| 5 | Persistence beyond JSON: an embedded SQLite option (`persist: "sqlite://app.db"`, or a `db` builtin) | his tester | design written | A design question, not a bug: it needs a dependency, a binary-size decision, and a native-backend answer. `docs/SQLITE.md` is the design: the two surface options, parameterized queries only, transactions, what each backend does, a `db:` permission, and the sequencing (SQLite, then `lib/midad-db`, then an ORM after user-defined types). Nothing built; the open decisions are listed there for the owner. |

## Sprint 3 (candidates, nothing started)

Order is the owner's and nothing here is built until he says so.

| # | Item | Source | Status | What it is |
|---|------|--------|--------|------------|
| 1 | An embedded SQLite option (`persist: "sqlite://app.db"`, or a `db` builtin) | his tester | design only | Needs a dependency, a binary-size decision and an answer for each backend. `docs/SQLITE.md` is the design; building it is his decision. |
| 2 | A thin `lib/midad-db`: parameterized queries, transactions, migrations, written in midad | his voice question about an ORM | after 1 | A library over the SQLite builtin, not a language feature: no schema mapping, no identity map. |
| 3 | A full ORM | his voice question about an ORM | after user-defined types | Blocked on the language rather than on effort: an ORM needs user-defined types and collections that are not `any`-typed, so it comes after both. |

The owner asked (voice) whether to build a separate ORM for midad, in parallel or after finishing the language. The answer given: no full ORM now. The order is the SQLite builtin, then the thin `lib/midad-db`, then an ORM once user-defined types exist; only a design doc runs in parallel. `docs/SQLITE.md` carries that sequencing, the parameterized-query and transaction rules, how each backend would run it, and user types as the prerequisite for anything ORM-shaped.

What did not reproduce: nothing in this round. Every item named a real gap, and
the reproduction for each is in the row above. The one correction is scope, not
existence: item 2's interpreter half already shipped in Sprint 1, so what is left
is the native half alone.

## Process

- A sprint's backlog is the owner's next feedback round plus what reproduction
  turns up here.
- Every item is reproduced first, with the exact diagnostic or the exact wrong
  output recorded, before a line of the fix is written.
- Nothing is pushed without the full suite and `cargo clippy --workspace
  --all-targets -- -D warnings` passing on the same tree.
- A release closes a sprint: v0.1.2 is the release for sprint 1.

### Item 4, the open part: control flow in html templates

What exists today. A template compiles to `Node`s (`html.rs`), and one traversal
(`render_with`) feeds three consumers: `render` for the interpreter, `holes` for
the checker, and `plan` for the C and Cranelift backends. `plan` is a flat
sequence of escaped literal text and hole positions, which the two native
backends emit as one `concat` chain. There are no conditionals and no loops, and
`docs/LIMITS.md` says so on purpose.

Why it is not a parser fix. A flat concat chain cannot express "these nodes only
when the condition holds" or "these nodes once per item". Adding control flow
means the plan stops being flat, and the two native backends have to emit real
branches and loops, or the feature exists on the interpreter only and the three
paths disagree. That is the decision to make first, not the syntax.

Proposed shape:

- Syntax follows the template's own rule, indentation is the nesting, so no
  braces: `for item in items` on its own line, its children indented under it,
  and `if cond` likewise, with an optional `else` at the same indentation.
  `@for`/`@if` prefixes were considered and rejected: nothing else in a template
  needs a marker, and `for` cannot be confused with an element name because
  element names never contain a space.
- `Node` gains `For { var, list, body }` and `If { cond, then, els }`. The loop
  variable is a list element, so it is `any` inside the body, the same rule as
  `for x in xs` in the language; `at`/`int`/`str` casts still apply.
- The checker binds the loop variable for the holes inside the body instead of
  treating it as an unknown name, and the condition is checked like any other
  expression.
- `plan` becomes a short instruction list (`Lit`, `Hole`, `JumpIfFalse`,
  `Jump`, `LoopStart`, `LoopEnd`) and `render_with` interprets it, so the
  interpreter and the plan stay one traversal. The C backend emits the obvious
  `for`/`if` over the same instructions; Cranelift emits blocks and a
  back-edge. Both already build loops for `while`, so this is the same machinery.
- First increment: `if`/`else` only, with the instruction list in place and
  identical bytes proven on the interpreter, C and Cranelift by
  `bench/examples_parity.py` plus a four-path test. Loops follow in a second
  increment, reusing the list.

Risk: the plan change touches every template in the examples and the site, and
a mistake shows up as different bytes on one backend, which is the failure mode
this project cares about most. So it goes in as two increments, each with the
parity check run before anything is pushed.

### Item 3, reproduced: what is actually missing

Run against the current binary, each as a whole-program native build on both
backends:

| Shape | C backend | Cranelift |
|---|---|---|
| `state` declaration and mutation | builds, prints `1` | builds, prints `1` |
| two files with `imports:` and a cross-module call | builds, prints `6` | builds, prints `6` |
| `split`, `join`, `keys` | builds, prints `2 / a-b / a` | builds, prints `2 / a-b / a` |
| routes or commands (`examples/todo_api.md`) | refused: a native build runs exec and functions only, and cannot serve HTTP | refused: a whole-program native build covers exec and functions, not routes or commands |

So five of the seven named items are already done and stay as regression tests
rather than work. What is left, honestly scoped:

1. **Routes and commands in a native binary.** Two very different things sit
   behind that one word. A *command* is a function the CLI dispatches on an
   argument, which a native binary can do: `midad build --native-all` could emit
   `main(argc, argv)` dispatching to each `command:NAME` body, the way it already
   emits `main` for `exec`. That is a contained increment. A *route* is an HTTP
   server: a native binary can serve, but that means a socket implementation in
   the C and Cranelift output (listener, request parsing, response writing, the
   same behaviour on both), which is a project of its own and should not be
   smuggled in under "parity".
   Risk: the C backend generates one function per program today, so dispatching
   means an argument table and one function per command, and the parity test has
   to compare `midad run x.md serve` against the native binary for each command
   or the two drift.

2. **Memory in the C backend.** Shipped: the runtime counts references, so the
   native runtime frees what it made. `docs/LIMITS.md` states the model.
   The strategy worth building is not a garbage collector. A *command* run is one
   short-lived process, so its memory ends when it exits; the honest fix for a
   long-running native program is a documented arena per request or per loop
   body. That changes the runtime's contract, not just its internals, so it needs
   the owner's decision before code.

Recommended order: commands in a native binary first (contained, testable
against the interpreter), then the memory decision, then routes only if serving
from a native binary is wanted at all, since the interpreter already serves.

### Item 4, html control flow: the first thing to change

Reading the renderer for the increment turned up one blocker that has to be
settled before any syntax is added, and it is worth writing down rather than
discovering halfway through:

`render_with` is the single traversal behind `render`, `holes` and `plan`, and
its callback evaluates an expression **to a `String`** (`F: FnMut(&Expr, bool) ->
Result<String, String>`). A hole only ever needs text, so that was enough. A
condition cannot be branched on through it: by the time the callback returns, the
value has already been turned into text, and `"false"` is a non-empty string.

So increment one is not "add `if` to the node enum". It is:

1. Widen the callback to return the runtime's `Value` (`Result<Value, String>`),
   and convert to text at the two places that need text: a hole (with escaping)
   and an attribute value. The interpreter's closure then returns what it already
   has instead of formatting it first; `holes` returns a dummy value, since the
   checker only needs the expressions; `plan`'s marker trick keeps working
   because it formats the value it is given.
2. `Node::If { cond, then, els }`, the indentation-based syntax, and a truthiness
   rule that matches the language: only `bool` is a condition, anything else is a
   check-time error, not a silent "non-empty is true". That rule is the reason
   the checker has to see the condition, so `holes` becomes `sites`, returning
   holes and conditions together.
3. `plan` refuses a template with control flow (a clear `Unsupported`) until the
   instruction list lands, so the interpreter can gain `if` without the two
   native backends silently rendering something different. That is the same
   contract the backends already use for shapes they do not cover.
4. Increment two: `plan` becomes the instruction list (`Lit`, `Hole`,
   `JumpIfFalse`, `Jump`) and both backends emit branches; then loops, which add
   a back-edge.

Point 3 is what keeps the promise: an interpreter-only `if` is a feature the
native paths refuse loudly, not a divergence. It is also the reason to do this in
two pushes rather than one.

Steps 1 and 3 are done (`if`/`else` renders on the interpreter, `plan` refuses a
branching template). Loops are done too, on the interpreter: the render callback
now carries local bindings, `sites` reports the names each expression sees, and
`Node::For` is walked by the checker, the specializer and the project overlay.
What that took, found while reading for it:

- The render callback takes an expression and nothing else, so a loop body
  cannot see the loop variable: there is nowhere to put it. The callback has to
  accept local bindings (`FnMut(&Expr, &[(&str, Value)])`), and the interpreter's
  closure pushes a scope for them around the evaluation. `render_node` then
  carries the bindings down, pushing one per item.
- The checker has the same gap from the other side: `holes` returns expressions
  only, so a hole that mentions the loop variable would be reported as an
  unknown name. `holes` has to become `sites`, returning each expression with
  the names bound where it appears, and `check.rs` pushes those before checking
  it. That is the same change `if` needed for conditions, which is why it is one
  piece of work rather than two.
- The loop variable is one element of a list, so it is `any` inside the body,
  exactly like `for x in xs` in the language: `int(x)`, `str(x)` casts still
  apply. No new typing rule, and worth stating in the docs when it lands. It is
  stated in SPEC.md and LIMITS.md now.

What is left is step 4, and it is the whole of the native side: `plan` becomes
the instruction list and both backends emit the branch and the back-edge. The C
backend's `html` arm currently returns one nested `mx_concat(...)` expression
from inside `expr`, so it has no statement context to put a branch in; the
template has to be lowered to statements appending to a local buffer, and
Cranelift needs the same shape with blocks. That is one coherent change with
`four_paths.rs` proving the paths agree, not a small addition.

Decisions taken while reading for it, so the next change starts from them:

- **The literal text has to keep coming from `html.rs`.** A backend that walks
  `Node`s itself would have to rebuild open tags, attributes, escaping and void
  elements in C, which is the drift the one-traversal rule exists to prevent. So
  `render_node` becomes an emitter: it calls a sink with `Lit(text)` or
  `Hole { raw, site }`, and `render` becomes the sink that concatenates. One
  traversal, three consumers, exactly as now.
- **Ops, with patched targets.** `Lit(String)`, `Hole { raw, site }`,
  `JumpIfFalse(target)`, `Jump(target)`, and a loop pair: `Iter { site, var }`
  pushes (list, index) and jumps past the body when empty, `Next { start, var }`
  advances and jumps back. Targets are patched after the body is emitted, so the
  op list is flat and a backend can walk it once.
- **C emission shape.** One `MxStr *` buffer per template call, appends through
  `mx_concat_own` (it checks the refcount, so a buffer only this local holds is
  appended in place), `if (...) { ... }` for a branch, and
  `{ MxList *l = ...; for (long i = 0; i < l->len; i++) { MxVal x = l->items[i]; ... } }`
  for a loop, with the loop variable registered as `Cty::Val`. Statements are
  emitted into `self.out` from inside `expr`, which is sound because every caller
  writes its own statement after the call returns.
- **One caveat to document, not hide.** A template rendered this way evaluates
  its holes before the rest of the expression it appears in, so a hole with a
  side effect could run in a different order than on the interpreter. The
  interpreter's order is the definition; if `four_paths.rs` catches a case, the
  answer is to refuse that shape in the C backend, not to change the
  interpreter.
- **Cranelift is the larger half.** Its strings are refcounted runtime values and
  a loop needs real blocks and a phi for the buffer, so the C backend lands
  first; until Cranelift follows, `agree_where_supported` is the honest contract
  there, and it already allows a backend to refuse by name.

### Item 7, native routes: what the words can mean, and the first increment

`midad build --native-all` refuses a file with `route:` blocks by name today, and
the refusal is the right answer until a native binary can actually serve. Two
different jobs sit behind "native routes":

1. **A native binary that serves.** The executable listens, parses HTTP, matches a
   route, runs the handler and writes the response. Everything the Rust server
   does (`crates/midad-cli/src/serve.rs`) has to exist in generated C, and again in
   the Cranelift runtime, or the two native paths disagree with each other. That
   is a project, not an increment: listener, request parsing, keep-alive, headers,
   JSON and urlencoded bodies, static files, the busy path, and the same bytes out
   for the same request.
2. **Native handlers in the server we already have.** The Rust server keeps the
   HTTP; handler bodies are compiled and called through a C ABI. Smaller, but it
   needs a `Value` <-> `MxVal` bridge across the library boundary, a per-call pool
   discipline (the C pool is thread-local, so the boundary has to drain on the way
   out), a new dependency to load the library, and a permission story for a
   handler that calls `fs_read` inside the host process.

What both need, and so what the first increment is: **one route handler compiled
to a C function with a settled ABI** (`MxMap *handler(MxMap *req)`), plus a test
that puts the same request through the interpreter and through the compiled
handler and compares the response byte for byte. That is testable without a
socket, it is what a native server would call, and it measures something real:
handler time per request, interpreted against compiled.

The limits to write down when it lands: a handler is in the native subset, so one
that needs a shape the subset does not carry is refused by name rather than
compiled to something else, and permissions stay baked into the binary, so a
compiled handler cannot read a file the program did not declare.

### Item 8, evaluation order and the discarded container: shipped

Two divergences that predate the reference-counting work, both found by running
the same program on both paths and comparing what came out:

- **Operand and argument order.** C leaves the order of binary operands and call
  arguments to the compiler, and gcc evaluates them right to left; the
  interpreter goes left to right. `return cur + swap_state() + cur;` printed
  `startstartstart+` interpreted and `start+startstart` compiled, and two calls
  printed their lines in the other order. The C backend now pins an operand or an
  argument that contains a call into a statement expression, in written order;
  `&&` and `||` keep C's sequencing so short-circuiting survives. Cost measured
  at none: `heavy` 678 ms before, 675 ms after, medians of five alternating runs.
  `four_paths.rs` holds all three paths to the interpreter's order now.
- **A discarded container.** `push(xs, x)` and `put(m, k, v)` answer a new
  container interpreted, so a bare statement leaves the original alone; the C
  runtime grows it in place. Refused by name, with the fix in the message. The
  churn test in `c_backend.rs` was itself written that way, which is the evidence
  that the shape is easy to write by accident.

### Item 7, first increment: the handler ABI, shipped

A route answered by a named handler now compiles to `MxMap *mx_route_<handler>(MxMap *req)`
in the C backend, with the caller owning both maps and the runtime draining what
the call made. Inline-body routes and handlers of another shape are refused by
name. Two builtins had to grow for a handler to be writable at all: `get`, `has`
and `keys` accept a map held in a dynamic value (`req["params"]`), and
`respond(status, body)` builds the response map.

`a_route_handler_is_callable_through_the_c_abi` compiles the generated C with a
driver that fills the request map the way the server does and compares the
answer with the interpreter's for the same request: `200` and `42|x|5`.

Measured, 200,000 requests, each building the request map, calling the handler
and reading the body length (medians of three runs, same box):

| path | total | per request |
| --- | --- | --- |
| interpreted handler | 308 ms | 1.54 us |
| compiled handler through the ABI | 84 ms | 0.42 us |
| Go, same work | 80 ms | 0.40 us |
| Node, same work | 23 ms | 0.11 us |

The compiled handler is 3.7x the interpreter and level with Go. The first
measurement was 164 ms; the per-request map cost was the gap, so a map's three
arrays became one allocation and a new map starts at 16 slots with only the
occupancy bitmap zeroed: 160 -> 113 -> 84 ms, with the handler alone (a reused
request map) at 48 ms. Node stays ahead because V8's object literals are cheaper
than any map here.

That measurement decides the design question the way the sprint notes framed it:
the handler is now callable, so the choice is where the HTTP lives, not whether
the handler can be compiled. Both designs can use this ABI as it stands. What the
number does not yet say is what a served request costs end to end, because
nothing here listens.

## Sprint: native handlers in the existing server

Decision (delegated to the lead): no second HTTP stack. The server stays the
Rust one; a route that names a handler can be answered from a compiled library.

What was built: `emit_library_c` and `build_library_c` produce a shared library
of the program's functions and route wrappers with no `main`. A C bridge
(`c_lib.h`) lets the host build a request map and read the response map, and
`mx_trap` jumps back to the entering call in a library instead of calling
`exit`. `Runtime` gained a `RouteBackend` hook that `handle` consults after the
`before` blocks; `midad-cli` implements it with `libloading` behind the
`native-handlers` feature. Before, the C backend accepted `fs_read: ["*"]` and
compiled unbounded access; every C build refuses it now.

The first native handler served a real request through the real server: `GET
/links/42?q=x` returned `"42|x|4"` byte-identical to the interpreted server,
and the integration test holds nine requests to that.

Measured end to end (one vCPU, client on the same core, three runs): the tiny
handler does not get faster (8.4 us compiled vs 8.0 interpreted, Go 8.9, Node
10.2) because the request is the HTTP stack and the bridge copy costs about what
the interpreter spends on three lines. The gain is for real work: a
20,000-iteration handler is 3,551 us interpreted, 62 us compiled, Go 41, Node 156.

Open: `state:` programs are refused; a deep recursion in a handler runs on the
server's worker stack, which has no depth cap like the interpreter's; not run on
a Mac; the per-request bridge copy is the next cost to cut (a handler that reads
only two request fields still copies the whole request).


## Sprint: native request path (Dec 4)

Goal set by Mohamed: faster than Node and Go on the tiny-handler request path.

Done: native handlers take borrowed request slices and reuse five per-thread
maps and a bump arena, so there is no per-request `req` map build and no second
copy. Interpreter fallback is unchanged. Parity test grew to twelve requests
(prefix route, headers, `put` on `req`).

Measured (one vCPU, 50k keep-alive requests, three interleaved runs, us/req):
midad native 7.0 (was 8.4), midad interpreted 8.0, Go 8.6-8.9, Node 10.0-14.1,
hyper floor 5.3, C blocking floor 4.4.

Where we still lose: to the bare hyper and C floors, by about 1.7 us, which is
the server's own work around the handler (method/path strings, query and header
maps, body collect, response JSON, a mutex). Interpreted midad is not faster
than Go by much (8.0 vs 8.6-8.9) on this row. Go's handler here reads an empty
body as length 0 and midad's prints 4, a difference in the test handlers, not in
the cost. Not measured: more than one core, larger requests, a Mac.

Next: the server's own per-request allocations.

### Measured and rejected: skipping the header map (Dec 4)

Upper-bound experiment on the native tiny route: stop building the request
header map altogether (not shippable, it breaks handlers that read headers).
Three runs: 7.1, 6.9, 6.9 us/req against 7.0 with it. The map is not where the
remaining 1.7 us over the bare hyper server goes, at least for a client that
sends a few headers, so no change was made and the experiment was reverted.
A client sending many headers (a browser sends about ten) was not measured and
would cost more; that remains untested. The remaining gap is spread across the
lock, the native call, the reply read and the JSON response, and was not
profiled further.

### Browser-sized headers measured (Dec 4)

Ten-header request: native 15.2-15.7, interpreted 15.7-16.1, Go 20.2-20.4, Node
31-40 us/req. midad stays ahead of both. Table in BENCHMARKS.md. Open: lazy or
borrowed header map in the server (about 0.5 us at ten headers, not built).

## Sprint: large responses (Dec 4)

Measured first: 500-map, 45 KB response, interpreted 813 us/req, native 915,
Go 170, Node 140-217. Found: the response was serialised through a cloned
serde_json tree. Fix: write JSON text directly from the value (byte-identical,
unit-tested against the old path). After: interpreted 487, native 550.
Still losing to Go and Node by 2.3-3x; the cost is interpreter map building
(about 424 of 487 us) and, for native, copying maps back. Key interning or a
cheaper map representation is the next lever and is a larger change to `Value`;
not started.

### Native JSON write-out (Dec 4)

Compiled handler answers are written as JSON from the library's memory, no
interpreter values built. Big route: native 480 vs interpreted 619, Go 250,
Node 217-293 (slower session). Parity test has a `/rich` route. Per-construct
costs measured and in BENCHMARKS.md. Interning keys: estimated at about 12% of
an item, not built. Next: extend the bytecode VM to list/map literals, with the
tree walker as fallback and the parity tests as the guard.

## Sprint: bytecode path for collections (Dec 4)

Extended the VM to list/map literals, in-place collection calls, `respond`,
parameters and `return` in function bodies; tree walker stays the fallback and
the reference (`vm_disabled` now disables compiled functions too). 12 function
shapes run on both engines. Big route interpreted 619 -> 560 us/req (about 10%),
Go 255. The rest is allocation and the call path. Next candidates, unmeasured:
the name lookup in `call_user` per builtin call, and a shared representation for
literal strings and keys (a `Value` change).

### Borrowed keys in the native JSON write-out (Dec 4)

Compiled big route 490 -> 426 us/req. Per-construct costs on the bytecode path
measured (BENCHMARKS.md): about 85 ns per map key. Lever 1 (name lookup in
`call_user`) was looked at and not changed: the lookup is a hash of a short
name plus a string match, and without a profiler on this box I could not
isolate it, so I did not claim or ship a change. Open: a profiler run (perf is
not installed here), then literal-string sharing.

### Profile (Dec 4)

Sampling profile of the 500-map route: 36% allocator, 14% BTreeMap, 16% the
instruction loop, 4% call lookup. Lever 1 is settled (about 4%, not worth a
change). Arc<str> keys estimated at 8-10%, not built. Table in BENCHMARKS.md.

### Shared map keys, Arc<str> (Dec 4)

Prototyped in a scratch copy, then shipped because it cleared the 10% bar:
big route interpreted 549-561 -> 462-464 us/req (about 16%, 3 interleaved runs).
Compiled handlers unchanged (423-441 vs 424-437). All parity tests green.
Still behind Go (about 255) by roughly 1.8x interpreted, 1.65x compiled.
Open: static shared keys for the request map and `from_json`.

### Interpreter pool, small-map experiment (Dec 5)

Small-map experiment (a sorted Vec of Key/Value up to 24 entries, BTreeMap above): built and measured, no gain (interpreted 469 vs 463 us/req with Arc keys alone), not shipped. A malloc tuning run (no trim, large top pad) also showed nothing (462-466). Profile after shared keys: allocator about 25%, Arc drops 6%, BTree insert 9%, Value writes 22%.
Found by reading serve.rs: every request locked one interpreter, so extra cores did nothing for interpreted routes. Added a pool for programs without `state:` (see CHANGELOG). One vCPU here, so the speed-up itself is unmeasured; tests prove correctness (stateless answers stay separate, stateful counts stay exact).
Open: multi-core measurement needs a multi-core machine; native handlers still single interpreter.

### Constant literals (Dec 5)

Profile after shared keys showed per item: the `tags` list (list, Arc, two strings) rebuilt every iteration. Literal-only lists and maps are now built at compile time. Big route interpreted 386 -> 301 us/req (22%), Go 167, Node 210 in the same session. Tried and rejected: building the map from a pre-sorted entry list (temporary Vec plus a bulk build) was slower, 299 -> 337.
Left: the map node itself, `"item-" + str(i)` (three allocations), `Value::Str(String)` copies for string literals. Next lever to measure: a string literal that is cloned only to be appended to.

### String concat, push fast path (Dec 5)

Big route interpreted 380-444 -> 307-325 us/req; Go 262-266, Node 325-336 in the same session (the box was about 1.6x slower than the previous session, so only same-session rows compare). Native handler 427-457 -> 436-447, unchanged and now slower than interpreted on this route. A leaner map node was already measured and rejected (sorted Vec, no gain), so it is not repeated.
Next: why the native handler loses on map-heavy work (handle graph build plus write-back), and the hosted 4-vCPU benchmark for the interpreter pool.

### Hosted 4-vCPU benchmark (Dec 5)

One-off manual workflow `bench-hosted` (no schedule, no release, no credentials), run 47445461802. Interpreter pool, 4 workers vs 1: tiny 66k -> 89k req/s, 500-map 3.4k -> 6.1k. Against Go and Node on the same VM: tiny 89k vs Go 76k vs Node 25k; 500-map 6.07k vs Go 6.27k vs Node 4.71k. Zero errors in 40 measurements. Native handlers and stateful programs not measured (stateful scales only by design limit: one interpreter).

### Native write-back (Dec 5)

Profiled the compiled handler on the 500-map route with timers around each step: call 90 us, read-back to JSON 102 us, release 27 us. The read-back was the cost (a bridge call per value, a key vector per map). Moved the JSON writer into the library with a fallback to the old path for anything it does not write exactly. Compiled 254-270 -> 202-212 us/req (about 21%, same session, byte-identical body). Now level with interpreted (205-237), not ahead. Tests: 459 default, 462 with native handlers, clippy clean in both; `/rich2` added.
Not done: constant literals and concat fast paths in the C code (the handler call is 90 us), large request bodies, Go/Node re-measure in this session, route selection (not needed: native is no longer slower).

### unshit health check adopted (Dec 5)

Installed unshit 0.11.1 from npm (local, nothing published) and ran it on the tree: score 99/100, 9 warnings. Eight are `react/god-file` on oversized Rust files (native lib.rs 5,101 lines, runtime.rs 2,317, c_backend.rs 2,104, parse.rs 1,527, rt lib.rs 1,278, check.rs 870, cli main.rs 778, project.rs 768); one is an import cycle between runtime.rs and vm.rs (vm uses `runtime::Value`, runtime uses `vm::Instr`). Both are real but cosmetic: the large files are the known cost of big match-heavy modules and the cycle is inside one crate. Not fixed in this sprint. `structure` says NOT ASSESSED (45 of 97 code files graphed). The check is now step 2 of the checklist above. Two unshit problems found while doing it were filed on its repo (elbayoumi/unshit issues 29 and 30).

### Import cycle fixed, unshit re-run (Dec 5)

`Value` and `Key` moved out of runtime.rs into `value.rs` (re-exported from `runtime`, so the public paths are unchanged); vm.rs and html.rs import from `value`. The runtime/vm cycle is gone. runtime.rs 2,317 -> 2,146 lines. Tests 459 / 462 (native handlers) pass, clippy -D warnings clean in both. unshit 0.11.1 after: 99/100, 8 warnings (all oversized files, no cycle).
Oversized files are not split yet: each split must keep the four parity suites green and is done one at a time (next: parse.rs, then c_backend.rs).

### parse.rs split (Dec 5)

`parse.rs` (1,527 lines) is now `parse.rs` 565 plus `parse/block.rs` 297, `parse/block/stmt.rs` 513 and `parse/block/decl.rs` 172. Structural only: `BP`'s fields and methods are `pub(super)`, the two methods the parent module calls (`functions`, `type_decls`) are `pub(in crate::parse)`, and `block.rs` declares `mod decl; mod stmt;`. Kept `parse.rs` rather than `parse/mod.rs` so the change is one updated file plus three new ones and nothing has to be deleted on the remote (the upload route cannot delete). Tests 459 / 462 (native handlers), clippy -D warnings clean in both variants. unshit 0.11.1 after: 99/100, 8 -> 7 warnings, the parser is out of the list.
Next oversized file: c_backend.rs (2,105 lines), then the C handler path (constant literals and concat in the C code, large request bodies).

### c_backend.rs split (Dec 5)

`c_backend.rs` (2,105 lines) is now `c_backend.rs` 230 plus `c_backend/expr.rs` 302, `c_backend/builtin.rs` 481, `c_backend/stmt.rs` 370, `c_backend/analyze.rs` 314 and `c_backend/build.rs` 434. Code motion only: the `Emitter` methods are one `impl` per module with `pub(super)` visibility, the free analysis helpers are `pub(super)`, and the public build/emit functions are re-exported from `c_backend.rs` so the crate's API is unchanged. Tests 459 / 462 (native handlers), clippy -D warnings clean in both variants. unshit 0.11.1 after: 99/100, 7 -> 6 warnings.
Next oversized file: runtime.rs (2,146) and the native lib.rs (5,102) are the big ones left; then the C handler path (constant literals and concat in the C code, large request bodies).

### C handler path: one allocation per list, one per concat (Dec 5)

Four probe routes, each 500 items, compiled handler, 5000 requests, five interleaved rounds, one vCPU, same session: plain maps 133.1 us/req (median), maps + `"item-" + str(i)` 175.6, maps + `tags: ["a","b"]` 182.9, both 221.8. So the list literal cost about 50 us and the concat about 42 us per 500 items. Before the change the same probes read 129.0 / 170.3 / 190.4 / 239.7, i.e. 1.35x / 1.49x / 1.93x the control; after, 1.32x / 1.37x / 1.67x. The list cost fell about a third (one allocation instead of two: the items live inside the `MxList`, marked `inblk`), the concat slightly (`mx_concat_of` formats the value into the result instead of building `str(x)` first).
Text is unchanged: compiled and interpreted bodies for the four-feature route are the same md5. Tests 459 / 462, clippy clean in both variants.
Not done: the remaining 133 us of the control route (map construction and the request/response path), static shared list literals (needs a proof that a literal is never mutated in place, since `mx_push` does not copy on write), and large request bodies. This entry measured the interpreter pool; the route's current measurement is in [../BENCHMARKS.md](../BENCHMARKS.md).

### Integer text without snprintf (Dec 5)

`mx_fmt_long` replaces `snprintf("%ld")` in `str(i)` and in `mx_concat_of`. Probe routes, compiled handler, 5000 requests, five interleaved rounds, one vCPU: plain maps 135.0 us/req (median), maps + `"item-" + str(i)` 163.0 (was 175.6), maps + that + `tags: ["a","b"]` 200.1 (was 221.8). Against the control that is 1.21x and 1.48x, from 1.32x and 1.67x. Bodies are byte-identical to the interpreter's (cmp on a 33,781-byte response). Tests 459 / 462, clippy clean in both variants.
Next: the map literal's per-entry cost and the remaining 135 us of the control route, then large request bodies. Go is 128-135 on these routes in this session.

### Map literal slots at compile time (Dec 5)

`map_slots` (c_backend/expr.rs) repeats the runtime's FNV-1a and probe order, so a literal map is emitted as `mx_map_tmpl(n, slots, keys, vals, 16)` and the run-time put loop is skipped. Falls back to `mx_map_lit` for a repeated key, a non-literal key, or more than 11 entries.
Measured, compiled handler, 5000 requests, five interleaved rounds, one vCPU: 1-key maps 68.8 us/req (was 69.7), 4-key 105.7 (was 109.5), the full route 192.6 (was 200.1). About 4%: the per-key cost is value copies and the JSON writer, not hashing. First attempt emitted a truncated slots array when any key was not a literal and the parity test caught it (two keys silently missing from the body); fixed before anything was pushed.
Next lever, from the same probe set: the JSON writer sorts each map's keys with qsort at run time, 500 of those per request on this route. Then large request bodies.

### Smaller slot table for literal maps (Dec 5)

`map_slots` (c_backend/expr.rs) picks the table size from the entry count: 8 slots up to 5 keys, 16 up to 11, and `mx_map_tmpl` now takes the capacity so the runtime allocates and zeroes only what it uses. Before, a one-key literal map still got the 16 slots `mx_map_new` starts with.
Measured, compiled handler, 500 items, 5000 requests, three interleaved rounds, one vCPU, same session, against the run before this change: 1-key 68.6 -> 64.2 us/req, 2-key 82.3 -> 77.2, 3-key 104.1 -> 98.8, 4-key 125.3 -> 120.4, full route 192.6 -> 186.3. 4 to 6% on every literal map route, and the four-key map gained no more than the one-key map, so the cost was the allocation and the zeroing of the unused half rather than where the entries land. Bodies byte-identical to the interpreter's. Tests 459 / 462, clippy clean in both variants.
Where the per-map cost still goes, measured the same session: one 4-key map pushed 500 times in a loop answers in 68.8 us/req, the same maps built fresh 124.7, so about 56 of the 125 us/req is building the map. Go answers the same 4-key route in 86.5 and the full route in 168.6, Node the full route in 147.2.
Next: the request-scoped arena in the C runtime behind a flag, then large request bodies.

### Request arena in the C runtime (Dec 5)

With `MIDAD_ARENA=1` at library build time the handler's objects come from a per-thread bump arena (256 KiB blocks, size header before each allocation so `mx_realloc` can copy), and the call's objects go back in one step at the end of the call. Measured, compiled handler, 500 items, 4000 requests, three interleaved restarts, one vCPU, same session: 4-key route 149.3 / 149.1 / 149.0 us/req without, 117.1 / 117.0 / 120.1 with (about 21%); full route 234.7 / 234.1 / 249.2 without, 174.2 / 173.1 / 174.6 with (about 26%). Peak memory flat at 7.4-7.7 MB over eight rounds of 3000 requests. Bodies byte-identical; 459 / 462 tests with the arena on, clippy clean in both.
Two bugs found on the way: the reset was first put in `mx_ffi_end`, which the server's fast path never calls (it calls `mx_ffi_req_end`), so memory grew 230 KB per request and the route went from 41 to 4,700 us/req by 2000 requests; and the bridge's long-lived request maps plus the request-string block cache must bypass the arena, or a reset leaves them pointing at reused memory.
Next: the arena is off by default and only for a shared library with no `par`. Then large request bodies, and the same measurement against Go and Node on the identical routes.

### Request arena on by default (Dec 5)

The arena was gated behind `MIDAD_ARENA=1` because it was first measured on the 300 KB POST route, where it loses about 6%. It is worth much more on the response-heavy route, which is the one midad still loses to Go, so the default is flipped: a shared library with no `par` uses the arena, and `MIDAD_ARENA=0` keeps `malloc` for measuring. Same session, three interleaved rounds, one vCPU, 1000 requests per round, servers restarted between rounds: the arena was worth about 27% on GET /big; the 300 KB POST route 1388.6 / 1411.9 without, 1476.5 / 1495.6 with (about 6% the other way). The route's current measurement, with its conditions, is in [../BENCHMARKS.md](../BENCHMARKS.md). Bodies byte-identical, 40 suites green in both variants, clippy clean in both.
Next: the response writer, which is now the larger half of /big (about 75 of the 137 us; building the 500 maps is about 61 including dispatch).

### Request body parsed in the runtime (Dec 5)

The compiled path takes the body's raw bytes (`RouteRequest::body_raw`) and `mx_ffi_req_body_json` parses them once in the C runtime, with the old value-by-value walk as the fallback for text it does not accept. 300 KB POST body, 5000 objects, 500 requests, three runs, one vCPU: compiled 9.24 ms -> 5.37 ms, but the box was ~1.5x faster in the second session (interpreter 5.51 -> 3.50), so the like-for-like gain is ~9%. Same session: Go 3.06 ms, Node 1.22 ms, midad interpreted 3.50 ms.
Found on the way: releasing the parsed value after `mx_put` is a double free, because the pool owns the first reference; it aborted without the arena and corrupted silently with it. ASAN harnesses now live in the bench scratch (`jb.c` bridge rounds, `jt.c` parse timing).
Next: the server's `serde` parse is the cost both paths pay, so a route answered by a compiled handler should not parse the body in Rust at all. Then the readiness assessment and the demo.

### Body parsed once for compiled routes (Dec 5)

The route table now records which routes a compiled handler answers, and for those the server hands the body's bytes to the runtime unparsed; `handle_raw` parses them only if the compiled path declines, and a body that will not parse still answers 400. 300 KB POST, 500 requests, three runs, one session: compiled 5.37 ms -> 2.41 ms (about 2.8x like-for-like once the box's 1.25x slowdown is taken out), against Go 3.84 ms, Node 1.59 ms and midad interpreted 4.68 ms. First route where a compiled handler beats Go by a clear margin.
Caught before pushing: marking routes as compiled-served from the program alone made an interpreted server skip the body parse, so `req["body"]` was empty; the parity suite failed and named it. 459 / 462 tests, clippy clean both variants, unshit 99/100.
Next: the readiness assessment and the demo, then the response path for large answers.

### Readiness assessment (Dec 5)

`docs/READINESS.md` is the honest answer to "when can a real first project run on this": what works today (routes, templates with loops and branches, `static:`, multi-file imports, `time.*`, JSON, one-document `persist:`, checked integers, one static binary), what a site with a database and auth still needs, and what each missing piece would cost. Checked against the source rather than recalled: the builtin list in `runtime.rs` (56 builtins, no hash, no random, no uuid, no `http_post`), the `native:` FFI limit (at most three scalar arguments, so no buffer in or out, so libsodium and OpenSSL are out of reach), `serve.rs` (no per-request logging, 503 when every worker is busy, 500 on a handler error), and `docs/SQLITE.md` (design only).
The two blocking gaps for real accounts are randomness and hashing, both small builtins; the large one is the database, which is a decision before it is code. Estimate: about a week for accounts over a JSON document, two to four more weeks for a real database, with the bounds and their reasons written down.

### Demo app: the shape that is ready today (Dec 5)

`examples/site-demo` is the shape READINESS.md says works now, running: a server-rendered page from a template with an attribute list and a loop-built list, a form that submits with GET, a JSON POST for API clients, `time.now()` on every row, `persist: ./data.json` written after each request, an admin route behind `env.get("ADMIN_TOKEN")`, and a health route. Verified with curl: page renders, 303 redirects with `location`, 400 on a bad address, 401 without the token, `data.json` on disk, and the two signups still there after a restart.
Two limits the demo hit, now written down instead of guessed: the request map has `body` but no raw bytes and the server does not parse `application/x-www-form-urlencoded`, so a plain HTML form has to submit with GET (or the page needs JS); and template attributes use the Pug `(...)` form, `form.join(method="get", action="/join")`, not bare `method="get"` after the class.

### The four builtins that unblock accounts (Dec 5)

`crypto.sha256`, `crypto.hmac_sha256`, `hex.encode`, `hex.decode` and `random.hex`, in the interpreter and in the C backend. SHA-256 and HMAC are written out on both sides instead of linked, so a compiled program carries no crypto dependency, and both are pinned to the published vectors: FIPS 180-4 (the empty string, "abc", the 448-bit message and the 1,000,000-'a' digest, which is the block-boundary case) and RFC 4231 (cases 1 and 2, plus a key longer than the block, which is hashed first). `four_paths.rs` compares the interpreter and the C backend against those same literal bytes, so a wrong answer that both agree on still fails.
Two decisions worth keeping: `hex.decode` answers an option rather than replacing bytes, because a byte string that is not UTF-8 has no string to be; and `random.hex` stops the program when `/dev/urandom` cannot be read rather than returning something that looks random.
Bug found on the way, in my own code: the C option helper `mx_hex_decode` was inserted before `mx_str` was defined, so `cc` failed on an implicit declaration. Moved after the definition. Cranelift does not carry these builtins yet and refuses them by name, which the test allows and names.
Next: cookie and session helpers in `lib/midad-web`, then password hashing over these, then the request-logging point.

### Database and security design notes (Dec 5)

`docs/DATABASE.md` and `docs/SECURITY.md` are the two notes the owner asked for before the work, not after it.
DATABASE.md: one surface for every backend (`db.open`, `db.query`, `db.exec`, `db.tx`), parameters bound by the driver and never interpolated, a `db:` capability grant by name, bounded result sets and a bounded statement cache, and the C ABI so a compiled handler calls the same driver. The honest part is section 4: SQLite (public domain) can be bundled, PostgreSQL (`libpq`, permissive) can be linked, MySQL's own client library is GPLv2 so the LGPL `libmariadb` is the route that does not force midad's binary to GPL, and Oracle's client is proprietary and not redistributable, so it can never be bundled and comes last through ODBC. Section 3 says what binding does not cover: identifiers cannot be parameters, so a declared-list API is the plan and string concatenation stays the one hole.
SECURITY.md: a record of what is checked with the check named (checked arithmetic, the capability model, escaping by default, 413/500/503 instead of a dead server, refusals instead of miscompiles, reference counting checked under ASAN, crypto pinned to published vectors) and what is not checked at all (no fuzzing harness, no dependency audit, no TLS, no rate limiting, no request logging, no sandbox around FFI, no outside review). No claim of "no vulnerabilities", and the plan is ordered with the check each item lands with.

### SQLite behind a parameterized-only surface (Dec 5)

`db.open`, `db.query`, `db.exec`, `db.close` and the `db:` grant, in the interpreter. The library is reached through `libloading` because this box has no SQLite header and cannot fetch a crate (crates.io answers 403 here); a program that never calls `db.*` therefore carries no database dependency, and a machine without the library gets a refusal that names it instead of a link error.
Three design decisions, each with a test: parameters are bound, never interpolated, so a hostile value is stored and read back byte for byte while the table it went into still exists; a connection is an int handle in a table the runtime owns, so the language needs no struct for it and a bad handle is an error rather than a crash; and a result set past 10,000 rows is an error that names the cap, because an unbounded result is a way to lose the process to one query.
Bugs and friction on the way: the checker's capability table had a catch-all that read the `env` list for any capability it did not know, so a `db:` grant was ignored and `E0300` fired on a correctly granted program; and `type_of` of a SQLite integer is `int`, not `number`, which the first version of the test got wrong.
Not built yet: the C backend path for `db.*` (it refuses by name), transactions as a language call (`db.transaction` exists in the runtime but no builtin exposes it yet), PostgreSQL, MySQL and ODBC. All of that is in `docs/DATABASE.md` with its licensing reality.

### Password hashing and sessions on the crypto builtins (Dec 5)

`crypto.pbkdf2_sha256` plus `lib/midad-web/passwords.md`. The derivation is a builtin because a PBKDF2 block index is four big-endian bytes and the language has no byte string, so a program cannot build one; iterations are capped at 5,000,000 and the length at 1,024 bytes so one request cannot become unbounded work. Verified against the published PBKDF2-HMAC-SHA256 vectors: 1, 2 and 4,096 iterations with P="password", S="salt", and the 40-byte two-block case, which is the one that catches an outer loop that never runs twice.
The module stores `pbkdf2-sha256$<iterations>$<salt hex>$<hash hex>`, 16 random bytes of salt per hash, 600,000 iterations by default, a comparison that walks every character instead of returning at the first difference, and a stored value outside the format answering false instead of failing the request. Sessions are `random.hex(32)`; `session_fresh` checks expiry with `time.now()`.
`tests/passwords.rs` reads the module file from the repo and runs its functions, so the test cannot drift from the module: four tests (verify, salt makes each hash different, corrupt stored values refused, session id length and expiry).
Not built: rate limiting, lockouts, and the route that uses this to sign someone in. Next: that route in the demo app, on SQLite instead of the JSON document.

### Float cache in the JSON writer (Dec 5)

Instrumented first: /big spends about 61 us building and 55-75 us writing JSON, and the writer calls a float formatter through a function pointer for every float. The route repeats one price 500 times, so the writer now keeps the last float's bits and text and copies it on a match. Same-session interleaved, GET /big 248 / 250 / 248 us/req before, 233 / 234 / 236 after (about 6%). The machine was slower than at the earlier arena measurement, so absolute numbers moved; Go was not re-measured in this session and the gap to it (85 us earlier) is not closed. Output checked byte for byte against the interpreter. This does nothing for data whose floats all differ, and I have not measured such a route.

### Review fixes: nesting, memory caps, http_get address check (Dec 5)

Source: an external static review of `3a45e02`. Verified first, fixed second. Confirmed: parser stack overflow on deep nesting (abort, all of `(`/`[`/`{`/call/unary and nested `if`), string doubling killed by the OS, `http_get` reaching loopback through `"*"`. Refuted or already fixed (the user said so and the code agrees): handlers are serialized by one mutex (it is one instance per core), runtime error text reaches clients (`error_response` sends a fixed string), no fuzz tests (three exist). Debug builds use far bigger frames than release: a 1 MiB test stack overflowed at depth 400, so the caps are 256 for expressions and 64 for blocks and the test thread has 2 MiB.
First attempt at `plan` made `http_get("--version")` a runtime error instead of `None`; an existing test caught it and the no-host case now answers `None` as before.
Not done yet from the review: directory file grants with canonicalization, in-process HTTP client, whole-heap budget, native backends' caps, macOS in CI, `cargo audit`, request log and security headers, key order in the C backend.

### Directory file grants (Dec 5)

Review item 1. The checker used to demand `"*"` for any computed path, so the only way to read a path built at run time was the whole filesystem, which a native build then refuses. Now a trailing `/` or `/**` names a directory; the checker lets a computed path through under one and the runtime canonicalizes target and grant and requires containment. Tests first failed for two reasons that were mine: the checker rejected the computed target before the runtime ran, and my test expected an exact grant to cover a computed path (it never did; fixed the test, not the rule). The language has no NUL escape, so the NUL case is guarded in code but cannot be written as a test program. Race between check and open not handled.

### Security headers and an opt-in request log (Dec 5)

Review item 9. Headers are always on (a route's own value wins); the log is opt-in so the benchmarks do not pay a stderr write per request. Measured before/after on /big and it is noise: 250/237/239 vs 236/255/236 us. I did not measure with the log on. Not done: CSP, query parsing limits, HEAD on routes, header/connection limits, slow-read timeout.

### Query limits and HEAD (Dec 5)

Review item 9, the parsing half. Caps are 8 KiB query, 128 fields (1,024 in a form), 256-byte names, 4 KiB query values; a bad `%` and non-UTF-8 escapes are a 400. That reverses an earlier choice (a broken escape stayed literal, with a test saying so); the test was replaced, because two layers reading one request two ways is the worse failure. `HEAD` runs the GET route and hyper drops the body. I did not write the HEAD test first, so there is no failing-first record for it. Not measured on /big: the query path is empty there. Not done: CSP, header limits, connection cap, slow-read timeout.

### In-process HTTP client (Dec 5)

Review item 2. crates.io was reachable this time, so `ureq` 2 (rustls) replaced the curl subprocess in the interpreter. Redirects are manual because the `net` check and the address pin both have to run per hop; curl used to resolve a relative `location` for us, so a root-relative form is now joined by hand and other relative forms end the chain. Cost: +2,182,552 bytes of release binary (+23%) and 25 more packages in Cargo.lock; that is a real trade against removing a runtime dependency and the proxy/curlrc surface. Not measured: request latency against curl, and /big (the server path did not change). Not tested: the hostname pin. The native runtime still uses curl.

### Native memory caps (Dec 5)

Review item 3, native half. Reproduced first: the doubling program ended `out of memory` on the C backend and was SIGKILLed on Cranelift (exit 137 under `ulimit -v`). Fix: the same two caps in `c_runtime.h` and `midad-rt`, same error text. The four-path test caught a stale `libmidad_rt.a` in my local `target/release`, which hid the Cranelift fix: tests that link the archive need it rebuilt (CI builds it fresh). Not done: Cranelift `replace`, `read_file`, a native permission table (the native backends already refuse `"*"` and directory grants by name, so a table would be defence in depth; it stays on the roadmap). Hot-loop cost of the compare not measured.

### /big re-measured after the review work (Dec 6, corrected)

The entry that stood here measured the route on paths that are no longer what
ships, and its figures are removed rather than kept beside the current one: a
reader who finds two ratios for one route cannot tell which is true. The route is
measured with compiled handlers, the default since 0.2.0, in
[../BENCHMARKS.md](../BENCHMARKS.md), which carries the conditions with the
number. What the review work did not change stands: the arena is on, the map
literal path skips hashing, and the earlier micro-experiments on the writer
(memcpy, buffer size, an escape fast path) were negative.

### Machine-readable diagnostics (Dec 6)

Direction from the owner: midad has to be understandable to a model, not only to
a person, and it has to be hard for a model to get project structure and
execution wrong. The first step is the one both goals need: the diagnostics the
checker already produces, in a shape a program can read.

`Diagnostic` carries `code`, `severity`, `message`, `label`, `span` and `help`
already, and a code is a stable identifier. What was missing was `expected` and
`actual` (the two sides of a mismatch, which the message had been spelling out in
prose) and a stable output shape. Both are in: `midad check --json` prints one
object, every diagnostic carries the same eleven fields, and a field that does
not apply is `null` rather than absent so a reader can rely on the shape.
`expected`/`actual` are filled at `E0230`, `E0121` and `E0300` today and are
`null` elsewhere; the message still says it in prose, so nothing regressed. The
permission one is the most useful of the three for a model: it carries the grant
list it has and the target it needs, so the fix does not have to be inferred from
prose.

Two sizes bit back, both from the same cause: a `Diagnostic` is built on the
recursive paths of the parser and the checker, so its size is paid per level of
nesting. Two `Option<String>` fields took it from about 105 to about 137 bytes,
and the depth-cap test (16,000 nested unary operators on a 2 MiB stack) went from
green to a stack overflow, then clippy's `result_large_err` fired on the same
growth. The two sides live in one boxed pair now, which is 16 bytes and passes
both.

`docs/DIAGNOSTICS.md` lists all 93 codes with the message template and the fix
the checker attaches, generated from the source rather than written by hand.
`tests/codes.rs` fails in both directions: a code emitted and not documented, or
documented and no longer emitted. That is the seed of the machine-readable spec,
and the reason it cannot drift.

Not done, in order: `--json` on `build` and `run`; the canonical project layout
and an E-code with a fix for each deviation; `midad explain CODE`; the code table
as a data file rather than a Markdown table; the AI-eval harness.

### `db.*` in the C backend, and one value model for null (Dec 6)

The C backend refused `db.*` by name, so a program with a database had to run
interpreted. Ported it: the same fifteen `sqlite3_*` calls the interpreter binds,
loaded with `dlopen` at run time instead of `libloading`, in `c_runtime.h`
(`mx_db_*`), wired through `builtin_ty`/`builtin_expr`, with `-ldl` added to the
two `cc` invocations on Linux. A program that never opens a database links
nothing new; a machine without SQLite gets a refusal that names the library.

Test first, as usual: one program (open, create, delete, insert int/text/float/
null, query, a rolled-back transaction, close) run on the interpreter and as a C
binary, compared line for line. It failed on the first run, and not only on the
missing builtin: the C path printed `None` for a SQL null where the interpreter
prints `null`, and `type_of` of an empty option answered `null` where the
interpreter answers `option`. One tag (`MX_NONE`) was doing the work of two
values. So `MX_NULL` is its own tag now, `is_null` is covered by the C backend,
and the same test pins `null`/`option`/`is_null`/`unwrap_or` on both paths.

That change then broke `native_handlers`, three suites away: the value-tag
numbers are a wire protocol with the host (`T_*` in `native_routes.rs`), and a
tag inserted in the middle shifted `MX_LIST`/`MX_MAP`/`MX_ERR`/`MX_SOME`, so
every compiled handler answered 500 "the response holds an option or error inside
another". Moved `MX_NULL` to the end of the enum, added `T_NULL` to the host, and
the enum now says in a comment that the numbers are a protocol.

Safety: a native build now refuses `db: ["*"]` and a directory grant in `db`,
like `fs_read` and `fs_write`, because a compiled program has no permission
table of its own. Gates: 47 suites green in both variants, clippy clean in both.

### Review of issue #8 and db transactions (Dec 6)

The issue lists four things. (1) "no `unwrap_or`": refuted, `unwrap_or(opt, default)` exists (tests use it); what is missing is early-return narrowing after an `is_some` check, which stays open. (2) transactions: built, as `db.begin`/`db.commit`/`db.rollback` on the connection, test first (it failed with "unknown function"). (3) native handlers with directory grants, `db.*` and `state:`: known and documented; directory grants and `db.*` are still refused by name. (4) typed collections: on the roadmap. Not built: the `db.tx` handle from DATABASE.md, a transaction callback form, and any of this in the C backend.

### `build` and `run` answer in the same object (Dec 6)

`check --json` was the only command with a machine-readable answer, which made it
the only command an editor, a linter or a model could read without parsing prose.
`build` and `run` now print the same object, with `phase` naming the step that
failed (`load`, `check`, `backend`, `execute`, `serving`) and the same eleven
fields on every diagnostic.

Two decisions worth writing down. A failure with no place in a file - an unknown
flag, a missing C toolchain, a refused `--listen` - carries `code: null` rather
than an invented code: it is the tool refusing, not the language, and a consumer
that switches on codes should not have to special-case a fake one. And `run`
captures the program's own `print` output into the object instead of letting it
stream to stdout ahead of the JSON, because two streams on one descriptor means
stdout is not one object. That capture is skipped for a program with routes: a
server's output belongs to its requests, so the object is printed when the
server starts, with `listen` and `workers`, and a later fatal error goes to
stderr, which is the one case where the promise is weaker and the docs say so.

Text output is byte-identical when `--json` is absent, so nothing that parses
today's output breaks. Five tests in `crates/midad-cli/tests/cmd_json.rs` pin the
four outcomes (check failure, built artifact, captured output, runtime failure)
and the usage exit code of 2, which json mode keeps instead of flattening to 1.

### The layout refuses what changes execution (Dec 6)

The owner's acceptance test is that it should be extremely hard for an AI to get
project structure or execution wrong. The layout lint was advice: `W004` for a
module name that does not match its file, `W007` for an imported module outside
the layout, and a comment in `lint` defending that choice, because a rule people
route around is worse than advice.

That defence holds for taste and not for three cases, which are now errors:
a handler that mounts a `route:` block from anywhere but `routes/` is a route
nobody can find; a file under `routes/` that answers nothing sends a reader
looking for a handler that is not there; and two files claiming one module name
make every import of it a guess that stays invisible until the wrong one runs.
Each carries the move in its `fix`, naming the file to write or the file that
already owns the name, because "wrong place" without "here instead" is the
diagnostic people ignore.

`W007` stays a warning: a module at the project root still checks and still
runs. And the scaffolder's own output is one of the tests. If `midad new` wrote a
project `midad check` refuses, the tool would be arguing with itself, and that is
the fastest way to teach someone to ignore the checker.

### `midad explain`: the table answers, not a document (Dec 6)

A code is only useful if the person or model that hit it can find out what it
means and what to do instead. Until now that meant opening `docs/DIAGNOSTICS.md`
and scrolling to a row. `midad explain CODE` prints that row, `midad explain`
prints the table, and `--json` gives the four fields.

The design choice is that there is no second copy of the table: the binary
embeds the document with `include_str!` and parses its rows. A generated Rust
table would be faster and would drift, and the drift would show up as an answer
that contradicts the docs at the moment someone is trying to fix a refusal. When
the table gets big enough that parsing it costs something measurable, the
generation step can be added with the document as the input, not as a parallel
source.

One small fix came with it: `println!` panics on a closed pipe, so `midad
explain | head` used to end in a panic message. The command now writes once and
ignores a broken pipe, because a reader that stops reading is not an error in the
program.

### A page policy, and the one place it does not belong (Dec 6)

`nosniff` and `no-referrer` were already on every response. The missing one was a content policy: a midad page is built from templates and from data that came in over the wire, and a browser will run an inline script from either unless the page forbids it. The default now forbids it, allows the page's own origin for scripts and styles, and keeps `frame-ancestors none` and `object-src none`. A route that needs more sets its own `content-security-policy` and gets it.

The exception is a file served from the `static:` directory. That document is the site's own, and a policy midad wrote could break a page midad had no part in, so static replies carry a marker that `harden` reads and removes before the response leaves. That is a small piece of state passing through a header, and it is worth naming as such: the alternative was threading a came-from-disk flag through the request path, which costs more than one header removed in the same function that adds the policy.

Two mistakes on the way, both from guessing instead of reading: the frontmatter key is `static:`, not `static_dir:` (the field is renamed in `ast.rs`), and a relative `static:` path resolves against the process working directory, not the program's file, so the test passes an absolute path.

### The language in one object (Dec 6)

A model that wants to write midad had 583 lines of prose (SPEC.md, LLM-BRIEF.md) or nothing. `midad spec --json` gives it the tables instead: the types, every builtin with the parameter sets it accepts and the type it returns, the operators that behave unlike other languages, the layout the tool enforces, and the code count.

Two choices worth naming. The builtin list is not derived from the VM dispatch list, which is smaller and would have silently omitted `fs.read`, `http_get`, `sort` and others; it comes from the checker, and a test reads the checker match out of the source so the two cannot drift. And the operator block is hand-written prose rather than generated, because the four traps it names (float `/`, `idiv` that floors, `//` that is a comment, `1 == 1.0` refused) are the ones that broke two eval references and would break a model the same way. A generated table would not know which lines matter.

### Counting the Cranelift gap (Dec 6)

NATIVE.md said the Cranelift gap was "the builtin surface" and named a few
families. That is the kind of claim that quietly goes stale, and it did: the
same page and LIMITS.md both said Cranelift refuses `state` blocks and `ai`
intents, and it builds both today (`state` prints `1` from a compiled binary,
an intent with a `fallback:` prints the fallback). So the gap is counted now.

`eval/coverage_cranelift.py` reads `midad spec --json`, writes one small
program per builtin, and builds each one with `--backend cranelift`. Three
argument profiles (numbers, strings, a mixed map) and three call shapes (`let
r = f(...)`, `print(f(...))`, `f(...)` as a statement) per builtin, because a
signature's alternative types and a statement-only builtin both look like a
refusal otherwise. The numbers on this machine: 72 builtins, 23 build, 39
refused by name, 9 blocked by a permission grant or a missing template,
`time.now` not typed by the script.

The 39 split into what NATIVE.md's own order predicts: the string helpers
(`trim` `contains` `chars` `upper` `lower` `replace` `substr` `starts_with`),
the number parsers (`int.parse` `float.parse` `int_or` `float_or`), `type_of`
and `is_null`, `sort` and the list edits (`remove_at` `del`), all of `json.*`
except `json_get`, `time.*`, `crypto.*` and `hex.*`/`random.hex`, `db.*`, and
the HTTP responders. `Err` appears there for a shape reason only: it needs a
function that returns a result, and the script's programs return nothing.

Next: the mechanical group first, in the order NATIVE.md already sets out.

#### The first eight closed (Dec 6)

`starts_with`, `contains`, `trim`, `upper`, `lower`, `replace`, `substr` and
`chars` are in the Cranelift subset now: a function in `midad-rt`, a field in
`Helpers`, a declaration in `compile_into`, a JIT symbol in `compile`, and an
arm in `build_expr` that refuses a wrong type by name. Measured again with the
same script: 31 of 72 build, 31 refused, up from 23.

Two things that measurement taught. The archive is a separate artifact:
`cargo build -p midad` leaves `libmidad_rt.a` alone, so the first build of a
program using a new helper fails at link with undefined references, which reads
like a codegen bug and is not one. And the C backend, which the docs describe
as the complete one, refuses `starts_with`, `substr`, `upper` and `lower` by
name: the C backend builds 46 of the 72 and Cranelift now builds 31, and the
two sets are not nested. `upper` and `lower` are the honest refusals there,
since a byte-identical Unicode mapping needs a table the C runtime does not
have; `starts_with` and `substr` are gaps to close next.

## The mutation rule (Dec 6, breaking, not yet implemented)

`push`, `set_at`, `remove_at` and `sort` always change their first argument,
whatever the argument looks like, and they answer unit except `remove_at`,
which answers the element it took out. The checker refuses using the result of
`push`, `set_at` or `sort`, so `xs = push(xs, 1)` is a compile error rather than
an assignment that quietly means nothing.

Why the rule exists at all. Today the mutation only happens when the first
argument is a bare variable: the tree walker (`runtime.rs`, the `ExprKind::Call`
arm) and the VM (`Instr::CallInPlace`) both take the value out of its slot and
mutate it, and a call whose first argument is any other expression copies. That
is an optimisation changing what a program means, which is what the as-if rule
forbids a compiler from doing in C, C++, Go, OCaml and Rust
(https://en.cppreference.com/w/cpp/language/as_if). A sort that both mutates and
answers the list is the documented JavaScript footgun and breaks least
astonishment (https://sapegin.me/blog/avoid-mutation/). Rust's `Vec::push`
answers `()` and the type system refuses to let the result be used
(https://doc.rust-lang.org/std/vec/struct.Vec.html), which is the shape this
rule copies: no copy, no refcount, and a static error instead of a silent
discard.

Why not pure functions instead: a `push` that answers a new list makes a bare
`push(xs, 1)` a silent no-op, and that is the line a model writes, because it is
how push looks in most languages. A compile error is the better failure.

Steps, in this order, because each one leaves main green:

1. `remove_at` answers the removed element, `push`/`set_at`/`sort` answer unit,
   and both engines write the mutated collection back to the slot instead of the
   return value. One helper in `runtime.rs` for the in-place path, called from
   the tree walker and from `Instr::CallInPlace`.
2. The checker refuses a call to `push`, `set_at` or `sort` in a position that
   uses its value (assignment, `let`, argument, return, arithmetic), with its own
   code next to E0243.
3. Migrate the call sites: 58 of them across `eval/ref`, `bench/workloads`,
   `docs`, `SPEC.md` and the tests, from `push(xs, v);` to `push(xs, v);`.
   The eval references must print the same bytes before and after, which is the
   check that the mutation is real.
4. `SPEC.md` gains the rule with the three citations above; the builtin table
   and `spec --json` carry `mutates: true` for the four so a model reading the
   spec sees it; the docs examples change with the migration.
5. Minor version bump and a CHANGELOG entry at the top with a before/after
   program, since this breaks every program that assigns a push.
6. Measure: the list-building loop in `bench/workloads` before and after, so the
   cost of the write-back (if any) is a number and not a claim.

## Sprint: `test` blocks and `midad test` (Dec 9)

One new block tag and one new subcommand, so a library can ship its tests with
its code.

- `test:NAME` blocks are parsed into `Program::tests` and keep their body. They
  are the one block an import keeps: importing a library brings its tests, and
  the renamer walks them, so a test in `lib.md` still resolves `greet()` after
  the module prefix goes on.
- `midad test <file.md|dir>` runs every block, one fresh runtime each, and prints
  `ok`/`FAIL`, the test name, the file and the line, then the failure and where
  it happened, then the counts. Exit 1 when one failed. `--json` is the same
  report as one object.
- `assert(condition)` and `assert_eq(got, expected)` are the two builtins, in the
  interpreter only, reachable from a test body and from nowhere else: the
  checker's table does not carry them, so `exec` still answers `unknown function`.
- New diagnostics `E0174` (bad test name), `E0175` (empty test) and `E0176` (two
  tests with one name), with their rows in DIAGNOSTICS.md.
- No measurement: nothing here is on a hot path. `midad run` is unchanged, the C
  and Cranelift backends never see a test block, and `four_paths.rs` is untouched
  because no builtin a compiled program can call was added.
- Left to the checker work, deliberately: a `test` body is parsed and run but not
  type-checked. The seam is `testrun::test_builtin`, which declares `assert` and
  `assert_eq` for the checker; the walk over `Program::tests` belongs in
  `check.rs` beside the one over `commands`.
- Also not built: setup and teardown, `--filter`, a parallel run, and treating a
  `test` block as an entry point. `midad test` drops `E0222` for that reason,
  because it does not run the program, and `midad check` still reports it.
## Sprint: a lockfile, and `vendor --update` (Dec 9)

What was missing: `midad vendor` recorded fingerprints only, so a project could
not say which version of a library it had, could not refresh one from its source,
and could not refuse a copy that had been changed under the version it claimed.

What is built, all through the binary in `crates/midad-cli/tests/vendor_lock.rs`
and the unit tests beside the two modules:

1. `midad.lock` at the project root, one block per dependency: `into`, `source`,
   `version`, `commit`, a `hash` over the file list and a `file` line per file
   (`crates/midad-cli/src/lockfile.rs`).
2. `midad vendor` writes that block when the copy lands inside a project; a
   copy outside one keeps only `.vendor`, and the command says so.
3. `midad vendor --update [DIR] [--version V]` re-reads from the recorded source,
   copies what changed, deletes what the source deleted, puts back a copy edited
   by hand and names the file, and rewrites the lockfile only when something
   changed.
4. `midad check` refuses a copy that does not match the lockfile: changed file,
   missing file, extra `.md` file, missing directory, or a lockfile whose `hash`
   line disagrees with its own `file` lines. A copy no lockfile covers keeps the
   `W003` warning it had.

No performance number belongs to this change: it is a file format and two
commands, and the evidence is the ten tests above, including a git source whose
tag moves under the same version, which is the case the lockfile exists for.

The refusal carries `E0405`, error severity, with its row in the table. It is
the next free code in the project family (`E0402`-`E0404` are the other
project-shape errors), so `midad explain E0405` prints it, `check --json` reports
the code with a null position, and the table has one more row than it did.

## The editor's list is the command's list (2026-12-09)

Before this: `midad-lsp` published what `midad check` prints because both make
the same three checker calls (`project::load`, `project::analyze`,
`project::lint`), and nothing failed if that stopped being true. A diagnostic
added to the checker reached the editor only as long as nobody broke the wire,
and the failure would show up as a developer who saw the error after a build
instead of while typing.

After this: `crates/midad-lsp/tests/parity.rs` starts the server over a pipe the
way an editor does, opens a file, and compares its `publishDiagnostics` with
`midad check --json` on the same file. Measured, not asserted:

- 90 programs, every `.md` file under `eval/`, `examples/` and `lib/`, compared
  on code, severity, start and end position, and message: 0 disagreements. The
  corpus is not a pair of empty lists: it reports errors and warnings across a
  dozen codes, E0001, E0200, E0222, E0243, E0254, E0300 and W007 among them.
- The three FFI declarations the language's own error tests use, written out as
  files: a `string` argument, a `string` return, and a `number` signature that is
  allowed. With `extern` in the checker, the two string cases are refused on both
  sides with the same message ("cannot cross into C", "cannot cross back from
  C") and the same range, and the allowed one gets the `ffi` grant refusal from
  both.

The run takes about six seconds in a debug build, because it starts one server
for all 93 files rather than one per file.
