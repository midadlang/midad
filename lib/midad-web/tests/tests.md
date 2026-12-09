---
midad: "0.1"
module: tests
imports:
  - ../client.md
  - ../answer.md
permissions:
  # A URL that arrives as an argument is a computed target, so the checker needs
  # the wildcard (#54). The literal grant below is the second half: a loopback
  # address has to be named, and a wildcard does not name it.
  net: ["*", "http://127.0.0.1:8796"]
---

# every client test

Two groups. The first builds a result by hand and checks the readers, so it runs
with no network at all. The second talks to the framework's own demo app, which
`tests/run.sh` starts first: `midad run .` from `lib/midad-web`.

`midad run tests.md` from this directory prints one line per case and then the
count of failures; `run.sh` beside it starts the demo app and turns that count
into an exit code.

```fn
function check_text(label: string, got: string, want: string): number {
  if (got == want) {
    print("ok    " + label);
    return 0;
  }
  print("FAIL  " + label + " | got " + got + " | want " + want);
  return 1;
}

function check_number(label: string, got: number, want: number): number {
  if (got == want) {
    print("ok    " + label);
    return 0;
  }
  print("FAIL  " + label + " | got " + str(got) + " | want " + str(want));
  return 1;
}

function check_true(label: string, got: boolean): number {
  if (got) {
    print("ok    " + label);
    return 0;
  }
  print("FAIL  " + label + " | want true");
  return 1;
}

// The answer a request would give, built by hand, so the readers are tested
// without a server: this is the shape `client` promises.
function ok_answer(text: string): result {
  return Ok({"url": "http://example.test/thing", "body": text});
}

function json_answer(text: string): result {
  return Ok({"url": "http://example.test/thing", "body": text, "value": json.parse(text)});
}

function failed_answer(code: string): result {
  return Err({"code": code, "url": "http://example.test/thing", "message": "a reason"});
}
```

```exec
let failures = 0;

// --- the readers, with no network ------------------------------------------
let a = ok_answer("hello");
failures = failures + check_true("ok is true for a success", answer.ok(a));
failures = failures + check_true("failed is false for a success", not answer.failed(a));
failures = failures + check_text("body of a success", answer.body(a), "hello");
failures = failures + check_text("url of a success", answer.url(a), "http://example.test/thing");
failures = failures + check_text("code of a success is empty", answer.code(a), "");
failures = failures + check_text("message of a success is empty", answer.message(a), "");

let f = failed_answer("no-answer");
failures = failures + check_true("failed is true for a failure", answer.failed(f));
failures = failures + check_text("code of a failure", answer.code(f), "no-answer");
failures = failures + check_text("message of a failure", answer.message(f), "a reason");
failures = failures + check_text("url of a failure", answer.url(f), "http://example.test/thing");
failures = failures + check_text("body of a failure is empty", answer.body(f), "");

let j = json_answer("{{\"user\": {{\"name\": \"amal\", \"id\": 7}}, \"tags\": [\"a\", \"b\"], \"ok\": true}}");
failures = failures + check_text("text at a path", answer.text_at(j, "user.name"), "amal");
failures = failures + check_number("number at a path", answer.number_at(j, "user.id", -1), 7);
failures = failures + check_true("bool at a path", answer.bool_at(j, "ok", false));
failures = failures + check_number("count at a path", answer.count_at(j, "tags"), 2);
failures = failures + check_text("list element by index", answer.text_at(j, "tags.1"), "b");
failures = failures + check_true("has a path", answer.has_path(j, "user.name"));
failures = failures + check_true("a missing path is absent", not answer.has_path(j, "user.mail"));
failures = failures + check_text("a missing path reads as empty", answer.text_at(j, "user.mail"), "");
failures = failures + check_number("a missing path takes the fallback", answer.number_at(j, "user.mail", 5), 5);
failures = failures + check_number("a missing path counts 0", answer.count_at(j, "user.mail"), 0);
failures = failures + check_true("a plain success has no value", is_null(answer.value(a)));

// --- the reasons a request fails before it leaves --------------------------
failures = failures + check_text("an empty url", answer.code(client.get("")), "empty-url");
failures = failures + check_text("a url that is not http", answer.code(client.get("ftp://example.test/x")), "not-http");

// --- the same code against the demo app, started by tests/run.sh -----------
const base = "http://127.0.0.1:8796";
let notes = client.get(base + "/notes");
failures = failures + check_true("a 200 is a success", answer.ok(notes));
failures = failures + check_text("a 200 body is the body", answer.body(notes), "[]");

// The pin: a 404 and a dead host are the same answer, because the builtin under
// this module drops the status. When that changes, this case is what has to be
// rewritten, on purpose.
let missing = client.get(base + "/notes/999");
failures = failures + check_true("a 404 is a failure", answer.failed(missing));
failures = failures + check_text("a 404 and a dead host look the same", answer.code(missing), "no-answer");

let html = client.get_json(base + "/");
failures = failures + check_text("a page that is not JSON", answer.code(html), "not-json");

let created = client.post_json(base + "/notes", {"title": "buy ink"});
failures = failures + check_true("a 201 is a success", answer.ok(created));

let listed = client.get_json(base + "/notes");
failures = failures + check_number("the note was added", answer.count_at(listed, ""), 1);
failures = failures + check_text("the note has its title", answer.text_at(listed, "0.title"), "buy ink");

// A 400 is refused by the same module that answers 404, so it is the same
// `no-answer` here. The demo's own wording never reaches the client.
let refused = client.post(base + "/notes", "{{\"title\": \"\"}}", "application/json");
failures = failures + check_true("a 400 is a failure", answer.failed(refused));
failures = failures + check_text("a 400 is also no-answer", answer.code(refused), "no-answer");

print("failures: " + str(failures));
```
