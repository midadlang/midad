---
title: midad-web
description: The web library that ships with midad: eight modules for requests, responses, validation, sessions, passwords, views and calling another service, and a demo app the build serves.
---

`lib/midad-web` is a web framework written in midad, for midad. It is eight
modules and a demo, and it exists to answer one question: what does an app look
like when the language is the framework?

This page is written from `lib/midad-web/README.md`; each module page below
renders its own file from the repository.

| Module | What it decides | Page |
| --- | --- | --- |
| `request` | reading a request without `get(get(req, "params"), "id")` | [Reading a request](request.md) |
| `responses` | what a response looks like, in one place | [Responses](responses.md) |
| `validate` | one sentence per bad field, in the framework's words | [Validation](validate.md) |
| `session` | cookies, a signed session id, and its age | [Sessions and cookies](session.md) |
| `passwords` | password hashing and the session-id format | [Passwords](passwords.md) |
| `view` | escaping, a page layout, a list | [Views and escaping](view.md) |
| `client` | calling another service, with the reason a call failed | [Calling another service](client.md) |
| `answer` | the body, the reason, and one path into a JSON answer | [Reading an answer](answer.md) |

[A demo app](demo.md) is the ninth file: six routes and one piece of state,
served by the build on every run of this site, with the responses asserted.

[Uploads](uploads.md) is not a module: `upload` is a builtin. That page covers
the one thing the modules cannot, a file part that arrives as a handle rather
than a string, and the grant and the two caps that come with writing it.

Every module is reached by name, because midad has modules: a route says
`responses.ok(...)`, not `web_ok(...)`. That is the difference between a library
that asks you to remember its prefix and one that has a name of its own.

## The body of a route, without the route

The lines a `POST` route on this framework is made of, run as a program:

````midad run route-body.md
---
midad: "0.1"
module: route_body
imports:
  - ./request.md
  - ./responses.md
  - ./validate.md
---

```exec
let req: map = {"body": {"title": "   "}};
let problem = validate.check_text(req, "title", 200);
if (problem != "") {
  print(json.stringify(responses.bad_request(problem)));
} else {
  print(json.stringify(responses.created({"title": request.text(req, "title")})));
}
```
````

```output
{"body":{"error":"`title` must not be empty"},"status":400}
```

Each line delegates to the module that owns the decision: the shape of the
error, the wording of the check, the reading of the body. [A demo app](demo.md)
wraps the same three lines in a `route:` block and answers real requests with
them.

## What it does not do, and why

- **Routes are mounted, not registered.** A library can offer handlers
  (`function list(req: map): map`) and the entry file mounts one with
  `route:GET /items api.list`. What it cannot do is decide that a route exists:
  the entry file names every path. There are no function values, so a library
  cannot hand over a table of routes either.
- **Middleware is the app's, not the library's.** A `before` block runs on every
  matched request and what it declares is the request's state, which is how the
  demo logs a request line and `/whoami` reads it. A `before` block in an
  imported file is refused (`E0319`), so a library cannot install middleware: it
  can offer a function that answers a response or nothing, and the app calls it
  from its own `before` block. What a `before` block declares is also copied
  into `req["ctx"]`, so a route answered by a library handler reads it with
  `request.ctx(req, "user")` instead of needing the app's scope.
- **No per-route middleware.** There is one `before` chain for the whole
  program, not one per route group, so a route that needs different treatment
  has to check for it itself.
- **No path builder.** Route paths are strings; a helper that builds a link has
  to be written by hand and kept in step with the route table.
- **No package manager.** Using this from another directory means copying the
  files into the project: [midad vendor](../cli/vendor.md) copies them and
  records a fingerprint, so `midad check` warns `W003` when a vendored copy
  drifts from the library. That is drift detection, not dependency management.
- **Templates take a map, not typed parameters.** `html("view.page", {"title":
  t, "body": b})` binds names for the holes, so `page` is a one-line wrapper
  around a template.
