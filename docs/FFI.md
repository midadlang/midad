# C and C++ from a midad program

A midad program can call a function written in C or C++. The language half is
an `extern "C" fn` declaration in the program; the build half is `[native]` in
`midad.toml`, which names the `.c` and `.cpp` files the project is built with
and the libraries the linker has to be given. This page is about the build half:
what the manifest says, what the compiler is run with, what both execution paths
do with the result, and what each failure says.

A program that calls both, with one C file and one C++ file, is in
[examples/ffi](../examples/ffi/), and CI builds and runs it on Linux:

    $ midad run examples/ffi
    add: 42
    scale: 42
    $ midad build examples/ffi --native-all --backend c -o ffi && ./ffi
    add: 42
    scale: 42

## The manifest

```toml
[project]
name = "ffi"
entry = "main.md"

[native]
sources = ["native/adder.c", "native/scale.cpp"]
include = ["native/include"]
libs = ["m"]
cflags = ["-DMY_FLAG"]
cxxflags = ["-std=c++20"]
ldflags = ["-Wl,-rpath,$ORIGIN"]
```

| Key | What it is |
| --- | --- |
| `sources` | The files to compile. `.c` is compiled with `cc`, `.cc`, `.cpp`, `.cxx` and `.c++` with `c++`. A path that is not there, or a file that is not C or C++, is an error that names it. |
| `include` | Directories passed as `-I`. Relative paths are relative to the project root. |
| `libs` | What to link: a bare name, a flag, or a path. The three forms are in the table below. |
| `cflags` | Extra flags for the C compiler, and for the C++ compiler too. |
| `cxxflags` | Extra flags for the C++ compiler only. |
| `ldflags` | Raw arguments for the link command, placed after the objects and the libraries on both link shapes below, so `-Wl,--whole-archive`/`-Wl,--no-whole-archive` and `-Wl,-rpath,...` do what they do on a hand-written link line. |

`libs` takes three forms, and the bare name is the one to reach for first:

| Value | What the linker is given |
| --- | --- |
| `"m"` | `-lm` |
| `"-lm"`, `"-Lvendor"` | the flag, as written |
| `"vendor/libfoo.a"`, `"vendor/libfoo.so"` | the path, resolved against the project root |

A vendored archive has no `-l` spelling, which is why the path form exists. A
value that is none of the three is not read as a library at all.

Every key is optional, and a project without a `[native]` table builds exactly
the way it built before this existed. A key this table does not know is an
error rather than something ignored, because a misspelled `sources` would
otherwise build a program that silently has no C in it.

## What the compiler is run with

Each source is compiled to an object once per (file, flags) pair, in
`$XDG_CACHE_HOME/midad/native` (or `~/.cache/midad/native`), so the interpreted
path does not pay for a compile on every run:

    cc  -c -O2 -fPIC -I<include>... <cflags>              native/adder.c -o <cache>/adder-<hash>.o
    c++ -c -O2 -fPIC -I<include>... <cflags> <cxxflags>   native/scale.cpp -o <cache>/scale-<hash>.o

`-fPIC` is on every object because the same objects serve both link shapes
below. The linker is `c++` when the project has any C++ source and `cc`
otherwise: only the C++ driver links the C++ runtime the objects need. The
generated C that the backend writes is compiled with `-x c` under `c++`, so a
`.cpp` file in the project cannot change the language that file is read as.

A native build links the objects into the executable it produces, next to the
generated C, with the same `-O2 -fno-math-errno -pthread` and, on Linux, `-ldl`
that every native build uses. The objects come first, then the libraries, then
`ldflags`. That is a static link, like the rest of the
native path: the binary needs no compiler and no library at run time beyond what
the project itself links.

The interpreted run cannot link anything into the program, because the program
is already running. So it builds the same objects into a shared object
(`cc -shared -fPIC` or `c++ -shared -fPIC`, plus the libraries, plus `ldflags`) and loads it
with `RTLD_NOW | RTLD_GLOBAL` before the program starts. `RTLD_GLOBAL` is the
part that matters: the interpreter resolves an `extern` symbol by name against
the process image, and a library loaded `RTLD_LOCAL` is in the process but not
in that image. The `midad` binary is linked with `-Wl,--export-dynamic` on Linux
for the same reason.

