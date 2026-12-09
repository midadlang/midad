---
title: "Tests live next to the code they test"
description: "A file can carry test blocks, and midad test runs each one against a fresh runtime."
date: 2026-12-09
pr: 115
---

A midad file can now hold `test:NAME` blocks beside the code they are about, and
`midad test <file.md|dir>` runs every one of them, including the tests in the files it
imports, printing one line per test and exiting 1 when one failed. Each test starts from a
fresh runtime: the `exec` block does not run first, `persist:` is never written, and a
`state` a test changed is back to its first value, so the order the tests are written in
cannot change what they prove. Two builtins exist for tests and nowhere else,
`assert(condition)` and `assert_eq(got, expected)`; calling either from `exec`, a function,
a route or a command is still refused as an unknown function.

What you can do now: put the test for a function in the same file as the function, and run
`midad test` over the file or the directory instead of writing a shell script that runs the
program and greps its output. `midad run` never runs a test block, so a file without one
behaves exactly as before.
