# midad-web

A small web framework written in midad, for midad. It is eight modules and a
demo, and it exists to answer one question: what does an app look like when the
language is the framework?

    passwords.md   password hashing and the session-id format
    request.md     reading a request without get(get(req, "params"), "id")
    responses.md   what a response looks like, in one place
    session.md     cookies, a signed session id, and its age
    validate.md    one sentence per bad field, in the framework's words
    view.md        escaping, a page layout, a list
    client.md      calling another service, and the reason a call failed
    answer.md      the body, the reason, and one path into a JSON answer
    demo.md        an app on top of them (midad run .)

Every module is reached by name, because midad has modules now: a route says
`responses.ok(...)`, not `web_ok(...)`. That is the difference between a library
that asks you to remember its prefix and one that has a name of its own.

## A route, in full

```route:POST /notes
let problem = validate.check_text(req, "title", 200);
if (problem != "") {
  return responses.bad_request(problem);
}
return responses.created(add_note(request.text(req, "title")));
```

Four lines, and each one delegates to the module that owns the decision: the
shape of the error, the wording of the check, the reading of the body.

## What it does not do, and why

- **Routes are mounted, not registered.** A library can now offer handlers
  (`function list(req: map): map`) and the entry file mounts one with
  `route:GET /items api.list`, so a framework can ship the code behind a route.
  What it cannot do is decide that the route exists: the entry file names every
  path, which is deliberate. There are no function values, so a library cannot
  hand over a table of routes either.
- **Middleware is the app's, not the library's.** A `before` block runs on every
  matched request and what it declares is the request's state, which is how
  `demo.md` logs a request line and `/whoami` reads it. A `before` block in an
  imported file is refused (`E0319`), so a library cannot install middleware for
  you: it can offer a function (`guard.bearer(req, "secret")` returning a
  response or nothing) and the app calls it from its own `before` block. What a
  `before` block declares is also copied into `req["ctx"]` after it runs, so a
  route answered by a library handler, which only receives the request, reads it
  with `request.ctx(req, "user")` instead of needing the app's scope.
- **No per-route middleware.** There is one `before` chain for the whole program,
  not one per route group, so a route that needs different treatment has to
  check for it itself.
- **No path builder.** Route paths are strings; a helper that builds a link has
  to be written by hand and kept in step with the route table.
- **No package manager.** Using this from another directory means copying the
  four files into your project: `midad vendor ../../lib/midad-web --into
  lib/web` copies them and records a fingerprint, so `midad check` warns `W003`
  when a vendored copy drifts from the library.
- **Templates take a map, not typed parameters.** `html("view.page", {"title":
  t, "body": b})` binds names for the holes, so `page` is a one-line wrapper
  around a template. `items` stays a function here because it predates template
  loops and escapes by hand; a template can loop now (`for row in rows` with the
  rows indented under it), so a new list view can be one template instead.

## Reading a request

`request` is the module that keeps route bodies from writing
`get(get(req, "params"), "id")`:

    request.param(req, "id")     a path segment, "" when absent
    request.id(req, "id")        the same as a number, -1 when absent
    request.query(req, "page")   a query-string value, "" when absent
    request.text(req, "title")   a body field, trimmed, "" when absent
    request.int_field(req, "n", 1)   a body field as a number, from a JSON integer
                                 or a form string; the fallback otherwise
    request.field(req, "tags")   a body field as an option
    request.ctx(req, "user")     what a `before` block declared, as an option
    request.ctx_text / ctx_id    the same, as a string or a number

A body is JSON (`content-type: application/json`) or a form
(`application/x-www-form-urlencoded`), so a plain `<form method="post">` reaches
the same `request.text(req, "title")` a JSON client does, with no JavaScript
involved. A body of any other type is refused with a message naming the two the
server reads.

## Calling another service

`client` is the other direction, a call out. `http_get` answers the body of a 2xx
as text and `None` for everything else, so it cannot tell a `404` from a host
that does not answer; `client.get` answers a typed `result`, and `answer` reads
it without a cast:

    client.get(url)               Ok({"url", "body"}) or Err({"code", "url", "message"})
    client.get_json(url)          the same, with "value": the body parsed
    client.post(url, body, type)  a POST, body as given
    client.post_json(url, value)  a POST whose body is JSON, built from a map

    answer.body(r)                the body of a success, "" otherwise
    answer.code(r)                the reason a failure names, "" on a success
    answer.message(r)             the sentence that goes with it
    answer.value_at(r, "user.name")   one dotted path, no cast
    answer.text_at / number_at / float_at / bool_at / list_at / count_at

The codes are `empty-url`, `not-http`, `no-answer` and `not-json`. Two things it
cannot report, and they are the same thing twice: **the status code and the
headers.** A `404`, a `500`, a host that does not resolve and a redirect the
runtime refuses are all `no-answer` here. That is the runtime's gap, recorded in
`docs/ROADMAP.md`, and `send` inside `client.md` is the one function that
changes when it closes.

A URL that arrives as an argument is a computed target, so a program that
imports `client` needs `net: ["*"]` (`E0300` otherwise, even if it never calls
one), and a native build refuses that grant by name: an app that imports this
module runs interpreted. A native app writes its own call with a literal host.

`sh lib/midad-web/tests/run.sh` runs the client's tests against the demo app.

## Run it

    cd lib/midad-web
    midad run .

    curl -s 127.0.0.1:8796/
    curl -s -X POST 127.0.0.1:8796/notes -d '{"title":"buy ink"}'
    curl -s -X POST 127.0.0.1:8796/notes -d '{"title":""}'      # 400, framework wording
    curl -s 127.0.0.1:8796/notes
    curl -s 127.0.0.1:8796/notes/1
    curl -s -o /dev/null -w '%{http_code}\n' -X DELETE 127.0.0.1:8796/notes/1

`midad check .` on this directory reports four warnings, then `ok (5 files)`:

    warning: W007: imported module `responses.md` is outside the conventional layout
      help: put your own modules in `lib/`, handlers in `routes/`, and copies of other people's libraries in `vendor/`
    ... one for each of the four modules demo.md imports ...
    4 warning(s)
    .: ok (5 files)

The warnings are expected here and are not a mistake: this directory is a
library that keeps its modules next to its own entry file instead of under
`lib/`, which is exactly what W007 reports. Nothing is wrong with the program;
the check still says `ok`.

## What writing it found

The framework is also a test of the language, and it failed in one place:
`function ok(body: any)` refused a list argument, because argument checking
compared types for equality instead of compatibility. `any` accepted only a
literal `any`, which made it useless for exactly the case it exists for. Fixed
in the checker, with a regression test (`an_any_parameter_accepts_every_type`).
