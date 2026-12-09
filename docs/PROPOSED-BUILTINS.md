# Builtins asked for, and what to do until they exist

A list, not a promise. Nothing here is in the language; the language is at 0.4.x
and new builtins are new surface, so each one waits for a decision. What each
entry has to carry is the case that asked for it and the workaround that works
today, so a program can be written now and the list can be decided later.

The requests come from a field report after two days of building a four-service
app on 0.4.0 (#50).

## `url_encode(s: string): string`

**What it would do.** Percent-encode a string for use in a query string or a
path segment: space becomes `%20`, `&` becomes `%26`, and everything outside the
unreserved set is escaped.

**Why a program needs it.** Every call to another service with a query string
needs it: `"/food?q=" + url_encode(term)`. Without it, a search term with a
space or an `&` builds a URL that means something else, and the failure is
silent on the calling side.

**Today.** The query is built by hand, or the read is turned into a `http_post`
with a JSON body, which is what the field report did for three endpoints. A
program that must do it in midad can encode by hand over `chars(s)` and a table,
which is a page of code nobody wants twice.

## `abs(n: number): number`

**What it would do.** The absolute value of a number, and of a float.

**Why a program needs it.** Differences, deltas and distances: a report that
says how far apart two numbers are needs it on every line.

**Today.** `if (n < 0) { -n } else { n }`, inline or as a helper per program.

## `min(a, b)` and `max(a, b)`

**What they would do.** The smaller and the larger of two numbers, with the same
types in and out.

**Why a program needs it.** Clamping a page size, a timeout or a score. The field
report wrote both as loops.

**Today.** `if (a < b) { a } else { b }`, which is fine once and noise at twenty
call sites.

## `sort` is not missing; a sorted copy is

Worth recording because it was reported as missing: `sort(xs)` exists and sorts
the list in place, like `push` and `put`, and it answers nothing. What does not
exist is a call that returns a sorted copy and leaves the argument alone, so
`let ys = sort(xs)` is not a program, and sorting by a key has no form at all.

**Today.** Copy the list first, or sort the original when its order does not
matter.

## Not on this list

Anything that changes an existing builtin's meaning, and anything that would let
a program reach outside the grant model. Those are not conveniences.
