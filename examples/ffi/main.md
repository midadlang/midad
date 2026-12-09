---
midad: "0.1"
module: ffi
entry: main
permissions:
  ffi: ["*"]
---

# Calling C and C++

Two functions live outside this file. `mx_add` is C (`native/adder.c`) and
`mx_scale` is C++ (`native/scale.cpp`); both are listed under `[native]` in
`midad.toml`, both are compiled by the system compiler, and both are linked
into the program. The declarations below are the whole interface: a name, the
argument types and the return type.

`midad run .` builds the two sources into a shared object, loads it, and calls
through the interpreter. `midad build . --native-all --backend c` compiles this
file to C, links the same objects into one executable, and prints the same two
lines.

```fn
extern "C" fn mx_add(a: number, b: number): number;

extern "C" fn scale(value: number, by: number): number as "mx_scale";

function main() {
  print("add: " + str(mx_add(20, 22)));
  print("scale: " + str(scale(21, 2)));
}
```
