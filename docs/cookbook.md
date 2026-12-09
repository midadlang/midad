# Cookbook

Short, complete programs for the things people actually write. Every one of
these was run with `midad run` on this machine, and the output shown is what it
printed. Each recipe is a whole file: the frontmatter matters, so it is included.

Recipes are ordered from pure computation to programs that touch the outside
world, because that is also the order in which the permission block grows.

## Sum a list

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

    10

## Join and split

```exec
let xs = ["a", "b", "c"];
print(join(xs, ", "));
let parts = split("a,b,c", ",");
print(at(parts, 0) + " and " + at(parts, 2));
```

    a, b, c
    a and c

`split` returns a list, and there is no `xs[i]` syntax: read a position with
`at(xs, i)`. A split that finds no separator returns a one-element list holding
the whole string, not an empty list.

## Parse one line of CSV

```exec
let line = "Dune,412,1965";
let parts = split(line, ",");
let title = at(parts, 0);
let pages = unwrap_or(int.parse(at(parts, 1)), 0);
print(title + " has " + str(pages) + " pages");
```

    Dune has 412 pages

`int.parse` returns `option`, because the field might not be a number. `unwrap_or`
turns that into a default in one call; `if let Some(n)` is the other way.

## Count words

```exec
let text = "the quick brown fox jumps over the lazy dog";
let words = split(text, " ");
print(str(len(words)) + " words");
```

    9 words

## Sum a range on several threads

```exec
let total = 0;
par i in 1..1001 with total {
  total = total + i;
}
print(str(total));
```

    500500

A `par` body may update the accumulator only as `acc = acc + value`, because each
thread keeps its own copy and the copies are added at the end. Any other update
is `E0248`. The end of the range is exclusive.

## A function that can fail, with `?`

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

    ok 42
    err negative

The constructors are `Ok(value)` and `Err(value)`. Both spellings of the return
type work: the flat `result`, and `Result<number, string>`. The payload types in
the parameterised form are accepted and not tracked, so `?` is checked against
the flat kind either way. Before this was fixed, `Result<number, string>`
resolved to `any` and `?` inside it was rejected with `E0246`.

## A function that may have no answer, with `option`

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

    hello

`option` is the flat option type, and `None` / `Some(x)` are the constructors.
`option` and `T?` mean the same thing in a signature.

## Read a file, with the permission written in the file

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

The permission is part of the program, not a flag on the command line. Drop the
`fs_read` line and the checker refuses the file before it runs:

    × E0300: `read_file` on "books.json" is not permitted: missing `fs_read` permission

A computed path needs `"*"` granted explicitly. The runtime checks the target
again on every call, so a wildcard grant is a decision you make in writing.

## Read json and reach into it

    permissions:
      fs_read: ["books.json"]

```exec
if let Some(text) = read_file("books.json") {
  let books = unwrap_or(json_get(text, "books"), []);
  print(str(len(books)) + " books");
}
```

    30 books

`json_get(text, key)` takes json **text**, not a parsed map, and returns
`option`. If you already parsed the document, index it with `get(map, key)`.

## Write json

```exec
let book = {"title": "Dune", "pages": 412, "read": false};
let ok = is_ok(write_file("books.json", json.stringify(book)));
print(str(ok));
```

    true

`write_file` returns a `result`: `Ok(bytes written)` on success, `Err` with the
OS message on failure, so `is_ok` answers the question the old boolean answered
and the message is there when the answer is no. Map keys are sorted on output, so the same value always produces the same
bytes and a test can compare strings.

## A subcommand in the same file

```command:count
if let Some(text) = read_file("books.json") {
  let books = unwrap_or(json_get(text, "books"), []);
  print(str(len(books)) + " books");
}
```

    $ midad run reading_list.md count
    30 books

One Markdown file can hold several `command:NAME` blocks, so a small tool is one
file with several entry points instead of several files.

## An HTML page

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

    <!doctype html><html><head><title>Reading list</title></head><body><h1>Reading list</h1></body></html>

`{{ expr }}` escapes the value. `{{! expr }}` inserts it raw, for markup you built
yourself.

A template takes its data as a map, so one page can be rendered from anywhere:

```exec
let title = "Solaris";
print(html("page", {"title": title}));
```

A hole the map does not bind is a static error (`E0241`), and a name the map
binds shadows whatever the caller has in scope.

## Two routes

    permissions:
      fs_read: ["books.json"]
      listen: ["127.0.0.1:8099"]

    ```route:GET /books
    if let Some(text) = read_file("books.json") {
      return respond(200, json.parse(text));
    }
    return respond(404, "no books.json");
    ```

    ```route:GET /health
    return respond_html(200, "<h1>ok</h1>");
    ```

    $ curl http://127.0.0.1:8099/books
    {"books":[{"pages":412,"title":"Dune"}]}

    $ curl http://127.0.0.1:8099/health
    <h1>ok</h1>

