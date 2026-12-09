# Friction log

What actually got in the way while writing real midad programs. Everything here
was hit while building `examples/job-tracker/` and `site/`; nothing is
speculative. Each entry says what was missing, how it was worked around, and
what it would cost to fix.

## 1. No date or time functions

There is no `now()`, no parse and no format. The job tracker stores dates as
`"2026-12-03"` strings and compares them with string ordering, which works only
because ISO dates sort lexicographically and because string comparison landed
recently. Anything needing "30 days from today" has no expression in the
language.

Workaround: keep dates as strings, compute nothing.
Fix: `now(): number`, `date_format(number, string): string`, `date_parse(string): option<number>`.

**Fixed (Dec 3):** `time.now()` gives epoch ms, `time.iso(ms)` an ISO-8601 UTC string, `time.date(ms)` the date part, `time.parse(text)` an option of epoch ms (None, never an abort), `time.add_days(ms, n)` shifts by whole days. UTC by default. No timezone database is bundled; since Dec 9 a zone name is read from the machine's IANA database instead, refused by name where there is none (docs/TIME.md).
**Fixed (Dec 9):** `time.iso(ms, "+02:00")` and `time.date(ms, "+02:00")` render a fixed offset, and zero still prints `Z`. A name such as `"Africa/Cairo"` is a runtime error that echoes what was passed, because the rules for a zone are not something this build knows. The carrier decision for real zones is in docs/TIME.md.

## 2. `json_get` re-parses the whole document on every call

Every `json_get(text, key)` runs `serde_json::from_str` on the full string. A
record with eight fields is eight full parses. The tracker's file is a few KB so
it is invisible, but this is O(fields x size) and would show at a few MB.

Workaround: none; keep files small.
Fix: parse once into a value and index it (`json_parse(text): result<json, string>`
plus `json_at(value, path)`).

**Fixed (Dec 3):** `json.parse(text)` once, then `json.at(value, "a.b.0.c")` walks the parsed value without parsing again.

## 3. `json_get` returns strings for everything

A JSON number comes back as a string, so `int(json_get(j, "count"))` is needed,
and `int()` aborts the program on a bad value. A missing key and a JSON `null`
both come back as `none`, so the two cannot be told apart.

Workaround: `unwrap_or` plus `int()` on every numeric field.
Fix: typed accessors, or a parsed JSON value type with `as_number`.

## 4. Routes see no request headers and set no response headers

The route body gets `method`, `path`, `params`, `query` and `body`. There is no
`User-Agent`, `Accept`, `Cookie` or `If-None-Match`, and `respond_html` sets only
the content type. The landing page inlines its CSS in the HTML string because
there is no way to serve a second response with a different content type from
the same site without another route.

Workaround: one HTML route, CSS inline.
Fix: `req.headers` map, and a `respond(status, body, headers)` shape.

**Fixed (Dec 3):** `get(get(req, "headers"), "user-agent")` reads request headers (lowercase names), and `respond(200, body, {"cache-control": "no-store"})` sets response headers. `content-type` in that map replaces the JSON default.

## 5. A site cannot render its own 404

An unmatched path returns the server's JSON `404` before any route runs, and
there is no catch-all route (`GET /*`), so a single-page site cannot answer with
its own page.

Workaround: link only to paths that exist.
Fix: allow a `*` path segment that matches the rest of the path.

**Fixed (Dec 3):** a trailing `*` in a route path matches the rest of the path, so `route:GET /*` is a catch-all and `route:GET /files/*` is a prefix route (the rest arrives as `get(get(req, "params"), "*")`). Unmatched paths still answer 404 JSON when no catch-all exists.

## 6. Only JSON request bodies are accepted

A form post (`application/x-www-form-urlencoded`) is rejected with
`invalid JSON body` before the route body runs, so an HTML form cannot post to
an midad route today.

Workaround: none; the site has no form.
Fix: pass the raw body and let the route parse it.

## 7. ~~`print` does not exist in the native path~~ **Fixed (Dec 3)**

`print` is interpreter-only. A program that logs cannot be built with
`midad build --native`. It now lowers to a runtime helper in both native
backends.

Workaround: return values instead of printing.
Fix: lower `print` to the runtime shim.

## 8. No string interpolation

Concatenation plus `str()` on every number: `"served: " + str(served)`. Long
HTML assembly becomes a chain of `+`.

Workaround: build with `+`, or read a template file and `replace()`.
Fix: template literals, or `format("...{}", args)`.

## 9. Errors abort the whole request

A failed `read_file` or `int()` returns a 500 with the message as JSON, and
there is no `try`/`catch` to handle it per request.

Workaround: `unwrap_or` with a fallback everywhere.
Fix: `try`/`catch`, or make the fallible builtins return `result`.

## 10. `int()` / `float()` abort on bad input

They parse strings, but a non-numeric string is a hard error rather than a
`none`/`Err`, so user-supplied input cannot be validated.

Workaround: none, or validate with `contains`/`chars` first.
Fix: `int_or(string, number): number` or a `result`-returning parse.

**Fixed (Dec 3):** `int.parse(s)` and `float.parse(s)` return an option (None when the text is not a number), and `int_or(s, n)` / `float_or(s, n)` return a fallback. `int()` itself still aborts on a bad string, because changing its return type would break every existing program; use the parse form for user input.

**Also fixed (Dec 3, later):** the parse forms now exist in the C and Cranelift backends as well, not only in the interpreter. Before this, `int("abc")` in a compiled program returned `0` and `int.parse("abc")` returned `Some(0)`; both now refuse. `int()` of a float outside the i64 range is an error instead of saturating to the maximum.

