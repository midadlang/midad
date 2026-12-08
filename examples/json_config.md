---
midad: "0.1"
module: json_config
entry: main
permissions: {}
---

# Reading JSON

`json_get` walks a dotted path into a JSON document and answers an option for
every read, so a missing path is a value to handle rather than a failure. The
document here is a literal; the same call reads a response body or a file.

```fn
function setting(doc: string, path: string, fallback: string): string {
  return unwrap_or(json_get(doc, path), fallback);
}

function main() {
  let doc = "{{\"service\": {{\"name\": \"billing\", \"port\": 8080}}, \"debug\": true}}";
  print("name: " + setting(doc, "service.name", "unnamed"));
  print("port: " + setting(doc, "service.port", "0"));
  print("timeout: " + setting(doc, "service.timeout", "30"));
  print("debug: " + setting(doc, "debug", "false"));
  print("absent: " + str(is_none(json_get(doc, "service.retries"))));
}
```
