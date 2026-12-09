# C and C++ from a midad program

    midad run .                                  # interpreted, sources loaded
    midad build . --native-all --backend c -o ffi
    ./ffi

Both print:

    add: 42
    scale: 42

`mx_add` comes from `native/adder.c` and `mx_scale` from `native/scale.cpp`.
The C++ function is `extern "C"`, which is the only way a C++ definition carries
the name the .md file calls. Delete the `extern "C"` from `native/scale.cpp` and
the build fails with the file and line rather than a linker dump:

    `mx_scale` is not a C name: native/scale.cpp:11 defines it with C++ linkage
    (the object exports `_Z7mx_scalell`), so the linker looks for `mx_scale` and
    finds nothing. Write `extern "C"` on the definition, or wrap it in
    `extern "C" { ... }` in native/scale.cpp.

The whole flow, the manifest keys and the error messages are in
[docs/FFI.md](../../docs/FFI.md).
