# Time, offsets and zones

A time in midad is one number: milliseconds since the Unix epoch, `i64`. There
is no date type and no zone type, so a time is stored in JSON, compared with
`>` and `<`, and passed around like any other integer. Five builtins take that
number or answer it: `time.now`, `time.iso`, `time.date`, `time.parse` and
`time.add_days`.

This page says what those five do, what the two renderings take as an optional
offset, and where the rules for a named zone would come from, with the decision
and the reasons.

## The offset argument

`time.iso(ms, offset)` and `time.date(ms, offset)` render a time in a fixed
offset:

```
time.iso(1767225600123)            2026-01-01T00:00:00.123Z
time.iso(1767225600123, "+02:00")  2026-01-01T02:00:00.123+02:00
time.date(1767225600123, "-05:00") 2025-12-31
time.iso(1767225600123, "UTC")     2026-01-01T00:00:00.123Z
```

The grammar is `Z`, `UTC` (either case), or `+HH:MM` / `-HH:MM`. Zero prints
`Z`, so `time.iso(t, "UTC")` and `time.iso(t)` are the same string and every
call written before this argument existed answers exactly what it used to.
Fourteen hours either way is the limit, because that is as far as a real place
is; anything beyond it, anything that is not that shape, and any zone name is a
runtime error that echoes the text that was passed:

```
time.iso(0, "Africa/Cairo")
`time.iso`: an offset looks like "+02:00", "-05:00" or "Z", got "Africa/Cairo"
```

`time.parse` already reads an offset in the text it is given
(`2026-03-01T12:30:00+02:00`) and answers milliseconds, so it needs no second
argument.

An offset is the caller's arithmetic stated once. It is exact for what it
claims, and it says nothing about a place: Cairo is `+02:00` in January and
`+03:00` in July. A page that shows a local time either names the offset it
knows applies or is wrong for part of the year, which is why the next section
matters.

## Where zone rules come from: the decision

A named zone is not an offset. It is a rule set with a history and, in most of
the world, two changes a year, and the rules change by government decision:
Egypt moved back to summer time in 2023 after seven years without it. A table
written by hand here would be wrong within a season of any such decision.

The data that solves this is the IANA time zone database, published as TZif
files (RFC 8536), one small file per zone: `Africa/Cairo` is 2.4 KB,
`America/New_York` 3.5 KB, `Australia/Lord_Howe` 1.8 KB. The database is in the
public domain.

**Decided (Dec 2026): read the host's database, and parse TZif in
`midad-core`.** The runtime opens `/usr/share/zoneinfo/<Zone>`, honouring
`TZDIR` when it is set, and reads the transitions itself. Where the database is
not installed, a zone is refused by name with that reason, which is a sentence a
program can act on. The runtime already reads a system path this way for
`/dev/urandom`, so this adds no new class of access, and it adds no dependency
and no vendored bytes to a crate that every build and the wasm target compile.

The alternatives, and why not now:

| Carrier | What it buys | What it costs |
| --- | --- | --- |
| Host tz database, TZif parsed in core (chosen) | Exact wherever tzdata is installed, no bytes shipped, no new dependency | Refuses where there is no database (a slim container, Windows, wasm); a TZif reader of about 300 lines to write and keep |
| Embed the database at build time, as Go's `time/tzdata` does | Exact and self-contained, including wasm | Roughly 0.5 to 1 MB in the binary, and a refresh twice a year or the binary is quietly wrong for a country that changed its rules |
| A crate (`chrono-tz`, `tz-rs` with `tzdb`) | Fastest to write | Puts a table-heavy dependency in `midad-core`, in every binary and the wasm build, and still needs the same refresh |
| A hand-written offset table | Nothing that stays true | Wrong within a season of any change, and wrong silently |

The embedded copy is not rejected, it waits: it is the right answer for a
program that must be one binary with no system database, and it reuses the same
reader when someone needs it.

## Rules for the zone work, agreed in advance

- A local time that occurs twice, when clocks go back, resolves to the earlier
  instant, the first occurrence.
- A local time that does not exist, when clocks go forward, is `None` from
  `time.parse`. It is never an abort: `time.parse` answers an option for exactly
  this reason.
- A zone name is data, not a path. It is validated against letters, digits,
  `_`, `-` and `/`, with no `..` and no leading `/`, before it is joined to the
  database directory, and a test tries `../../etc/passwd` and asserts the
  refusal. Without that, a zone name is a file read.
- Tests pin a handful of TZif files in the repository, so a run does not depend
  on which tzdata version the machine happens to have, and one separate test
  reads the host database when it is present.

## The two zone builtins

`time.zone(ms, name)` renders an instant in a named zone, at the offset that
zone has at that instant:

```
time.zone(1767225600123, "Africa/Cairo")        2026-01-01T02:00:00.123+02:00
time.zone(1782864000000, "Africa/Cairo")        2026-07-01T03:00:00.000+03:00
time.zone(1767225600123, "Australia/Lord_Howe") 2026-01-01T11:00:00.123+11:00
```

`time.parse_zone(text, name)` reads a local time in a named zone and answers an
option of milliseconds. The text must not carry an offset of its own: a local
time and the zone it is local to are the two halves of one answer, and a third
would contradict them.

A name the database does not have, and a machine with no database at all, are
both refused at run time with a message that names the zone. Nothing falls back
to UTC.

## The reader

`crates/midad-core/src/tzif.rs` parses the files itself: the transition table,
the type table, and the rule in the footer that governs dates past the last
stored transition, which is what makes a date in 2060 come out right. It is
about 400 lines, no dependency, and it reads eight-byte transitions so the
answer does not stop in 2038.

The name is validated before it is joined to the directory: letters, digits,
`_`, `-` and `+` inside components, separated by `/`, with no empty component,
no `.`, no `..` and no leading `/`. A test asserts that `../../etc/passwd` is
refused and never resolves to a file.

Tests pin five files in `crates/midad-core/tests/fixtures/tzif/`, from tzdata
2025b, so a run never depends on which version the machine has: Cairo (a zone
that moved back to summer time in 2023), Lord Howe (a half-hour of daylight
saving), London, New York and Kolkata. One more test reads the host database
when it is present and skips when it is not, so a machine without tzdata tests
the refusal rather than failing.

## What carries zones today

The interpreter. A Cranelift build and the C backend both refuse `time.*` by
name, as `docs/BUILTIN-SUPPORT.md` records, and native parity is the second
half: the C runtime and `midad-rt` would read the same TZif files.

## What is not here

- The embedded database. It waits for a program that must be one binary with no
  system database; it reuses the same reader.
- Formatting patterns, month names, and `time.diff`. Two times are two numbers:
  subtract them for milliseconds.