## The types that cross

`number` is a 64-bit integer and `float` is a 64-bit IEEE double, so both are
the C type with the same width:

| midad | C |
| --- | --- |
| `number` | `int64_t` (the C backend emits `long`) |
| `float` | `double` |
| `boolean` | `int` (0 or 1) |

A `string` argument is not supported yet: midad's string is a reference-counted
runtime object, not a `char *`, and passing one through would need a conversion
the runtime does not have. A program that declares one is refused by name
rather than handed a pointer to something it does not expect.

## C++ has to say `extern "C"`

A C++ definition carries the name midad calls only inside `extern "C"`:

```cpp
extern "C" int64_t mx_scale(int64_t value, int64_t by) {
    ...
}
```

Without it the object exports `_Z7mx_scalell`, the program asks for `mx_scale`,
and the link fails. The failure is reported as that, not as a linker dump:

    `mx_scale` is not a C name: native/scale.cpp:11 defines it with C++ linkage
    (the object exports `_Z7mx_scalell`), so the linker looks for `mx_scale` and
    finds nothing. Write `extern "C"` on the definition, or wrap it in
    `extern "C" { ... }` in native/scale.cpp.

The same rule for a C++ class: only free functions with C linkage can be called.
A class, a method, a template or an overloaded name has no C name to call, and
the fix is a thin `extern "C"` function in the `.cpp` file that does the work.

## What each failure says

| What happened | What the build prints |
| --- | --- |
| No compiler installed | ```cc` is not on PATH: a native build needs a C compiler. Install one: Debian/Ubuntu `sudo apt-get install build-essential`, Fedora `sudo dnf install gcc`, Alpine `apk add build-base`, macOS `xcode-select --install`, then run again.` For C++ the name and the packages are `c++`, `g++`, `gcc-c++` and `g++`. |
| The source does not compile | The compiler's own message, with the file it came from: `cc failed on native/adder.c:` and the diagnostics below it. |
| A declared symbol nothing defines | `` `mx_add` is declared `extern` in main.md, and no .c or .cpp file listed under `[native] sources` in midad.toml defines it. Add the definition, or fix the name in main.md. `` |
| A C++ name without `extern "C"` | The message above, with the file and line of the definition. |
| A source the manifest lists that is not there | `` midad.toml: `[native] sources` lists `native/nope.c`, and there is no such file (looked for /path/to/project/native/nope.c) `` |
| A key the table does not have | `` midad.toml: `[native]` has no key `source`: the keys are sources, include, libs, cflags, cxxflags and ldflags `` |

A link that succeeds is checked against the program's `extern` declarations
before the build is called a success: a symbol nothing calls is not a link
error, and a program that says it calls one has to be able to.

## What the language half has to give the linker

The build half needs three things from the `extern` declaration, and nothing
else:

1. **A C name per declaration.** The linker is given objects and libraries and
   looks up the name the declaration produces. A declaration that renames
   (`extern "C" fn add as mx_add`) has to produce `mx_add`, because that is what
   the C file exports.
2. **A call the C backend emits as a plain C call** to that name, with the C
   types in the table above, so the compiler's prototype and the definition
   agree. A declaration whose types are not in that table is the language's to
   refuse.
3. **The declaration list, in a form this page's errors can name.** The build
   reads the declarations out of the source text only to say which file asked
   for a symbol that is not there; a declaration shape it cannot read costs a
   worse message and nothing else.

The build half owns the link flags for both paths, including
`-Wl,--export-dynamic` on the `midad` binary. The language half owns what a
declaration means: which types are allowed, whether a grant is required, and how
the interpreter resolves the call.

## Limits

- No `string` argument or return value yet (above), so no `char *` and no
  struct.
- The Cranelift backend refuses a program with `extern` declarations by name and
  points at `--backend c`. Only the C backend and the interpreter link C.
- Objects are cached by source path, modification time and flags. A header
  that changes does not rebuild the sources that include it, so after editing a
  header, touch the sources or clear the cache directory.
- A C++ exception that leaves a midad call ends the process: there is no
  unwind into the interpreter.
- Windows is not a target: the interpreted path needs `dlopen`, and the build
  assumes a `cc`/`c++` driver.
