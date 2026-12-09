# The route to a native binary that needs no C compiler

This note is about what a midad native build is today, what it still depends
on, and the three ways forward. It is written to be checkable: every claim
below was measured on this machine, and the command that shows it is named.

## What ships today

`midad build <file.md> --native-all` compiles a whole program to an executable
through one of two backends, chosen with `--backend c`, `--backend cranelift`,
or `auto` (C when a C compiler is present, Cranelift otherwise).

Both backends refuse what they cannot do, by name, rather than compiling
something that behaves differently:

```
$ midad build m1.md --native-all --backend cranelift -o m1cl
no native build for this program: the Cranelift backend does not cover it: a
whole-program native build runs `exec`, its functions and its commands, and
cannot serve HTTP (routes); `midad run` runs it in the interpreter

$ midad build s1.md --native-all --backend cranelift -o s1cl
no native build for this program: the Cranelift backend does not cover it: call
to non-native function sort in native subset; `midad run` runs it in the
interpreter

$ midad build cl1.md --native-all -o cl1c
built cl1c (native executable via C, whole program)
$ ./cl1c
ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
```

## Calling C: `extern "C"`

A `fn` block takes an `extern "C"` declaration for a function the build links
into the program:

    ```fn
    extern "C" fn add(a: number, b: number): number;
    extern "C" fn scale(v: number, by: number): number as "mx_scale";
    ```

The name before `as` is what the program calls; the name in quotes is the C
symbol, and it is the one the object file exports. Without `as` the two are the
same. The declaration is the only source of symbols: the build compiles and
links the `.c`/`.cpp` sources named in `midad.toml`, and a symbol the program
declares but nothing defines is a build error that names it. C++ arrives through
`extern "C"` wrappers in the `.cpp` file, so the symbol emitted is always a C
name; a C++ class ABI is not what a declaration reaches.

The `ffi` grant is keyed by the symbol, not by the name the program calls:

    permissions:
      ffi: ["mx_add", "mx_scale"]

### What crosses

| midad     | C                          |
|-----------|----------------------------|
| `number`  | `long` (64-bit integer)    |
| `float`   | `double`                   |
| `boolean` | `int`, `0` or `1`          |

A return value may also be nothing (declare no `: type`). A boolean comes back
as a C `int` and is read as a 32-bit value before it is normalised, so a callee
that leaves the top half of the register set cannot turn `true` into `false`.

Nothing else crosses. A `string` in an extern signature is refused at check time
with E0306, because a midad string is a reference-counted object, not a
`char *`, and there is no conversion in either direction yet. A list, a map, an
option and a result have no C shape at all and are refused the same way.

**The ownership rule, written before the conversion exists**, so the first
implementation cannot quietly choose the other one: a returned `const char *`
is copied into a midad string before the call returns, and midad never frees it
(the callee owns it, and the callee decides its lifetime); a string passed in is
a NUL-terminated copy that lives for the call only, and the callee must not keep
the pointer. When strings cross, this paragraph is what the test pins.

### Which path calls it

- **Interpreter:** the symbol is resolved against the process image, because the
  build loads its objects with `RTLD_GLOBAL`. A program run interpreted
  therefore needs the symbol to be in the global scope; `midad run` does not
  link anything itself, so a linked symbol resolves only where something else
  put it in scope.
- **C backend:** emits the prototype (`extern long mx_add(long, long);`) and a
  direct call. This is the route a shipped binary takes.
- **Cranelift:** refuses the program by name, saying it declares an `extern "C"`
  function and should be built with `--backend c`. It has no call path for a
  linked symbol yet, and a refusal is better than a call to nothing.

`auto` picks the C backend when a C compiler is present, so a program with an
extern builds and runs without naming a backend.

### Tests that hold it

- `crates/midad-core/tests/runtime.rs` calls `labs` and `isdigit` through the
  interpreter, which is the linked-symbol resolution path.
- `crates/midad-native/tests/four_paths.rs` runs the same program on the
  interpreter and the C backend and compares the bytes, and asserts the
  Cranelift refusal names both the declaration and `--backend c`.
- `crates/midad-native/tests/c_backend.rs` pins the prototype shapes: a
  `number` crosses as `long`, a `boolean` as `int`.
- `crates/midad-core/tests/error_codes.rs` pins E0306 in both directions, a
  string argument and a string return.

## C and C++ sources in the project

