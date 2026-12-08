---
midad: "0.1"
module: if_let
entry: main
permissions: {}
---

# If let

`json_get` answers an option: `Some(value)` when the path is there and `None`
when it is not. `if let Some(v) = ...` runs the block only when there is a
value and binds it, so the missing case needs no separate test.

```fn
function main() {
  let doc = "{{\"service\": {{\"name\": \"billing\", \"port\": 8080}}}}";
  if let Some(name) = json_get(doc, "service.name") {
    print("name: " + str(name));
  } else {
    print("name: missing");
  }
  if let Some(timeout) = json_get(doc, "service.timeout") {
    print("timeout: " + str(timeout));
  } else {
    print("timeout: not set, using 30");
  }
}
```
