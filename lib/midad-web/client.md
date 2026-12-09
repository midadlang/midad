---
midad: "0.1"
module: client
imports:
  - ./answer.md
---

# Client

Calling another service. The `http_get` builtin answers the body of a 2xx answer
as text and `None` for everything else, so a route that uses it cannot tell a
`404` from a host that does not answer. This module does not hide that. It
answers one typed `result` with a closed set of reasons, and the `answer` module
reads it.

Two things it cannot report, and they are the same thing twice: **the status
code and the response headers.** The builtin under it drops both, so a `404`, a
`500`, a host that does not resolve and a redirect the runtime refuses all arrive
here as `no-answer`. When the runtime grows a builtin that answers a status and
the headers, `send` below is the only function that changes.

```fn
// The one place this module leaves the program.
function send(url: string, method: string, payload: string, content_type: string): result {
  if (trim(url) == "") {
    return Err(problem("empty-url", url, "a request needs a url"));
  }
  if (not (starts_with(url, "http://") || starts_with(url, "https://"))) {
    return Err(problem("not-http", url, "a request needs an http or https url"));
  }
  if (method == "GET") {
    let got = http_get(url);
    if let Some(b) = got {
      return Ok({"url": url, "body": b});
    }
    return Err(problem("no-answer", url, no_answer_message()));
  }
  let got = http_post(url, payload, content_type);
  if let Some(b) = got {
    return Ok({"url": url, "body": b});
  }
  return Err(problem("no-answer", url, no_answer_message()));
}

function get(url: string): result {
  return send(url, "GET", "", "");
}

function post(url: string, payload: string, content_type: string): result {
  return send(url, "POST", payload, content_type);
}

// A POST whose payload is a map or a list, sent as JSON. The body is built by
// the runtime, so a caller never writes a brace into a string.
function post_json(url: string, payload: any): result {
  return send(url, "POST", json.stringify(payload), "application/json");
}

// A GET whose body has to be JSON. A body that is not JSON is `not-json`, so a
// page that answers HTML is a named failure rather than a map of nothing.
function get_json(url: string): result {
  let r = get(url);
  if let Err(e) = r {
    return Err(e);
  }
  let text = answer.body(r);
  let parsed = json.parse(text);
  if (type_of(parsed) == "option") {
    return Err(problem("not-json", url, "the answer was not JSON"));
  }
  return Ok({"url": url, "body": text, "value": parsed});
}

function problem(code: string, url: string, message: string): map {
  return {"code": code, "url": url, "message": message};
}

function no_answer_message(): string {
  return "no 2xx answer: the host did not answer, the answer was not 2xx, or a redirect was refused";
}
```