A project can carry its own C and C++ sources: `[native] sources` in
`midad.toml` lists them, `cc` compiles the `.c` files and `c++` the `.cc`,
`.cpp`, `.cxx` and `.c++` ones at build time, and the objects are linked into
the executable next to the generated C. The produced binary still links libc
plus whatever the project itself asked for, and needs no compiler after the
build, which is the same build-time-only dependency the C backend already had.
The interpreted run builds the same objects into a shared object and loads it,
because the program is already running.

The link driver is `c++` when the project has a C++ source and `cc` otherwise,
so a C++ source gets libstdc++ without the program asking for it. A project with
no `[native] sources` builds exactly as it did before: same driver, same flags,
same binary.

C++ is reached through `extern "C"` and nothing else. A class, a method, a
template or an overloaded name has no C name for an `extern "C" fn` to reach,
and the build says that in those words rather than leaving a linker dump.
[FFI.md](FFI.md) is the whole flow, the manifest keys, the compile line for each
compiler and every error message.

## What a native binary depends on

The C backend produces a binary that links libc and nothing else. On this
machine, `ldd` on a whole-program build shows exactly three entries:

```
linux-vdso.so.1
libc.so.6 => /lib/x86_64-linux-gnu/libc.so.6
/lib64/ld-linux-x86-64.so.2
```

No Rust runtime, no garbage collector, no interpreter, no libm entry beyond
what libc provides. The C compiler is a *build-time* dependency only: the
produced binary does not need it. The Cranelift backend needs no C compiler at
all, at build time or after, which is why it exists.

What the runtime still asks of the platform, and where each one is:

| need | where | could it be removed |
|---|---|---|
| `malloc`/`free` | value allocation | yes, by the arena (present in the header, not compiled in yet, and slower as it stands: see BENCHMARKS.md) |
| `memcpy`, `memset`, `memcmp`, `strlen` | everywhere | no, these are the machine |
| `strtod` | JSON float parsing | yes, with an own correctly-rounded decimal-to-binary conversion; that is a known-hard piece of work, not a small one |
| `snprintf`/`printf` | number formatting, `print` | yes, but the rounding rules must match exactly or output changes |
| `qsort` | `sort` | yes, trivially |
| `dlopen` (interpreter only) | SQLite through `libloading` | this is deliberate: the driver is loaded, not linked |
| a C compiler (C backend only) | build time | that is the whole point of the Cranelift route |

## The three routes

### 1. C backend (today, fastest)

Compiles the program to C, calls `cc -O2`, links libc. It is the fastest path
we have on every route measured, and it is also the one that needs a C
compiler on the build machine. A binary built this way runs anywhere the same
libc runs.

- Effort to keep: low. It follows the language.
- Risk: low. Its failure mode is a compile error from `cc`.
- Gap: the build machine needs a C toolchain.

### 2. Cranelift (no C compiler needed)

Compiles the same subset directly to machine code. It is already wired in as
the `auto` fallback, and it is the honest answer to "no cc on this machine".

The gap is the builtin surface. Anything implemented in the C runtime rather
than in emitted code is refused by name today. That is measurable, so it is
measured rather than remembered: `eval/coverage_cranelift.py` walks every
builtin in `midad spec --json`, gives each one three argument profiles and
three call shapes, and asks this backend to build it.

```
$ cargo build --release -p midad
$ python3 eval/coverage_cranelift.py --midad target/release/midad [--backend c]
```

The result of that run is [BUILTIN-SUPPORT.md](BUILTIN-SUPPORT.md): one row per
builtin, one column per backend, and the counts. This page does not restate
them, because a number typed twice is a number that goes stale twice.

What Cranelift
still refuses, by family: the number parsers (`int.parse` `float.parse`
`int_or` `float_or`), the list edits (`remove_at` `del` `sort`), `type_of` and
`is_null`, all of `json.*` except `json_get`, the HTTP responders (`respond`
`respond_html`), `db.*`, `crypto.*` with `hex.*` and `random.hex`, and
`time.*`.

The C backend refuses a different and smaller set: `sort` `upper` `lower`
`json.parse` `json.at` `crypto.pbkdf2_sha256` and `time.iso`
`time.date` `time.parse` `time.add_days`. Two of those are principled rather than missing: `upper` and
`lower` need a Unicode case table the C runtime does not carry, and a refusal
is better than a wrong answer. The rest are gaps to close.