## 11. One namespace for every file

Every file's declarations landed in one flat namespace, so two libraries could
not both have a `total`, and a program with three imports read as one long list
of function names with no sign of which file each came from. `examples/ledger`
worked only because its three libraries happened to choose different names.

Workaround: prefix names by hand (`rows_pad`, `money_total`), which is a naming
convention the checker cannot enforce and a reader cannot trust.
Fix: modules.

**Fixed (Dec 4):** each imported file is a module. Its declarations are reached
through its name (`money.total`), or through an alias an import line asks for
(`./lib/money.md as cash`). Inside its own file a module keeps calling its own
functions unqualified. Two files may declare the same name. The rename happens
at merge time and changes names only, so the interpreter and both native
backends were untouched; diagnostics map the merged name back to `module.name`
before printing.

Cost, stated plainly: this changed the language. A program that imported a file
and called its functions unqualified stops checking, with `E0242` and a help
line naming the module to call instead. Nothing was released, and every example
and test in the repo was updated in the same change.

## 12. `store.count` could not be written at all

Assignment is a statement whose target is a plain identifier, so `store.count =
5` is a parse error, and a module cannot export a state its importers may write.
Reading works (`print(str(store.count))`), writing does not.

Workaround: a module function that does the write (`store.set_count(5)`), which
is also the better shape: state stays owned by the module that declares it.
Fix: none planned. A setter is one line and keeps the invariant that state has
one owner.

## 13. A template cannot take parameters

`html("view.page")` renders in the caller's scope, so a template used from two
places has to be given its data through names both callers happen to have.

Workaround: build HTML in functions, which is what `lib/view.md` did; keep
`html:` templates for pages whose data is in scope.
Fixed: `html("page", {"notes": xs})` binds names for the holes. The names are
owned by the call (a `Cow` in `Scope`) rather than leaked, because a server
renders a template per request and a leak would grow with traffic. The map's
literal keys are bound in the checker too, so a misspelled hole is still
`E0241` at check time; the values are `any` inside the template, which is the
part still checked only at render time.

## 14. A parameter declared `any` refused everything

`function ok(body: any): map { return respond(200, body); }` was rejected at
every call site: `type mismatch: expected any, found list`. Argument checking
compared types for equality instead of compatibility, so `any` accepted only a
value that was itself `any`, which is the one thing it exists to avoid.

Workaround: declare the parameter as the exact type, or take a `map` and wrap.
Fix: compare with `compat`.

**Fixed (Dec 4):** argument checking uses `compat`, so `any` accepts any type.
Found by writing `lib/midad-web`, which cannot exist without it: every response
helper takes the body it is given. Regression test
`an_any_parameter_accepts_every_type`.

## 15. No middleware, and no state that lives for one request

Every route repeated its own guard, and `state` lives for the process, so a
request could not carry a value through a chain of functions except by passing
it as a parameter, which meant widening every signature on the way.

Workaround: each route body did its own checking, and values were threaded
through parameters.
Fixed: a `before` block runs on every matched request, in the scope its route
then runs in, so what it declares is the request's state; `return respond(...)`
in it answers the request. Two limits stay and are in the framework README: one
`before` chain for the whole program rather than one per route group, and a
`before` block in an imported file is refused (`E0319`), so a library cannot
install middleware for an app.

## 16. A missing map key is null, and `unwrap_or` will not replace it

`get(m, "absent")` returns a null value, not `None`. So `is_none` refuses it
("expected option"), `v == None` is false, and `unwrap_or(get(m, "k"), "default")`
returns null rather than the default, which then blows up at the first `+`:

    {"error":"operator cannot combine string and null"}

Found while writing the getting-started server: the header lookup
`unwrap_or(get(get(req, "headers"), "x-user"), "anonymous")` is the obvious
idiom and it fails on the first request that does not send the header.

Workaround: `is_null(get(m, "k"))`, or build the map entry first.
Fixed: `get` on a missing key returns `None`, which is what docs/LLM-BRIEF.md
said it returned all along and what the C backend's `mx_get` already did, so
this was a divergence in the interpreter rather than a change of intent. The
obvious idiom now works: `unwrap_or(get(get(req, "headers"), "x-user"),
"anonymous")` gives the default instead of null. `unwrap_or`'s own semantics are
unchanged. Every call site that reads a key it knows is there is unaffected,
because `get` still returns the value itself when the key is present; the sites
that could read a missing key were checked one by one and already guarded with
`has` or `type_of`. See CHANGELOG.md for the migration note.

## 17. A library could not offer a route

A framework could hold the code behind a route but not say the route exists, so
every app repeated the same one-line body: `return api.list(req);`. That is not a
hard bug, but it is the difference between a library that ships handlers and one
that ships functions the app must wire by hand.

Workaround: write the one-line body in the entry file.
Fixed: a route may name its handler in the fence (`route:GET /items api.list`),
so the entry file still decides what is served and the library supplies the
answer. Signature errors are `E0257`, a missing function is `E0256`, and a route
with both a handler and a body is `E0173`.
## Smaller things

- `number` is `i64` and `float` is separate with no implicit conversion, so
  mixing them is a type error at every site.
- State resets on restart unless the frontmatter sets `persist: <file>`. This
  is documented now (docs/vps-deploy.md) but was not before.
- ~~No static file serving~~ **Fixed (Dec 3):** `static: "./public"` in the frontmatter serves files for any path no route matched, with content types by extension, `index.html` for `/`, and `..`/symlink escapes refused. Blocking file reads happen inside the request handler, which is fine for small assets and is not yet offloaded to a blocking pool.
