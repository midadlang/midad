# Getting started with midad

An midad program is a Markdown file. Prose is documentation; fenced blocks are
code. A file only runs when its frontmatter says `midad: "0.1"` (the older
`mdx: "0.1"` spelling still works), so a plain note never executes.

## Install

From a checkout, with Rust and (for the C backend) a C compiler:

    sh install.sh                 # installs to ~/.local/bin
    PREFIX=/usr/local sh install.sh
    midad --help

## Your first program

Save this as `hello.md`:

    ---
    midad: "0.1"
    module: hello
    ---

    # Hello

    ```fn
    function greet(name: string): string {
      return "hello, " + name + "!";
    }
    ```

    ```exec
    print(greet("world"));
    ```

    $ midad run hello.md
    hello, world!

`midad check hello.md` type-checks it without running anything, and
`midad fmt hello.md` rewrites the blocks' indentation in place.

## Compile it

`--native` compiles one function to machine code and gives you an executable
that calls it; `--native-all` compiles the whole program.

    $ midad build hello.md --native greet -o greet
    built greet (native executable)
    $ ./greet midad
    hello, midad!

A native binary keeps the permission checks: grants are baked in at build time,
and a program whose target path is computed at runtime is refused rather than
given a wildcard it did not ask for. Routes and commands still need the
interpreter (`midad run`, or a bundled build).

## The language

- Types: `number` (64-bit integer), `float`, `string`, `boolean`, `list`, `map`,
  `option`, `result`, `any`, `void`. No implicit conversion between `number` and
  `float`: write `1.0`.
- `const` (cannot be reassigned) and `let` (can), `if` / `else`, `while`, early
  `return`. Conditions must be `boolean`.
- Strings: `"a" + "b"`, `==` / `!=`, `len(s)`, `split`, `replace`, `str(x)`.
- A string can carry values: `"price {p:.2f}"` inserts `p` with two decimals
  and `"n {n}"` inserts it the way `str(n)` does. `{{` and `}}` write a literal
  brace, and a lone `{` is a compile error.
- Lists and maps are values with copy-on-write semantics, so `push(b, x)` on a
  copy leaves the original alone. `push`, `set_at` and `sort` change their first
  argument and answer nothing; write them as statements:

```exec
let xs = [1, 2, 3];
push(xs, 4);
print(str(len(xs)) + " " + str(at(xs, 3)));

let m = {"title": "Dune", "pages": 412};
print(get(m, "title") + " " + str(get(m, "pages")));
```

    4 4
    Dune 412

A missing key is `None`, so `unwrap_or` is what you reach for:

```exec
let m = {"title": "Dune"};
print(str(is_none(get(m, "absent"))));
print(unwrap_or(get(m, "absent"), "untitled"));
print(unwrap_or(get(m, "title"), "untitled"));
```

    true
    untitled
    Dune

## Options and results

`option` is a flat type: `Some(x)` wraps a value, `None` is empty. `result`
carries `Ok(v)` or `Err(e)`. `?` unwraps a `Some`/`Ok` or returns the empty case
from the function you are in.

```fn
function pick(flag: boolean): option {
  if (flag) {
    return Some("midad");
  }
  return None;
}

function divide(a: number, b: number): result {
  if (b == 0) {
    return Err("divide by zero");
  }
  return Ok(a / b);
}
```

```exec
const a = pick(true);
print(str(is_some(a)));
print(unwrap_or(a, "default"));
print(unwrap_or(pick(false), "default"));
if let Ok(v) = divide(9, 3) {
  print(str(v));
}
if let Err(e) = divide(1, 0) {
  print(e);
}
```

    true
    midad
    default
    3
    divide by zero

## Files, json, http

Every one of these needs its capability granted in the frontmatter; without it
`midad check` rejects the call with `E0300`:

    ---
    midad: "0.1"
    module: files
    permissions:
      fs_read: ["data.json"]
      fs_write: ["out.txt"]
      net: ["https://example.com"]
    ---

A grant names an exact path. A call whose target is computed (a path from a
function argument, say) needs the wildcard `"*"` or a directory grant such as
`fs_read: ["data/"]`, and the runtime checks the resolved target again on every
call. A `net` grant names a scheme and host and covers every path under it, not
another host.

    write_file("out.txt", "some text");       // result: Ok(bytes), Err(the OS message)
    read_file("out.txt");                     // option: None on failure
    http_get("https://example.com");          // option, in-process client, 30s cap
    json_get(text, "title");                  // option, from json *text*
    json.parse(text);                         // the parsed value, None on bad json

`json_get` takes json text; once you have a parsed value, read it with `get`.

## A server in one file

Routes are blocks, the `before` block runs on every matched request, and
`html:NAME` is a template rendered with `html("NAME", {...})`:

    ---
    midad: "0.1"
    module: app
    permissions:
      listen: ["127.0.0.1:8822"]
    ---

    ```state
    notes: list = [];
    ```

    ```html:page
    doctype html
    html
      body
        h1 {{ title }}
        | {{! body }}
    ```

    ```before
    let user = unwrap_or(get(get(req, "headers"), "x-user"), "anonymous");
    ```

    ```route:GET /
    return respond_html(200, html("page", {"title": "Notes", "body": "<p>" + str(len(notes)) + " notes</p>"}));
    ```

    ```route:POST /notes
    push(notes, {"title": get(req, "body")});
    return respond(201, {"count": len(notes)});
    ```

    $ midad run app.md
    midad: listening on http://127.0.0.1:8822

    $ curl -s -X POST 127.0.0.1:8822/notes -d '"buy ink"'
    {"count":1}

    $ curl -s 127.0.0.1:8822/
    <!doctype html><html><body><h1>Notes</h1><p>1 notes</p></body></html>

