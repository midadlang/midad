---
midad: "0.1"
module: inventory_report
---

# Inventory report

A medium-size example: one program, six functions, a JSON document, a map built
from it, options for lookups that may be missing, a result for a conversion that
may fail, and a list of names to reorder. It runs on the interpreter and on the
C backend and prints the same lines on both.

This one is deliberately a single file: the JSON document lives here as a
string rather than being read from `data.json`, so the example runs the same on
the C backend, which has no file access. `data.json` next to this file is the
same document, for reading.

```fn
function field(doc: string, key: string): string {
  return unwrap_or(json_get(doc, key), "");
}

function count_of(pairs: string, name: string): number {
  let items = split(pairs, ",");
  let i = 0;
  while (i < len(items)) {
    let pair = split(str(at(items, i)), ":");
    if (len(pair) == 2 && str(at(pair, 0)) == name) {
      return int(at(pair, 1));
    }
    i = i + 1;
  }
  return -1;
}

function stock_map(pairs: string): map {
  let out = {};
  let items = split(pairs, ",");
  let i = 0;
  while (i < len(items)) {
    let pair = split(str(at(items, i)), ":");
    if (len(pair) == 2) {
      out = put(out, str(at(pair, 0)), int(at(pair, 1)));
    }
    i = i + 1;
  }
  return out;
}

function total_stock(counts: map): number {
  let names = keys(counts);
  let total = 0;
  let i = 0;
  while (i < len(names)) {
    total = total + int(unwrap_or(get(counts, str(at(names, i))), 0));
    i = i + 1;
  }
  return total;
}

function rate(text: string): result {
  let n = int(text);
  if (n <= 0) {
    return Err("tax rate must be positive");
  }
  return Ok(n);
}

function reorder(pairs: string, floor: number): list {
  // Walked in the order the document lists them, not over `keys(counts)`:
  // map key order is not specified and differs between the interpreter and the
  // C backend, so a report that has to be reproducible does not depend on it.
  let out = [];
  let items = split(pairs, ",");
  let i = 0;
  while (i < len(items)) {
    let pair = split(str(at(items, i)), ":");
    if (len(pair) == 2 && int(at(pair, 1)) < floor) {
      push(out, str(at(pair, 0)));
    }
    i = i + 1;
  }
  return out;
}
```

```exec
const doc = "{{\"region\": \"eu\", \"tax_rate\": \"8\", \"orders\": \"widgets:120,gadgets:45,cogs:7,sprockets:0\"}}";

let region = field(doc, "region");
let pairs = field(doc, "orders");
let counts = stock_map(pairs);
let total = total_stock(counts);
let tax_rate = rate(field(doc, "tax_rate"));

print("region: " + region);
print("total units: " + str(total));
print("widgets: " + str(count_of(pairs, "widgets")));
print("bolts: " + str(count_of(pairs, "bolts")));

if let Ok(r) = tax_rate {
  print("tax: " + str(idiv(total * r, 100)));
} else {
  print("tax: unknown");
}

let low = reorder(pairs, 10);
print("reorder: " + join(low, ", "));

if let Err(e) = rate("0") {
  print("bad rate: " + str(e));
}
```