`json.stringify` is in both native paths: a scalar, a list of numbers, floats or
strings, a map of string keys to numbers or to strings, and an option or a
result, which both paths write as its payload (`Some(3)` is `3`, `None` is
`null`, `Ok(1)` is `1`, `Err("bad")` is `"bad"`). Every one of them is written
with the interpreter's own rules: no space after a separator, map keys sorted by
bytes, a whole float keeps its `.0`. The C values carry their tag, so the C
writer also nests a container inside a container; the typed path has no tag to
read, so it refuses a nested one by name rather than guessing, and `four_paths`
compares the text each of them prints with the interpreter's.

`Err` on that list is a shape, not a gap: the script builds a program that
returns nothing, and `Err` needs a function returning a result. The C backend
covers `crypto.*` and, as of the database sprint, `db.*` as well. Cranelift
covers neither `crypto.*` nor `db.query`, and it answers the rest of `db.*`
since the transaction work: `db.open`, `db.exec`, `db.close`, `db.begin`,
`db.commit` and `db.rollback` call the same fifteen SQLite symbols through the
runtime archive, which loads them with `dlopen` the way the C runtime does.
`db.query` stays refused by name there, because its answer is a list of maps
whose values are typed per column and the typed subset has no dynamic value to
put them in. Closing the rest
means writing those pieces as emitted code (or as a small runtime library
compiled once and cached), in this order of difficulty:

1. `qsort`, list and map primitives, `type_of`, string search: mechanical.
2. `printf`-exact number formatting and `strtod`-exact parsing: the hard pair,
   because the output must stay byte-identical to the interpreter's.
3. `crypto.*` (SHA-256, HMAC, PBKDF2, random): already written out in portable
   form twice, in Rust and in C; a third form as emitted code is tedious, not
   risky.
4. `db.query`: the database calls are in; what is left is the dynamic row a
   query answers, which needs typed collections before it can be represented.
5. HTTP serving: this is the CLI's job today, and a native build deliberately
   refuses it.

- Effort to close: large. Steps 1 and 3 are weeks; step 2 is the risky one;
  step 4 is weeks more.
- Risk: medium. The failure mode is subtle numeric or string output drift, so
  every piece needs the same vector-pinned tests the C path has.

### 3. An own compiler backend (long-term, gradual)

Write our own code generation instead of depending on Cranelift. This is a
long-term goal, taken in small increments alongside Cranelift, not a
replacement decided now.

What "own backend" honestly means, in stages that each stand on their own:

1. **Own IR.** A typed, SSA-ish IR between the checker and code generation,
   with the existing C and Cranelift backends ported onto it. This is useful
   on its own: it makes a third backend possible without touching the
   language.
2. **Own instruction selection and register allocation for a subset.** Start
   with integer and float arithmetic, calls, and the value representation,
   on x86-64 Linux only. Prove it with the existing differential tests.
3. **Own machine-code emission and relocation.** Either emit an object file
   and let the system linker finish (much smaller job, still no C compiler),
   or emit a static executable directly (bigger job).
4. **Self-hosting.** The compiler written in midad, compiling itself. This is
   the only honest definition of "a language that stands on its own", and it
   is years of work, not months.

- Effort to close: the largest of the three by far. Stage 1 is weeks, stage 2
  is months, stage 3 is months, stage 4 is years.
- Risk: high. Code generation bugs are the class of bug that produces a
  binary that runs and answers wrongly, which is exactly the failure mode the
  parity suites exist to catch. A hand-written backend would need to be held
  to the same vector-pinned tests as the other two paths, and would still be
  slower than `cc -O2` for a long time.

## Why not start the own backend now

Because the measured limit is not the backend. On the routes measured so far,
the compiled path's cost is in the JSON parse, the response build, and the
request plumbing, not in instruction selection: the runtime work moved the
numbers and the code generator did not (BENCHMARKS.md). Cranelift already
gives us a cc-free build for the subset it covers. An own backend would move
neither of those numbers for a long time, and would take the effort away from
the things that do.

The honest sequence is: finish Cranelift's builtin coverage so a cc-free build
covers real programs, keep the C backend as the fast path, and start the own
backend at stage 1 (own IR) when the runtime work stops paying. If Cranelift
ever measurably limits us, that is the trigger to move faster on it, and it
should be recorded here with the number that showed it.

## Roadmap item

- Own compiler backend: long-term, gradual, in the stages above, alongside
  Cranelift. Not scheduled, not promised. Stage 1 (own IR) is the first
  increment and is worth doing for its own sake.
- Cranelift builtin coverage: in order, `qsort` and the collection
  primitives, number formatting and parsing, `crypto.*`, `db.*`.
- C backend: unchanged; it stays the fast path.
