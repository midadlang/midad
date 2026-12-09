---
title: "A program can build C and C++ sources and call them"
description: "midad.toml lists the C and C++ files a project is built with, midad compiles them with the system compiler, and an extern \"C\" declaration resolves at link time."
date: 2026-12-09
pr: 125
---

A project can now carry its own C and C++ sources. `[native]` in `midad.toml` lists them:

```toml
[native]
sources = ["native/adder.c", "native/scale.cpp"]
include = ["native/include"]
libs = ["m"]
cflags = ["-DMY_FLAG"]
cxxflags = ["-std=c++20"]
ldflags = ["-Wl,-rpath,$ORIGIN"]
```

The `.c` files are compiled with `cc`, the `.cc`, `.cpp`, `.cxx` and `.c++` files with `c++`, and the objects are linked into the program, so an `extern "C"` declaration written in the `.md` file resolves against them. The interpreted path builds the same objects into a shared object and loads it, so `midad run` calls the project's own C too. A C++ function arrives through an `extern "C"` wrapper, because the symbol a declaration names is a C name.

Every mistake has a sentence rather than a linker dump: a source that does not compile shows the compiler's own file, line and caret; a machine with no compiler is told which package to install on its platform; a declared symbol that nothing defines names the symbol and the `.md` file that declared it; a C++ definition without `extern "C"` names the file, the line and the mangled name the object really exports; and a `[native]` path that is not there names the path it looked for.

What to do now: nothing, unless you want C. A project with no `[native]` section builds exactly as it did before, and the compiler is a build-time dependency only, the same one the C backend already needed. [docs/FFI.md](https://midad.dev/docs/FFI/) is the whole flow, the flags each file is compiled with, the types that cross and the limits.
