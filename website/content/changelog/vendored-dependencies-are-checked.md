---
title: "A vendored dependency is now checked, not trusted"
description: "midad vendor writes midad.lock, midad check refuses a copy that no longer matches it, and midad vendor --update refreshes it."
date: 2026-12-08
pr: 116
---

`midad vendor` now records what it copied in a lockfile at the project root, `midad.lock`,
with one block per dependency: where the copy lives, where it came from, the version (from
`--version`, or `git describe` when the source is a git work tree, or the commit for a URL),
the commit when there is one, a hash over the file list, and the sha256 of every file. From
there `midad check` refuses a copy that does not match the lockfile, whether a file changed,
a file is missing, a `.md` file is not listed, the directory is gone, or the `hash` line
disagrees with the `file` lines. That refusal is E0405, it prints with the copy's path and
the command that repairs it, and `check --json` reports it with a null position so a script
can catch it like any other error. `midad vendor --update` re-reads a dependency from the
source the lockfile records, rewrites the files that changed, deletes the files the source
no longer has, and puts back a copy that was edited by hand, naming the file in its output.

What you can do now: run `midad vendor <src> --into <dir>` once on an existing project to
start recording, then let `midad check` in CI catch a dependency that drifted instead of
finding out from a build that behaved differently. Existing projects need no change before
that first run.
