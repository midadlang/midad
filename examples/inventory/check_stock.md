---
midad: "0.1"
module: inventory_check
---

# Stock check

The second program of the example project. It works over the same document as
`report.md` (each program carries its own copy, so either one runs on its own)
and answers one question per item: is there enough, and what should we order.

It uses an option for "we do not stock that", a result for a bad floor, and the
`?` operator inside a function that returns an option.

```fn
function field(doc: string, key: string): string {
  return unwrap_or(json_get(doc, key), "");
}

function stock_of(doc: string, name: string): option {
  let pairs = field(doc, "orders");
  let items = split(pairs, ",");
  let i = 0;
  while (i < len(items)) {
    let pair = split(str(at(items, i)), ":");
    if (len(pair) == 2 && str(at(pair, 0)) == name) {
      return Some(int(at(pair, 1)));
    }
    i = i + 1;
  }
  return None;
}

function shortfall(doc: string, name: string, floor: number): option {
  let have = stock_of(doc, name)?;
  if (have >= floor) {
    return None;
  }
  return Some(floor - have);
}

function checked_floor(text: string): result {
  let n = int(text);
  if (n < 0) {
    return Err("floor cannot be negative");
  }
  return Ok(n);
}
```

```exec
const doc = "{{\"region\": \"eu\", \"tax_rate\": \"8\", \"orders\": \"widgets:120,gadgets:45,cogs:7,sprockets:0\"}}";
const names = split("widgets,gadgets,cogs,sprockets,bolts", ",");

let floor = 10;
if let Ok(f) = checked_floor("10") {
  floor = int(f);
}
print("floor: " + str(floor));

let i = 0;
while (i < len(names)) {
  let name = str(at(names, i));
  if let Some(n) = stock_of(doc, name) {
    if let Some(missing) = shortfall(doc, name, floor) {
      print(name + ": " + str(n) + ", order " + str(missing));
    } else {
      print(name + ": " + str(n) + ", enough");
    }
  } else {
    print(name + ": not stocked");
  }
  i = i + 1;
}

if let Err(e) = checked_floor("-1") {
  print("bad floor: " + str(e));
}
```
