---
title: Cookbook
description: Short, complete programs for the things people actually write, from summing a list to a small server, with the output the build printed for each one.
---

# Cookbook

Short, complete programs for the things people actually write. Each recipe is a
whole file: the frontmatter matters, so it is included. The recipes run from
pure computation to programs that touch the outside world, which is also the
order in which the permission block grows.

The build runs every recipe it can and asserts the output printed under it. A
recipe that needs a data file, a port or a C library is checked instead of run -
the build has none of those - and the page says so where it happens.

## Sum a list

````midad run total.md
---
midad: "0.1"
module: total
---

```fn
function total(xs: list): number {
  let t = 0;
  let i = 0;
  while (i < len(xs)) {
    t = t + at(xs, i);
    i = i + 1;
  }
  return t;
}
```

```exec
print(str(total([1, 2, 3, 4])));
```
````
```output
10
```

## Join and split

````midad run join.md
---
midad: "0.1"
module: join
---

```exec
let xs = ["a", "b", "c"];
print(join(xs, ", "));
let parts = split("a,b,c", ",");
print(at(parts, 0) + " and " + at(parts, 2));
```
````
```output
a, b, c
a and c
```

`split` returns a list, and there is no `xs[i]` syntax: read a position with
`at(xs, i)`. A split that finds no separator returns a one-element list holding
the whole string, not an empty list.

## Parse one line of CSV

````midad run csv.md
---
midad: "0.1"
module: csv
---

```exec
let line = "Dune,412,1965";
let parts = split(line, ",");
let title = at(parts, 0);
let pages = unwrap_or(int.parse(at(parts, 1)), 0);
print(title + " has " + str(pages) + " pages");
```
````
```output
Dune has 412 pages
```

`int.parse` returns `option`, because the field might not be a number.
`unwrap_or` turns that into a default in one call; `if let Some(n)` is the other
way.

## Count words

````midad run words.md
---
midad: "0.1"
module: words
---

```exec
let text = "the quick brown fox jumps over the lazy dog";
let words = split(text, " ");
print(str(len(words)) + " words");
```
````
```output
9 words
```

## Sum a range on several threads

````midad run par.md
---
midad: "0.1"
module: par
---

```exec
let total = 0;
par i in 1..1001 with total {
  total = total + i;
}
print(str(total));
```
````
```output
500500
```

A `par` body may update the accumulator only as `acc = acc + value`, because
each thread keeps its own copy and the copies are added at the end. Any other
update is `E0248`. The end of the range is exclusive.

## A function that can fail, with `?`

````midad run parse.md
---
midad: "0.1"
module: parse
---

```fn
function parse_positive(s: string): result {
  let n = int.parse(s)?;
  if (n < 0) {
    return Err("negative");
  }
  return Ok(n);
}
```

```exec
if let Ok(n) = parse_positive("42") {
  print("ok " + str(n));
}
if let Err(e) = parse_positive("-1") {
  print("err " + e);
}
```
````
```output
ok 42
err negative
```

The constructors are `Ok(value)` and `Err(value)`. Both spellings of the return
type work: the flat `result`, and `Result<number, string>`. The payload types in
the parameterised form are accepted and not tracked, so `?` is checked against
the flat kind either way.

## A function that may have no answer, with `option`

````midad run first.md
---
midad: "0.1"
module: first
---

```fn
function first_word(text: string): option {
  let parts = split(text, " ");
  if (len(parts) == 0) {
    return None;
  }
  return Some(at(parts, 0));
}
```

```exec
if let Some(w) = first_word("hello there") {
  print(w);
}
```
````
```output
hello
```

`option` is the flat option type, and `None` / `Some(x)` are the constructors.
`option` and `T?` mean the same thing in a signature.

## Read a file, with the permission written in the file

The build checks this one rather than running it: the file it reads is not part
of the site build.

````midad check books.md
---
midad: "0.1"
module: cb
permissions:
  fs_read: ["books.json"]
---

```exec
if let Some(text) = read_file("books.json") {
  print(str(len(text)) + " bytes");
}
```
````

The permission is part of the program, not a flag on the command line. Drop the
`fs_read` line and the checker refuses the file before it runs:

```
× E0300: `read_file` on "books.json" is not permitted: missing `fs_read` permission
```

A computed path needs `"*"` granted explicitly. The runtime checks the target
again on every call, so a wildcard grant is a decision you make in writing.

## Write json

````midad run write.md
---
midad: "0.1"
module: write
permissions:
  fs_write: ["out.json"]
---

```exec
let book = {"title": "Dune", "pages": 412, "read": false};
let ok = is_ok(write_file("out.json", json.stringify(book)));
print(str(ok));
```
````
```output
true
```

`write_file` returns a `result`: `Ok(bytes written)` on success, `Err` with the
OS message on failure, so `is_ok` answers the question the old boolean answered
and the message is there when the answer is no. Map keys are sorted on output, so the same value always produces the same
bytes and a test can compare strings.

## An HTML page

````midad run page.md
---
midad: "0.1"
module: page
---

```html:page
doctype html
html
  head
    title {{ title }}
  body
    h1 {{ title }}
```

