---
title: "8. A project and a server"
description: The eighth stage of the path: more than one file, the layout midad enforces, and a route that answers a request.
---

# 8. A project and a server

After this stage you can split a program across files and answer an HTTP request
from one.

## A directory, not a loose file

Everything so far has been one file. A project is a directory with a shape, and
the tool enforces it:

```console
$ midad new notes
$ cd notes && ls
main.md   midad.toml   lib   routes
```

| path | what belongs there |
| --- | --- |
| `midad.toml` | the manifest: the project's name and its entry file |
| `main.md` | the entry program |
| `lib/` | code the entry imports |
| `routes/` | handlers |
| `vendor/` | copies of third-party code |

`midad check .` in that directory checks the whole project, and it refuses a
project whose layout breaks a rule - which is why `midad new` is worth using once
even if you then move everything.

## Two files, one program

A file imports another by path, and reaches its declarations through that file's
`module:` name:

```yaml
---
midad: "0.1"
module: ledger
imports:
  - ./lib/money.md
  - ./lib/format.md as fmt
---
```

`money.total(...)` is the function `total` declared in `lib/money.md`. The `as`
form renames the module on this side, so two files that both declare `total` are
never in each other's way. Paths are relative to the importing file and must end
in `.md`.

The build does not run a two-file example on this page: every example on the site
runs in one shared working directory, and a second program there would see the
first one's files. The executed version, with both files, is in
[Modules and imports](../handbook/modules.md).

## Answer a request

A `route:` block is an HTTP handler. The fence names the method and the path, and
the block returns a response:

````midad serve
---
midad: "0.1"
module: notes
permissions:
  listen: ["127.0.0.1:18801"]
---

```route:GET /health
return respond(200, {"ok": true});
```

```route:GET /version
return respond(200, {"version": "0.2.2"});
```
````
```requests
GET /health
GET /version
```

Two things to notice. The `listen` grant is in the frontmatter like every other
grant, so a program cannot quietly open a port it did not declare. And
`respond(status, body)` is the answer: a map is serialised as JSON, and the
status is the first argument, so a `404` is `respond(404, {"error": "no such
page"})`.

`midad run notes.md` prints the address it listens on and stays up until you stop
it. A request to a path no route matched answers `404` without running any of
your code.

## Checkpoint

- Name the four things `midad new` writes and what each is for.
- Say how a file in `lib/` is reached from the entry program.
- Explain what happens to a request for a path no route matches.

## Exercise

Add a third route, `GET /pages`, answering `{"pages": 412}`.

````midad serve
---
midad: "0.1"
module: pages
permissions:
  listen: ["127.0.0.1:18802"]
---

```route:GET /health
return respond(200, {"ok": true});
```

```route:GET /pages
return respond(200, {"pages": 412});
```
````
```requests
GET /health
GET /pages
```

## Where to go deeper

[Routes and serving](../handbook/routes.md) covers the request map, `state` and
what a request may share, and templates.
[Project layout](../handbook/layout.md) has every rule `midad check` enforces on
a directory.

A ready-made set of these routes, with the request reading and the response
shapes already written, is [the midad web library](../web/index.md): eight modules
and a demo app the build serves on every run of this site.

Next: [9. State, build and ship](09-state-build-ship.md).
