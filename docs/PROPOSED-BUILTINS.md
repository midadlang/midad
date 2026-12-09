# Builtins asked for, and what to do until they exist

A list, not a promise. Nothing here is in the language; the language is at 0.4.x
and new builtins are new surface, so each one waits for a decision. What each
entry has to carry is the case that asked for it and the workaround that works
today, so a program can be written now and the list can be decided later.

The requests come from a field report after two days of building a four-service
app on 0.4.0 (#50).

## `sort` is not missing; a sorted copy is

Worth recording because it was reported as missing: `sort(xs)` exists and sorts
the list in place, like `push` and `put`, and it answers nothing. What does not
exist is a call that returns a sorted copy and leaves the argument alone, so
`let ys = sort(xs)` is not a program, and sorting by a key has no form at all.

**Today.** Copy the list first, or sort the original when its order does not
matter.

## Landed since this list was written

`abs`, `min` and `max` (Dec 9), with `round`, `floor` and `ceil` alongside them.
`abs` keeps the type it was given, `min` and `max` answer the smaller or larger
of two numbers of one type, and the three rounding calls answer a whole number
as an int. An int with a float in one call is refused on every path rather than
widened, because the language has no implicit numeric conversion.

`ends_with` and `lines` (Dec 9): the other half of `starts_with`, and the other
half of `split` with the `\r` of a CRLF file already off.

`url_encode` and `url_decode` (Dec 9): percent-encoding for a query string, and
the inverse with `+` read as a space.

## Not on this list

Anything that changes an existing builtin's meaning, and anything that would let
a program reach outside the grant model. Those are not conveniences.
