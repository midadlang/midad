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
`let ys = sort(xs)` is not a program.

Sorting by a key now has a form: `sort_by(xs, "field")` (Dec 9) sorts a list of
maps in place by one named field, and refuses when an element is not a map, the
field is missing on one of them, or the values are not all ints, all floats or
all strings. That is the deliberate limit until the language can express a key:
with no closures, a field name is the whole of what a key can be.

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

`at_or` and `sort_by` (Dec 9). `at` answers none on a bad index and the checker
then refuses the program that uses it as a value, which left `at` with no way to
write "this element or a default"; `at_or(xs, i, d)` answers `d` instead. And
`sort_by(xs, "field")` is the sorted-by-a-key call this list recorded as having
no form.

`url_encode` and `url_decode` (Dec 9): percent-encoding for a query string, and
the inverse with `+` read as a space.

## Not on this list

Anything that changes an existing builtin's meaning, and anything that would let
a program reach outside the grant model. Those are not conveniences.
