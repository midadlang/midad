---
title: "abs, min, max and three rounding calls, on every backend"
description: "Six arithmetic builtins a program used to write by hand: abs, min, max, and round, floor and ceil, which answer a whole number so a page count is one call."
date: 2026-12-09
pr: 133
---

`abs(n)`, `min(a, b)` and `max(a, b)` answer the value without its sign, and the smaller or the larger of two numbers of one type. `round(n)`, `floor(n)` and `ceil(n)` answer an `int`, which is what makes `ceil(n / per_page)` a page count with no second conversion; `int()` still truncates, and that difference is the reason the three exist. Two calls refuse rather than guess: an `int` and a `float` in one call are refused instead of widened, because the language has no implicit numeric conversion and `min(1, 2.0)` quietly answering a float would be one, and a rounded value that cannot be a whole number is refused in the words `int()` already uses rather than wrapping into a plausible-looking id. The interpreter, the C backend and Cranelift agree on all six, including the ties of a rounding call and a whole number passed to one.

What you can do now: call them in the interpreter or in a native build and get the same answer. `docs/BUILTIN-SUPPORT.md` has a measured row for each, and a program that wrote the branch by hand can drop it.
