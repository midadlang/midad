---
midad: "0.1"
module: bench_json
---

# json

```exec
const doc = "{{\"k0\": 0, \"k1\": 1, \"k2\": 2, \"k3\": 3, \"k4\": 4, \"k5\": 5, \"k6\": 6, \"k7\": 7, \"k8\": 8, \"k9\": 9, \"k10\": 10, \"k11\": 11, \"k12\": 12, \"k13\": 13, \"k14\": 14, \"k15\": 15, \"k16\": 16, \"k17\": 17, \"k18\": 18, \"k19\": 19}}";
let i = 0;
let sum = 0;
while (i < 5000) {
  sum = sum + int(unwrap_or(json_get(doc, "k7"), "0"));
  i = i + 1;
}
print(str(sum));
```
