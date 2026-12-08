---
title: Time
description: time.now, time.iso, time.date, time.parse and time.add_days — milliseconds since the epoch, UTC, and the two conversions that matter.
---

# Time

There is one representation and it is a number: **milliseconds since the Unix
epoch, UTC**. Every `time.*` builtin either takes that number or answers it, so
a time can be stored in JSON, compared with `>` and `<`, and passed around like
any other integer. There is no date type and no timezone handling: everything is
UTC, and a local time is something you format on the way out.

## The clock and the two renderings

````exec
let now = time.now();
print(str(type_of(now)));
print(str(len(time.iso(now))));
print(str(len(time.date(now))));
````

```output
number
24
10
```

`time.now` answers milliseconds. `time.iso` renders one as an ISO-8601 timestamp
with milliseconds and a `Z`, which is 24 characters, and `time.date` renders
just the `YYYY-MM-DD` part, which is 10. Both are the shape to write into a log
line, a JSON field or a file name.

## A fixed offset

````exec
let t = unwrap_or(time.parse("2026-01-01T00:00:00Z"), 0);
print(time.iso(t, "+02:00"));
print(time.date(t, "-05:00"));
print(time.iso(t, "UTC"));
````

```output
2026-01-01T02:00:00.000+02:00
2025-12-31
2026-01-01T00:00:00.000Z
```

The second argument is an **offset**, written `"+02:00"`, `"-05:00"`, or `"Z"`
(and `"UTC"`, which is the same). It shifts the rendering and nothing else: the
value is still milliseconds since the epoch, and `time.date` with an offset
gives the date as it is at that offset, which can be the day before or after
the UTC one. Zero prints `Z`, so a program that passes `"UTC"` and one that
passes nothing get the same string. An offset further than 14 hours from UTC is
refused, because no place is.

It is an offset and not a zone: `time.iso` does exactly what you tell it. When
you want the rules for a place, name the place instead.

## A named zone

```
print(time.zone(t, "Africa/Cairo"));       2026-01-01T02:00:00.000+02:00
print(time.zone(1782864000000, "Africa/Cairo"));  2026-07-01T03:00:00.000+03:00
print(time.zone(t, "Australia/Lord_Howe")); 2026-01-01T11:00:00.000+11:00
```

`time.zone` reads the machine's time zone database (the IANA files under
`/usr/share/zoneinfo`, or `TZDIR` when it is set) and applies the offset that
zone has at that instant, so Cairo is `+02:00` in January and `+03:00` in July
without you knowing which. Lord Howe Island is the half-hour case: `+10:30` in
winter, `+11:00` in summer.

`time.parse_zone(text, zone)` goes the other way: a local time with no offset
of its own, read in a named zone, as an option. Two cases need a rule, and both
have one. A local time that does not exist, because the clocks went forward, is
`None`. A local time that happens twice, because they went back, is the earlier
instant.

A name the database does not have is a runtime error that names the zone, not a
silent fall back to UTC. A machine with no database at all refuses every zone
the same way, which is why the offset argument above exists: it needs no data.

The two examples here print lengths rather than the values, because the clock
moves and a documentation page should not.

## Parsing, and moving by days

````exec
let base = unwrap_or(time.parse("2026-12-07T00:00:00Z"), 0);
print(time.iso(base));
print(time.date(base));
print(time.date(time.add_days(base, 1)));
print(str(time.parse("not a date")));
````

```output
2026-12-07T00:00:00.000Z
2026-12-07
2026-12-08
None
```

`time.parse` answers an **option**, so text that is not a timestamp is `None`
rather than an abort, which is what you want on anything a user typed or a
request carried. `time.add_days(ms, n)` moves a time by whole days and answers
milliseconds; `n` may be negative.

Adding milliseconds works too, and is the way to move by anything smaller than a
day: one day is `86400000`, an hour is `3600000`, a minute is `60000`.

## What is not there

- **No zone database.** `time.iso` and `time.date` take a fixed offset such as
  `"+02:00"`, but a name like `"Africa/Cairo"` is refused: nothing here knows
  the rules for that zone, and a guessed offset is wrong for half the year.
- **No `time.diff`.** Two times are two numbers: subtract them for the
  difference in milliseconds.
- **No formatting beyond the two renderings.** `time.iso` and `time.date` are
  the whole surface; there is no pattern syntax and no month names.
- **No `add_months`, `add_seconds` or a duration type.** `time.add_days` and
  plain arithmetic cover the cases that exist today.

Those are on the list. Until they land, the substitute is arithmetic on the
milliseconds, which is why the value is a number in the first place.