A route whose body would be one call can name its handler instead, which is how
a library offers a route the entry file mounts: `route:GET /items api.list`, with
`function list(req: map): map` declared in `api`.

`req` is a map of `method`, `path`, `params`, `query`, `headers`, `body` and
`ctx` (the map a `before` block's declarations are copied into).
`state` lives for the process; what a `before` block declares lives for one
request and is in scope for the route. A route body must return a response: one
that falls off the end is `E0210`, not an empty 200.

## Split it into files

    ---
    midad: "0.1"
    module: main
    imports:
      - ./lib/money.md
    ---

    ```exec
    print("total " + str(money.total("a,b,c")));
    ```

`lib/money.md` is an ordinary midad file, and its declarations are reached
through its module name. Ask for another name with `- ./lib/money.md as cash`,
which gives you `cash.total(...)`.

An import adds declarations only: a library's `exec`, routes, commands and
`before` blocks do not join the program, and each one is reported rather than
dropped silently. Permissions do not flow either: the entry file's frontmatter
is the only grant.

## Project layout

`midad new` writes a project laid out the way midad expects:

    midad.toml          the project marker: `midad run .` starts here
    main.md             the entry file: imports, routes, the exec block
    routes/health.md    handler functions, mounted by main.md
    lib/greeting.md     your own modules
    native/adder.c      C and C++ the program calls through `extern`
    README.md           what the project is

Files are `.md`. A program is any Markdown file whose frontmatter says
`midad: "0.1"`; the editor extension also associates `.midad.md`, so a program
and a plain Markdown note can sit in the same folder and the editor knows which
is which. Both suffixes run.

The folders are a convention, not a rule, and five names belong to it: `routes/`
for handlers, `lib/` for your own code, `vendor/` for other people's libraries
that `midad vendor` copied in, `tests/` for programs that check the project
rather than serve it, and `native/` for the C and C++ sources `[native]` in
`midad.toml` builds (see [FFI.md](FFI.md)). An imported file outside those folders is a warning, not
an error:

    W007: imported module `store.md` is outside the conventional layout
      help: put your own modules in `lib/`, handlers in `routes/`, and copies
            of other people's libraries in `vendor/`

The program still checks and runs. The warning is there because a project with
its modules scattered next to the entry file is hard to read: `main.md` should
say what is served, `routes/` should hold the code behind each path, and a
stranger should be able to tell your code from a vendored library at a glance.
A single-file program needs none of this and stays at the project root.

## Using a library

There is no package manager. A library is a directory of `.md` files that import
each other, and using it means copying it into your project:

    $ midad vendor ~/src/midad-web --into lib/web --version v0.7.0
    8 files vendored into lib/web from ~/src/midad-web
    lib/web recorded in midad.lock at version v0.7.0

That copies the `.md` files, writes `lib/web/.vendor` (a fingerprint of each file
and the path it came from), and records the copy in `midad.lock` at the project
root: the source, the version, the commit when there is one, and the sha256 of
every file. `midad check` refuses a copy that no longer matches the lockfile:

    $ midad check .
    error: lib/web/view.md does not match midad.lock: recorded sha256:3f0a…,
    found sha256:9c11…
      help: run `midad vendor --update lib/web` to take the current bytes and
            record them, or delete its block from midad.lock if you meant to
            fork the copy
    1 error(s), 0 warning(s)

`midad vendor --update lib/web` re-reads one dependency from the source it came
from, `--update` with no directory refreshes every dependency the lockfile
records, and `--version` is how a dependency moves to a different version.
[DEPENDENCIES.md](DEPENDENCIES.md) has the format, and what happens when the
source changed under the same version.

A fingerprint, not a signature: it notices accidental drift, which is the job,
and it will not stop anyone who wants to forge it. Vendoring is flat (the
library's own subdirectories are not copied) because a nested copy would change
the relative paths its files import each other by.

## CLI

    midad check file.md                 # type-check, lint and audit permissions
    midad run file.md [--listen ADDR]   # run the exec block, and serve routes if any
    midad run file.md <command>         # run a ```command block
    midad build file.md -o app          # bundle interpreter + source into one file
    midad build file.md --native f -o app      # AOT-compile function f
    midad build file.md --native-all -o app    # AOT-compile the whole program
    midad fmt file.md [--check|--stdout]
    midad ast file.md                   # dump the AST
    midad vendor <dir> [--into DIR]     # copy a library's .md files into a project

## Where to go next

- `docs/tutorial.md`: one program, built in steps, with real output at each.
- `docs/cookbook.md`: recipes for json, files, routes, middleware, imports.
- `docs/LIMITS.md`: what each backend and the language do not cover. It is the
  honest list, and it is the one to read before trusting anything here.
- `examples/`: programs that run, including two web apps on a vendored
  framework (`examples/notes-app`, `examples/links-app`).
