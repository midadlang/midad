---
midad: "0.1"
module: answer
---

# Answer

What a call to another service answered. `client` sends a request and answers one
typed `result`; this module reads it, so a caller never writes `if let Ok(a) = r`
around `get(a, "body")` again.

The value it reads has the same shape both ways. A success is
`Ok({"url": ..., "body": ...})`, and `client.get_json` adds `"value"`, the body
already parsed. A failure is `Err({"code": ..., "url": ..., "message": ...})`,
where the code is one of `empty-url`, `not-http`, `no-answer` and `not-json`.
Nothing here reads the network, so these readers work on a result built by hand
as well as on one a request answered.

```fn
function ok(r: result): boolean {
  return is_ok(r);
}

function failed(r: result): boolean {
  return is_err(r);
}

// The body a success carried. A failure carries none, so this is "".
function body(r: result): string {
  if let Ok(a) = r {
    return as_text(get(as_map(a), "body"));
  }
  return "";
}

// The reason a failure carried: one of the codes above. "" on a success.
function code(r: result): string {
  if let Err(e) = r {
    return as_text(get(as_map(e), "code"));
  }
  return "";
}

function message(r: result): string {
  if let Err(e) = r {
    return as_text(get(as_map(e), "message"));
  }
  return "";
}

// The URL that was asked, on either kind of answer.
function url(r: result): string {
  if let Ok(a) = r {
    return as_text(get(as_map(a), "url"));
  }
  if let Err(e) = r {
    return as_text(get(as_map(e), "url"));
  }
  return "";
}

// The decoded JSON of an answer from `client.get_json`, and null for anything
// else: a failure, or a success from `client.get`, whose body was never parsed.
function value(r: result): any {
  if let Ok(a) = r {
    if (type_of(a) == "map" && has(as_map(a), "value")) {
      let v = get(as_map(a), "value");
      if (not is_null(v)) {
        return v;
      }
    }
  }
  return null;
}

// One dotted path down the decoded value: "user.name", "items.0". A path that
// runs into something that is not a map, a list or a string reads as absent, and
// so does a JSON `null`, the way `is_null` treats it.
function value_at(r: result, path: string): any {
  return at_path(value(r), path);
}

function has_path(r: result, path: string): boolean {
  return (not is_null(value_at(r, path)));
}

function text_at(r: result, path: string): string {
  return as_text(value_at(r, path));
}

function number_at(r: result, path: string, fallback: number): number {
  let v = value_at(r, path);
  if (type_of(v) == "int") {
    return int(v);
  }
  return fallback;
}

function float_at(r: result, path: string, fallback: float): float {
  let v = value_at(r, path);
  if (type_of(v) == "int" || type_of(v) == "float") {
    return float(v);
  }
  return fallback;
}

function bool_at(r: result, path: string, fallback: boolean): boolean {
  let v = value_at(r, path);
  if (type_of(v) == "bool") {
    return v;
  }
  return fallback;
}

function list_at(r: result, path: string): list {
  return as_list(value_at(r, path));
}

// How many there are at a path: the elements of a list, the characters of a
// string, the keys of a map. 0 when there is nothing there.
function count_at(r: result, path: string): number {
  let v = value_at(r, path);
  let t = type_of(v);
  if (t == "list") {
    return len(as_list(v));
  }
  if (t == "string") {
    return len(as_text(v));
  }
  if (t == "map") {
    return len(as_map(v));
  }
  return 0;
}

// --- the path walk, and the casts that keep a reader from needing one --------

function at_path(v: any, path: string): any {
  if (path == "") {
    return v;
  }
  let parts = split(path, ".");
  let cur = v;
  let i = 0;
  while (i < len(parts)) {
    let key = as_text(at(parts, i));
    if (type_of(cur) == "list") {
      let at_index = int.parse(key);
      if (is_none(at_index)) {
        return null;
      }
      let n = int(unwrap_or(at_index, -1));
      if (n < 0 || n >= len(as_list(cur))) {
        return null;
      }
      cur = at(as_list(cur), n);
    } else if (type_of(cur) == "map") {
      if (not has(as_map(cur), key)) {
        return null;
      }
      cur = get(as_map(cur), key);
    } else {
      return null;
    }
    i = i + 1;
  }
  return cur;
}

function as_text(v: any): string {
  if (type_of(v) == "string") {
    return str(v);
  }
  return "";
}

function as_list(v: any): list {
  if (type_of(v) == "list") {
    return v;
  }
  return [];
}

function as_map(v: any): map {
  if (type_of(v) == "map") {
    return v;
  }
  return {};
}
```
