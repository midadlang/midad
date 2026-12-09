---
title: Reading an answer
description: The answer module of the midad web library: the body, the reason, and one dotted path into a JSON answer, without a cast at every step.
---

`client` sends a request and answers one typed `result`; `answer` reads it. It
reads a result a request answered and a result built by hand the same way, which
is what makes a route testable without a network.

| Function | Answers | When there is nothing there |
| --- | --- | --- |
| `answer.ok(r)` | whether the request was answered | |
| `answer.failed(r)` | the other side of it | |
| `answer.body(r)` | the body a success carried | `""` |
| `answer.code(r)` | the reason a failure names | `""` |
| `answer.message(r)` | the sentence that goes with the code | `""` |
| `answer.url(r)` | the URL that was asked, either way | `""` |
| `answer.value(r)` | the decoded JSON of a `get_json` answer | `null` |
| `answer.value_at(r, path)` | one path into that value | `null` |
| `answer.text_at(r, path)` | the same, as a string | `""` |
| `answer.number_at(r, path, fallback)` | the same, as a number | the fallback |
| `answer.float_at(r, path, fallback)` | the same, as a float | the fallback |
| `answer.bool_at(r, path, fallback)` | the same, as a boolean | the fallback |
| `answer.list_at(r, path)` | the same, as a list | `[]` |
| `answer.count_at(r, path)` | elements, characters or keys at a path | `0` |
| `answer.has_path(r, path)` | whether anything is at a path | `false` |

A path is dotted, and a number picks an element out of a list: `user.name`,
`tags.0`, `items.2.title`. A path that runs into something that is not a map or a
list reads as absent, and so does a JSON `null`, the way `is_null` treats it.

## One answer, read every way

The result below is built by hand, in the shape `client` promises, so this page
runs with no network and the same readers are exercised that a real answer goes
through.

````midad run answer-example.md
---
midad: "0.1"
module: answer_example
imports:
  - ./answer.md
---

```exec
let r = Ok({
  "url": "http://example.test/notes/7",
  "body": "{{\"title\": \"buy ink\"}}",
  "value": {"title": "buy ink", "done": false, "tags": ["ink", "paper"]}
});
print("body: " + answer.body(r));
print("title: " + answer.text_at(r, "title"));
print("done: " + str(answer.bool_at(r, "done", true)));
print("tag: " + answer.text_at(r, "tags.1"));
print("count: " + str(answer.count_at(r, "tags")));
print("missing: [" + answer.text_at(r, "author") + "]");
let f = Err({"code": "no-answer", "url": "http://example.test/notes/9", "message": "no 2xx answer"});
print("failed: " + str(answer.failed(f)));
print("code: " + answer.code(f));
print("url: " + answer.url(f));
```
````

```output
body: {"title": "buy ink"}
title: buy ink
done: false
tag: paper
count: 2
missing: []
failed: true
code: no-answer
url: http://example.test/notes/9
```

The two shapes are the whole contract: a success is
`Ok({"url": ..., "body": ...})` with `"value"` added by `client.get_json`, and a
failure is `Err({"code": ..., "url": ..., "message": ...})`. A test that builds
one by hand is testing the reader, not a second implementation of it.

## The module as it ships

```lib lib/midad-web/answer.md
```
