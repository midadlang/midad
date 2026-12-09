---
title: "A refused native build says each reason once"
description: "The message from midad build --native-all no longer welds two backends' refusals into one sentence, and a command is named the way the program names it."
date: 2026-12-09
pr: 135
---

`midad build --native-all` used to weld the two layers into one sentence, so a reader had to
unpick which backend refused what, and the inner reason was repeated inside the outer one.
Each backend now gives its own reason once, after a colon, and a command is named the way
the program names it rather than by an internal path. A C compiler that fails is reported
once as "the C backend could not build it", where it used to stack two prefixes in front of
the compiler's own words.

What you can do now: nothing, because no behaviour changed. If a script matched the old
prefixes on stderr, match the new words instead, and read the message top to bottom: the
first clause says whether there is a native build at all, and each following clause is one
backend's reason.
