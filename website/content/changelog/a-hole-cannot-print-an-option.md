---
title: "A hole cannot print an option or a result"
description: "\"v {o}\" is E0262 with the fix in the message, because a hole has no call in sight to read; an explicit str(o) keeps its warning."
date: 2026-12-08
pr: 107
---

`"v {o}"` with `o = Some(1)` printed `Some(1)`, and with a result it printed `None`, which is the silent surprise the hole rule exists to prevent. A written `str(o)` warns (`W011`) because the program asked for that call and a reader can see it at the call site; a hole has no call in sight, so it is now `E0262`, with the fix in the message: bind the text first, `let t = unwrap_or(o, "");`, then `{t}`. An explicit `print(str(o))` keeps its warning, since that is the program's own choice. Every backend was made to say what it does with a hole rather than each of them formatting one its own way, so a hole and a `str(...)` call cannot drift apart, and a check over every `.md` file in the repository found no program that printed an option through a hole.

What you can do now: run `midad check` and read `midad explain E0262`; a program that formatted an option through a hole now gets the error and the fix instead of `Some(1)` in its output.
