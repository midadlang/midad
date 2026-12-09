---
title: midad test
description: Run the test blocks a file carries, one fresh runtime per test, and report each one.
---

# `midad test`

```
midad test <file.md|dir> [--json]
```

Runs every `test:NAME` block in the file, and every one in the files it
imports, and prints one line per test. `path` may be a directory, which resolves
the way `midad run` resolves one: the `entry` in `midad.toml`, or the only `.md`
file in it.

````midad
---
midad: "0.1"
module: math
---

```fn
function add(a: number, b: number): number {
  return a + b;
}
```

```test:adds_two_numbers
assert_eq(add(2, 3), 5);
```

```test:refuses_a_string
assert_eq(add(2, 3), 6);
```
````

```console
$ midad test math.md
ok    adds_two_numbers  math.md:12
FAIL  refuses_a_string  math.md:16
      assert_eq failed: got 5, expected 6
      at math.md:17
1 passed, 1 failed
$ echo $?
1
```

The exit code is 1 when a test failed and 0 when they all passed, so CI needs
nothing else. `--json` prints one object with a row per test, the same shape
`midad check --json` prints.

| flag | meaning |
| --- | --- |
| `--json` | one object on stdout: a row per test, and the counts |

## What a test is

A `test` block is a body of statements that lives in the file with the code it
is about, so a library ships its tests with itself. `midad run` never runs one,
and neither the C backend nor Cranelift compiles one: a test is a statement
about a program, not part of it.

Two builtins exist for tests and nowhere else:

| call | what it answers |
| --- | --- |
| `assert(condition)` | fails the test unless the condition is `true` |
| `assert_eq(got, expected)` | fails the test unless the two are equal, and says what it got |

Both stop the test at the line that failed, with the message and the position in
the file. A test that calls one of them outside a `test` block is refused by
`midad check` with `unknown function`, because those two names belong to a test
body.

Each test gets its own runtime. The program's `exec` block does not run first,
`persist:` is never written, and a `state` a test changes is back to its initial
value before the next test starts, so the order the tests are written in cannot
change what they prove.

A test that prints keeps its output: it is shown under the failure, and it is
`output` in the JSON row. A test that passes prints one line and no output, so a
long run stays readable.

## What it does not do

- **No type-check of a test body yet.** `midad check` parses a `test` block and
  does not walk its statements, so a body that does not type-check fails when it
  runs rather than when it is checked. The rules land with the checker work for
  test blocks.
- **No setup or teardown, no filter, no parallel run.** Every test in the project
  runs, in the order the files and blocks are written.
- **No entry point required.** `midad test` drops `E0222`, because it does not
  run the program: a file of functions and tests is a library, and `midad check`
  still asks it for something to run.
