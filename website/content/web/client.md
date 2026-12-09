---
title: Calling another service
description: The client module of the midad web library: a typed result over http_get, the four reasons a request fails, and the two things the runtime cannot report.
---

A route that calls another service has the same problem `request` solves in the
other direction. The builtin answers one value with no room for a reason:
`http_get` answers the body of a 2xx answer as text, and `None` for everything
else, so `if let Some(body)` cannot tell a `404` from a host that does not
answer.

`client` answers a typed `result` instead. `Ok` carries the URL and the body,
`Err` carries a code, the URL and one sentence, and the [answer](answer.md)
module reads either one without a cast.

| Function | Answers |
| --- | --- |
| `client.get(url)` | `Ok({"url": ..., "body": ...})`, or `Err` |
| `client.get_json(url)` | the same with `"value"`, the body parsed |
| `client.post(url, body, content_type)` | `Ok`, or `Err` |
| `client.post_json(url, value)` | a POST whose body is JSON, built from a map or a list |

## The four reasons a request fails

| Code | When | What was sent |
| --- | --- | --- |
| `empty-url` | the URL is empty or only whitespace | nothing |
| `not-http` | the URL does not start with `http://` or `https://` | nothing |
| `no-answer` | nothing came back that was a 2xx with a body | the request |
| `not-json` | `get_json` got a 2xx whose body is not JSON | the request |

## What it cannot report

Two things, and they are the same thing twice: **the status code and the
response headers.** The builtin under this module keeps neither, so a `404`, a
`500`, a host that does not resolve, a connection refused and a redirect the
runtime refuses all arrive as the same `no-answer`. A `404` and a dead host are
indistinguishable from where a library stands today.

That is a limit of the runtime, not of this module, and it is recorded in
`docs/ROADMAP.md`: the open item there is a client that answers the status, the
headers and a typed error. When it lands, `send` inside `client.md` is the only
function that changes, and nothing a caller writes changes with it.

A page that answers HTML where you expected JSON is the one case this module can
name, because a body that does not parse is `not-json` rather than a map of
nothing.

## The grant, and the wall behind it

A URL that arrives as an argument is a computed target, and the checker cannot
see the host behind it. So a program that imports this module needs
`net: ["*"]`, and it needs it whether or not it ever calls `client.get`:

```
E0300: `http_get` with a computed target needs `net: ["*"]` or a directory
grant such as `net: ["data/"]`
```

A named host does not help: `net: ["https://api.example.test/"]` is refused in
exactly the same way, because the argument is a parameter and not a literal.

A native build refuses `net: ["*"]` by name, since it bakes its grants in at
build time. **So an app that imports `client` runs interpreted.** An app that
needs a native binary writes its own call with a literal host, which the checker
can see:

```midad
let body = http_get("https://api.example.test/notes/" + id);
```

That line keeps the status problem of its own, and it is the reason this module
exists for the interpreter.

## A route that calls another service

```route:GET /rates
let r = client.get_json("https://api.example.test/rates");
if (answer.failed(r)) {
  return responses.error(502, "rates: " + answer.code(r));
}
return responses.ok({"rate": answer.number_at(r, "usd", 0)});
```

The route does not branch on a status it cannot see. It reports the reason the
client could name, and a rate it can read or a zero it cannot.

## The module as it ships

```lib lib/midad-web/client.md
```
