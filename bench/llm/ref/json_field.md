---
midad: "0.1"
module: jsonfield
---

```exec
const doc = "{{\"name\": \"ada\", \"age\": 36}}";
print(unwrap_or(json_get(doc, "name"), "?"));
```
