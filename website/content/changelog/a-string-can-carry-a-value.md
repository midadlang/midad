---
title: "A string can carry a value, with a fixed number of decimals"
description: "\"price {p:.2f}\" fills a hole with a value and fixes the decimals, on the interpreter and both native backends; {{ and }} write a literal brace."
date: 2026-12-08
pr: 106
---

A `{` in a string now starts a value hole. `"n {n}"` inserts the value the way `str(n)` does, `"price {p:.2f}"` fixes the decimals, from 0 to 20, and `{{` and `}}` write one literal brace each. That is the whole format language: no width, no padding and no alignment, so `{name:>8}` is refused rather than half-honoured, and a hole holds a name rather than an expression, so `{a + b}` is `E0100`. A lone `{` or `}` is `E0100` too, with the escape named in the help. The decimals come from `float.fixed(x, n)`, which runs on the interpreter, the C backend and Cranelift and prints the same text on all three, NaN and the infinities included, so a formatted string is not a thing only the interpreter can do.

What you can do now: write `"price {p:.2f}"` and run it with `midad run`, `--backend c` or `--backend cranelift` and get the same line. A string that printed a brace on purpose needs `{{` for each one; nothing else changes, and a string with no brace in it prints what it printed before.
