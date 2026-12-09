---
title: "A route can call another service and read the answer"
description: "lib/midad-web gains a client and an answer module: a typed result instead of a bare body, and readers that walk a JSON path without unpacking it by hand."
date: 2026-12-08
pr: 113
---

`lib/midad-web` can call another service. `client.get(url)` and `client.get_json(url)` read, `client.post(url, body, content_type)` and `client.post_json(url, value)` send, and every one of them answers a typed `result` instead of the bare body the builtin under it returns: `Ok({"url": ..., "body": ...})`, with `"value"` added when the body parsed, or `Err({"code": ..., "url": ..., "message": ...})` with a code out of `empty-url`, `not-http`, `no-answer` and `not-json`. `answer` reads that result: `answer.body`, `code`, `message`, `url`, `value`, and `value_at(r, "user.name")` walks a dotted path with `text_at`, `number_at`, `bool_at`, `list_at` and `has_path` at the end of it. One limit is written into the module and into a test named "a 404 and a dead host look the same": the builtin keeps neither the status nor the headers, so both arrive as `no-answer`, and the test is what changes when the runtime gains a request that answers the status. A URL that arrives as an argument is a computed target, so a program that imports the client needs `net: ["*"]`, and a native build refuses that grant by name, which means an app using it runs interpreted.

What you can do now: import `client` and `answer`, call a service, and branch on `is_ok` instead of on a missing body, with the failure's code and URL in hand. The two site pages are `web/client.html` and `web/answer.html`, and `lib/midad-web/tests/run.sh` runs 33 cases against the framework's own demo app.
