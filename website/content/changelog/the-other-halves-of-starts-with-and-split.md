---
title: "ends_with and lines, the other halves of starts_with and split"
description: "ends_with answers the suffix question without a length guard, and lines reads a text file without leaving a carriage return on every line or an empty line at the end."
date: 2026-12-09
pr: 134
---

`ends_with(s, suffix)` answers the suffix question `starts_with` answers for prefixes, which the workaround `substr(s, len(s) - len(suffix)) == suffix` got wrong whenever the suffix was longer than the string, unless the program remembered the guard. `lines(s)` splits a text file the way a reader expects: it takes the `\r` off a CRLF line and drops the empty last line a file that ends in a newline produces, and it changes nothing else, so `"a\n\nb"` still answers three lines because a blank line in the middle of a file is a line. Both are on the interpreter, the C backend and Cranelift, both compare and walk bytes, so a line of multi-byte UTF-8 comes back whole, and both are checked by the same type rules as `starts_with` and `split`.

What you can do now: route on a file extension with `ends_with`, and read a text file with `lines` instead of `split(s, "\n")` plus two strips. The strings page in the handbook shows both, and its old note that `ends_with` did not exist is gone.