A route body must return a response (`E0210` if it can fall off the end).
`respond` sends json and JSON-encodes a string body; `respond_html` sends the
string as it is.

## Call a C library function

    permissions:
      ffi: ["libm.so.6"]

    ```native:cos
    lib: libm.so.6
    symbol: cos
    sig: (float) -> float
    ```

    ```exec
    print(str(cos(0.0)));
    ```

    1

The `ffi` grant names the exact library. The `sig` line is checked against the
call site, so a wrong argument count is a checker error rather than undefined
behaviour at runtime.

## A value that lives across blocks

```state
visits: number = 0
```

```exec
visits = visits + 1;
print("visit " + str(visits));
```

    visit 1

In the interpreter a `state` value lives for the run; in a server it lives for the
process. It is not per-request storage.

## A library that offers routes

A library cannot serve anything, and it does not have to: it declares functions
that answer a request, and the entry file mounts the ones it wants.

    # lib/api.md
    module: api

    ```fn
    function list(req: map): map {
      return respond(200, {"items": []});
    }
    ```

    # main.md
    imports:
      - ./lib/api.md

    ```route:GET /items api.list
    ```

The fence names the handler, the body stays empty, and `midad check` holds the
contract: one `map` in, one `map` out (`E0257`), a function that exists
(`E0256`), and not both a handler and a body (`E0173`). Two routes with the same
method and path are still `E0204`.

## Vendor a library into a project

    $ midad vendor ~/src/midad-web --into lib/web --version v0.7.0
    4 files vendored into lib/web from ~/src/midad-web
    lib/web recorded in midad.lock at version v0.7.0

The copy carries a `.vendor` file (the path it came from and a fingerprint per
file), and the project records the copy in `midad.lock`: the source, the
version, the commit when there is one, and the sha256 of every file. `midad
check` refuses a copy that no longer matches it:

    error: lib/web/view.md does not match midad.lock: recorded sha256:3f0a…, found sha256:9c11…
      help: run `midad vendor --update lib/web` to take the current bytes and
            record them, or delete its block from midad.lock if you meant to
            fork the copy

Refresh one dependency, or all of them, with `--update`, and pass `--version` to
move one to a different version. A file the source changed is copied, a file it
deleted is removed from the copy, and a file you edited is put back and named in
the output. When the source changed under the same version, `--update` takes the
new bytes and warns that the version no longer names one content; the `commit`
line in the lockfile shows what moved. [DEPENDENCIES.md](DEPENDENCIES.md) has the
format and the rules, and there is no registry or version resolution behind any
of it.

## Middleware, and state that lives for one request

A `before` block runs on every matched request, in the same scope the route body
then runs in. A `return` in it answers the request and the route never runs;
anything it declares is the request's state, so the route reads it without being
handed it.

    permissions:
      listen: ["127.0.0.1:8811"]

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

    $ curl -s 127.0.0.1:8811/me
    no token

    $ curl -s -H 'authorization: secret' 127.0.0.1:8811/me
    {"who":"alice"}

A missing header is `None`, which is why `unwrap_or` gives the empty string
rather than a value that fails at the next `+`.

It runs per request, not per process: a `state` counter bumped inside `before`
moves on every request. A path no route matches is a 404 and never runs it, so
an auth check here costs nothing on a stray request. `before` belongs to the file
that serves the routes: an imported file's `before` block is refused (`E0319`),
because middleware that silently did not run is a hole in an auth check.

## Split a program across files

`main.md` imports a library and calls what it declares, through the library's
module name:

```yaml
imports:
  - ./lib/money.md
```

```exec
print("total " + str(money.total("a:1,b:2")));
```

Want a different name on this side? Ask for one: `- ./lib/money.md as cash`
makes it `cash.total(...)`. Two files may both declare `total`; the module name
is what tells them apart.

`lib/money.md` is a normal midad file whose declarations join the program:

```fn
function total(doc: string): number {
  const lines = split(doc, ",");
  let sum = 0;
  let i = 0;
  while (i < len(lines)) {
    const parts = split(str(at(lines, i)), ":");
    sum = sum + int(at(parts, 1));
    i = i + 1;
  }
  return sum;
}
```

Import a file twice, through two different importers, and it still loads once.
Import two files that both want the same module name and `midad check` refuses
it (`E0312`) instead of picking one: rename one of them with `as`.

## Build it

    midad build --native-all reading_list.md -o reading_list
    midad build --native-all --backend cranelift reading_list.md -o reading_list-cl

Both produce a standalone executable from the same file. Grants are compiled into
the binary, and a program whose target path is computed at runtime is refused
rather than handed a wildcard it did not ask for.

## What these recipes assume

The checker accepted every program above. Where a limit was visible, the recipe
says so instead of hiding it: mixed-type lists are not rejected, the payload
types of `Result<..>` and `Option<..>` are accepted but not tracked, and a string
body passed to `respond` arrives JSON-encoded. `docs/LIMITS.md` is the full list
of what is not checked.