```exec
let title = "Reading list";
print(html("page"));
```
````
```output
<!doctype html><html><head><title>Reading list</title></head><body><h1>Reading list</h1></body></html>
```

`{{ expr }}` escapes the value and `{{! expr }}` inserts it raw, for markup you
built yourself. A template takes its data as a map, so one page can be rendered
from anywhere, and a name the map binds shadows whatever the caller has in
scope. A hole the map does not bind is a static error (`E0241`).

## Two routes

Checked, not run: a file with a route binds a port, and the build does not start
servers.

````midad check routes.md
---
midad: "0.1"
module: routes
permissions:
  listen: ["127.0.0.1:8099"]
---

```route:GET /books
return respond(200, {"books": []});
```

```route:GET /health
return respond_html(200, "<h1>ok</h1>");
```
````

A route body must return a response (`E0210` if it can fall off the end).
`respond` sends json and JSON-encodes a string body; `respond_html` sends the
string as it is. [Routes and serving](handbook/routes.md) has the rest.

## A value that lives across blocks

````midad run visits.md
---
midad: "0.1"
module: visits
---

```state
visits: number = 0
```

```exec
visits = visits + 1;
print("visit " + str(visits));
```
````
```output
visit 1
```

In the interpreter a `state` value lives for the run; in a server it lives for
the process. It is not per-request storage.

## Middleware, and state that lives for one request

A `before` block runs on every matched request, in the same scope the route body
then runs in. A `return` in it answers the request and the route never runs;
anything it declares is the request's state, so the route reads it without being
handed it. Checked, not run, for the same reason as the routes above.

````midad check before.md
---
midad: "0.1"
module: before
permissions:
  listen: ["127.0.0.1:8811"]
---

```before
let headers = unwrap_or(get(req, "headers"), {});
let token = unwrap_or(get(headers, "authorization"), "");
if token != "secret" {
  return respond(401, "no token");
}
let who = "alice";
```

```route:GET /me
return respond(200, {"who": who});
```
````

A missing header is `None`, which is why `unwrap_or` gives the empty string
rather than a value that fails at the next `+`. It runs per request, not per
process. A path no route matches is a 404 and never runs it, so an auth check
here costs nothing on a stray request. `before` belongs to the file that serves
the routes: an imported file's `before` block is refused (`E0319`), because
middleware that silently did not run is a hole in an auth check.

## Split a program across files

`main.md` imports a library and calls what it declares through the library's
module name, `money.total(...)`. Want a different name on this side? Ask for one:
`- ./lib/money.md as cash` makes it `cash.total(...)`. Two files may both declare
`total`; the module name is what tells them apart.

A running example of this, with both files, is on [Modules and
imports](handbook/modules.md) - it is executed there, and this page does not run
a second copy of it.

## Call a C library function

Checked, not run: the grant names a library the build machine may not have.

````midad check cos.md
---
midad: "0.1"
module: cos
permissions:
  ffi: ["libm.so.6"]
---

```native:cos
lib: libm.so.6
symbol: cos
sig: (float) -> float
```

```exec
print(str(cos(0.0)));
```
````

The `ffi` grant names the exact library. The `sig` line is checked against the
call site, so a wrong argument count is a checker error rather than undefined
behaviour at runtime. [Calling a native library](handbook/native.md) covers
the rest.

## A library that offers routes

A library cannot serve anything, and it does not have to: it declares functions
that answer a request, and the entry file mounts the ones it wants. The fence
names the handler, the body stays empty, and `midad check` holds the contract:
one `map` in, one `map` out (`E0257`), a function that exists (`E0256`), and not
both a handler and a body (`E0173`). Two routes with the same method and path
are still `E0204`.

## Vendor a library into a project

```sh
midad vendor ~/src/midad-web --into lib/web
# 4 files vendored into lib/web from ~/src/midad-web
```

The copy carries a `.vendor` file: the path it came from and a fingerprint per
file. `midad check` compares the two, so a vendored file edited in place is a
warning rather than a silent difference:

```
W003: lib/web/view.md has changed since it was vendored from ~/src/midad-web
```

Refresh with the same command, or delete `.vendor` if you meant to fork the
copy. This is drift detection; there is no version resolution behind it.

## Build it

```sh
midad build --native-all reading_list.md -o reading_list
midad build --native-all --backend cranelift reading_list.md -o reading_list-cl
```

Both produce a standalone executable from the same file. Grants are compiled
into the binary, and a program whose target path is computed at runtime is
refused rather than handed a wildcard it did not ask for.

## What these recipes assume

The checker accepted every program above. Where a limit is visible, the recipe
says so instead of hiding it: mixed-type lists are not rejected, the payload
types of `Result<..>` and `Option<..>` are accepted but not tracked, and a
string body passed to `respond` arrives JSON-encoded. [What does not work
yet](limits.md) is the full list of what is not checked.

## A web app, not just routes

[midad-web](web/index.md) is the web library that ships in the repository: eight
modules for requests, responses, validation, sessions, passwords, views and
calling another service, and a
demo app that the build serves on every run of this site.
