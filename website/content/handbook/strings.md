---
title: Strings
description: len, split, join, trim, case, replace, substr and chars, and turning text into numbers — what each one answers, and where the edges are.
---

# Strings

A string is UTF-8 text, and the string builtins count in characters rather than
bytes: `len("héllo")` is 5, and `substr("héllo", 0, 2)` is `hé`. Everything in
this chapter is one of the 72 builtins listed in the
[builtins reference](../reference/builtins.md).

## Sizes, splitting, joining

````exec
let s = "  Ada, Grace, Alan  ";
let trimmed = trim(s);
print(trimmed);
print(str(len(trimmed)));
let parts = split(trimmed, ", ");
print(str(len(parts)));
print(join(parts, " | "));
print(upper("midad"));
print(lower("MIDAD"));
````

```output
Ada, Grace, Alan
16
3
Ada | Grace | Alan
MIDAD
midad
```

`trim` takes whitespace off both ends. `split` answers a list of the pieces, and
`join` puts a list of strings back together with a separator you choose. The
separator must be a non-empty string, and the checker says so before the program
runs: `split(s, "")` is a type error, not a runtime one.

`len` answers the number of characters, elements or keys, so it works on a
string, a list and a map with the same call. There is no `.length` property.

`upper` and `lower` are the only case builtins. On the C backend they are
refused by name and `--native-all` builds them with Cranelift instead, so they
run natively either way.

## Searching and cutting

````exec
let s = "hello world";
print(replace(s, "world", "midad"));
print(str(contains(s, "world")));
print(str(starts_with(s, "hello")));
print(str(ends_with(s, "world")));
print(substr(s, 0, 5));
print(substr(s, 6, 5));
let cs = chars("abc");
print(str(len(cs)));
print(str(at(cs, 1)));
````

```output
hello midad
true
true
true
hello
world
3
b
```

`substr(s, start, length)` is counted in characters and answers the slice.
`contains` asks about a substring, or about membership when the first argument
is a list. `replace` replaces every occurrence of a plain substring: it is not a
pattern, because the language has no regular expressions. `chars` gives you the
string as a list of one-character strings, which is how you walk text when you
need to build something new rather than slice it.

## Encoding for a URL

````exec
let q = url_encode("green tea & honey");
print(q);
print(url_decode(q));
print(url_decode("a+b%20c"));
````

```output
green%20tea%20%26%20honey
green tea & honey
a b c
```

`url_encode` leaves the unreserved set (`A-Z`, `a-z`, `0-9`, `-`, `_`, `.`, `~`)
alone and writes every other byte of the UTF-8 form as `%XX`, uppercase, so a
query string built by hand means what it says:
`"/food?q=" + url_encode(term)`. `url_decode` is the inverse, and it reads `+`
as a space because that is what a query string means by it. A `%` without two
hex digits, or a run of escapes that is not valid UTF-8, stops the program
rather than answering something else.

## Text into numbers, numbers into text

````exec
let n = int.parse("42");
print(str(n));
print(str(int.parse("4x")));
print(int_or("4x", 0));
print(str(float.parse("2.5")));
print(str(float_or("no", 1.0)));
print(str(int("7")));
print(str(float("7")));
print(str(int(7.9)));
````

```output
Some(42)
None
0
Some(2.5)
1
7
7
7
```

Two shapes, and the difference matters:

- `int.parse` and `float.parse` answer an **option**, so bad input is a value
  you handle (`None`), never an abort. This is the pair to use on anything that
  came from a request, a file or a user.
- `int_or` and `float_or` take the fallback as a second argument, for when a
  default is what you want and `None` would be noise.
- `int(x)` and `float(x)` convert a value that is already a number, a float or a
  numeric string, and a string that is not numeric is a **runtime error**. Use
  them on data you trust, such as a list element you wrote yourself.
- `int(7.9)` truncates to `7`.

`str(x)` goes the other way for any value, and lists and maps come out as
compact JSON, which is what makes `print(str(xs))` the quickest way to look at
a list.

## What is not there

The string surface is deliberately small, and it is honest to say where it
stops:

- **No `index_of`, `repeat`, `pad`, `trim_start` or `trim_end`.** A search in a
  string or a list is a loop over `chars` or `at`.
- **No slice on lists.** `substr` is for strings only; a list is read with `at`
  and `len`.
- **No regex, no case folding beyond `upper`/`lower`, no locale.** `replace` and
  `split` work on literal strings.

Those absences are on the list to close, and until they close the substitute is
a short loop rather than a builtin.
