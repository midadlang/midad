---
title: "A map of strings builds and runs on every path"
description: "A map literal whose values are strings now runs under Cranelift as well, get on a missing key answers none instead of trapping, and put and del answer a new map."
date: 2026-12-08
pr: 96
---

A map literal whose values are strings used to build on the interpreter and under C, and be refused by Cranelift. It now builds and runs on all three, and the three print the same text for `get`, `has`, `len`, `keys`, `put` and `del`. Three behaviours came with it, each found by running one program on all three paths: `get` answers an `option`, so `unwrap_or(get(m, "a"), "d")` works and a key that is not there answers `none` instead of stopping the program with "map key not found"; `put` and `del` answer a new map and leave the one they were given as it was, which they did not on Cranelift, where a probe read 3 against 2 on the other paths; and a local whose type is a map of strings and that is declared with no initial value starts as a real empty map, where it used to release whatever the empty slot held and crash. `docs/LIMITS.md` said Cranelift cannot hold a map of strings, and now says what is measured.

What you can do now: build a native binary that uses a map of strings and get the same answers as the interpreter, and rely on `put` and `del` answering a new map instead of editing the one you passed.
