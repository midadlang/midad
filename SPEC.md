# midad language specification, version 0.1 (draft)

Status: parser, static checker, tree-walking interpreter, HTTP server, formatter
and bundler are implemented. Two native backends compile a typed subset: one
that emits C and builds it with `cc` (the default for `--native-all`), and a
Cranelift one (crates/midad-native). A bytecode executor for a small subset of
blocks sits in front of the tree walker as an optimisation
(`crates/midad-core/src/vm.rs`); it is not a second language definition, and the
tree walker remains the interpreter of record.

## 1. Principles

1. A `.md` file is a program only if it opens with YAML frontmatter that has an
   `midad:` key. Any other Markdown file is rejected (`E0001`), never executed.
   Files written before the rename say `mdx:` instead; that key is still
   accepted and behaves identically, so no old file needs editing. A file that
   carries both keys is an error (`E0006`).
2. Prose and ordinary code fences (` ```rust `, etc.) are documentation. The
   runtime ignores them.
3. Only fences whose info string is `state`, `exec`, `fn`, `types`,
   `native:NAME`, `ai:intent`, `before`, `route:METHOD PATH`, `command:NAME` or
   `html:NAME` are code.
4. Everything is deny-by-default. Capabilities must be declared in the
   frontmatter and are checked statically.
5. Every diagnostic that points at a place carries a byte span into the
   original `.md` file, so line and column refer to the Markdown source. A
   whole-project warning with no single place (a vendored copy that changed,
   `W003`) carries no position instead of a made-up one.
6. The surface syntax is TypeScript-like (`let`/`const`, `function f(x:
   number): number`, braces, `;`), so both humans and language models can
   reuse what they already know.

## 2. Grammar (EBNF)

```ebnf
file        = frontmatter , { block | prose } ;
frontmatter = "---" NL , yaml , "---" NL ;           (* must contain key `midad` *)
prose       = (* any Markdown; ignored *) ;
block       = state | exec | fn | types | native | intent | before | route | command | html ;

state   = "```state" NL , { ident ":" type "=" const ";" NL } , "```" ;
exec    = "```exec"  NL , { stmt } , "```" ;
fn      = "```fn" NL , { fundecl } , "```" ;
types   = "```types" NL , { alias | interface } , "```" ;
native  = "```native:" ident NL , "lib:" text NL , "symbol:" text NL ,
          "sig:" "(" [type {"," type}] ")" "->" type NL , "```" ;
intent  = "```ai:intent" NL , "name:" ident NL , [ "input:" param {"," param} NL ] ,
          "output:" scalar NL , "prompt:" text NL , [ "fallback:" expr NL ] , "```" ;

before  = "```before" NL , { stmt } , "```" ;              (* runs on every matched request, before its route;
                                                               `req: map` in scope; what it declares is in the
                                                               route's scope; `return respond(...)` answers and
                                                               the route never runs *)
route   = "```route:" METHOD path [ handler ] NL , { stmt } , "```" ;
                                                            (* `req: map` in scope; must return respond(...);
                                                               with a handler the body is empty and the named
                                                               function answers: `function h(req: map): map` *)
command = "```command:" ident NL , { stmt } , "```" ;      (* `args: list` in scope *)
html    = "```html:" ident NL , { template-line } , "```" ; (* indentation is nesting; rendered by html("NAME") *)
template-line = indent , ( "doctype html" | "|" text | "if" expr | "else" | "for" ident "in" expr | element ) NL ;
                                                            (* `if` and `for` take the lines indented under them *)
element = ident { "." ident | "#" ident } [ "(" [ attr { [ "," ] attr } ] ")" ] [ text ] ;
METHOD  = "GET" | "POST" | "PUT" | "PATCH" | "DELETE" ;
path    = "/" { segment "/" } ;                          (* `:name` segments are captured in req.params *)

fundecl   = "function" ident "(" [ param {"," param} ] ")" [ ":" type ] "{" NL , { stmt } , "}" NL ;
alias     = "type" ident "=" type ";" NL ;                (* recorded; not yet resolved by the checker *)
interface = "interface" ident "{" NL , { ident ":" type ";" NL } , "}" NL ;

param   = ident ":" type ;
type    = "number" | "float" | "string" | "boolean" | "list" | "map" | "any" | "void"
        | "fn"                                           (* parameter type only: see 6.2 *)
        | "Result<" type "," type ">"                    (* the flat `result`; payload types not tracked *)
        | "Option<" type ">" ;                           (* same *)
scalar  = "number" | "float" | "string" | "boolean" ;
        (* `int` and `bool` remain accepted as aliases of `number` / `boolean` *)

stmt    = "let" ident [ ":" type ] "=" expr ";"        (* mutable binding *)
        | "const" ident [ ":" type ] "=" expr ";"      (* immutable binding; reassignment is E0234 *)
        | ident "=" expr ";"                           (* assignment to a mutable variable *)
        | "return" [ expr ] ";"
        | "if" "(" expr ")" "{" NL , { stmt } , "}" [ "else" ( "{" NL { stmt } "}" | if-stmt ) ] NL
        | "while" "(" expr ")" "{" NL , { stmt } , "}" NL
        | "break" ";"                                   (* leaves the innermost while *)
        | "continue" ";"                                (* next test of the innermost while *)
        | call ";" ;
(* one statement per line; `}` may share a line with `else {`; blank lines are
   skipped and `//` starts a line comment *)

expr    = or ;
or      = and { ("or" | "||") and } ;
and     = cmp { ("and" | "&&") cmp } ;
cmp     = add [ ("=="|"!="|"<"|"<="|">"|">=") add ] ;     (* left-assoc in the parser *)
add     = mul { ("+"|"-") mul } ;
mul     = unary { ("*"|"/"|"%") unary } ;
unary   = ( "-" | "not" | "!" ) unary | primary ;
primary = INT | FLOAT | STRING | "true" | "false" | "null" | ident | "{" [ expr ":" expr {"," expr ":" expr} ] "}"
        | call | "[" [ expr {"," expr} ] "]" | "(" expr ")" ;
call    = name "(" [ expr {"," expr} ] ")" ;               (* name may contain dots: fs.read *)
STRING  = '"' { char | "{{" | "}}" | "{" ident [ ":" "." INT "f" ] "}" } '"' ;
        (* a hole inserts a value: `{name}` is `str(name)`, `{name:.Nf}` is
           `float.fixed(name, N)`; `{{` and `}}` write a literal brace, and a
           lone `{` or `}` is E0100 *)
```

## 2.1 Modules and projects

A file may import other files. The key is in the frontmatter, next to the
permissions, because that is where a program states what it is allowed to do:

```yaml
imports:
  - ./lib/format.md
  - ./lib/money.md
```

- Paths are relative to the importing file, and must end in `.md`.
- An imported file contributes its **declarations**: functions, `state`,
  `types`, `native:` bridges, `ai:intent` directives and `html:` templates.
- It never contributes its `exec`, its routes or its commands. Importing a
  library cannot run code or serve a route.
- Permissions do not flow. The importing program's frontmatter is the only
  grant, and imported code is checked against it, so a library that reads a
  file is legal only where the program that imports it granted that path. A
  library cannot widen the program that uses it.
- Each imported file is a **module**, and its declarations are reached through
  its name: `money.total(...)`, `store.count`, `html("view.page")`. The name is
  the `module:` in the file's frontmatter, or the alias an import line asks for:

  ```yaml
  imports:
    - ./lib/money.md
    - ./lib/format.md as fmt
  ```

- Two files may declare the same function, state or template: `store.add` and
  `cart.add` are different names, and neither is in the way of the other. What
  cannot collide is the alias: two imported files may not take the same one
  (`E0312`), and an alias may not be a name a builtin already uses, such as
  `int` or `time` (`E0318`).
- Inside its own file a module writes its declarations unqualified: `total` in
  `money.md` calls `cents(...)` in `money.md` as `cents(...)`, and reads and
  writes its own state the same way. Qualifying is for the other side of the
  module boundary.
- The rename happens at merge time and changes names only. Spans, routes and the
  shape of the AST are untouched, so the checker, the interpreter and both
  native backends never learn that modules exist. Every diagnostic is shown with
  the name the user wrote (`money.total`), never the merged one.
- `persist:` writes state by its merged name, so an imported module's state is
  stored as `module__name`. The entry file's own state is unaffected.
- A file reached twice is loaded once (diamond imports are fine).
- An imported file must itself be a midad program, frontmatter included
  (`E0314`).

Errors: `E0310` import cycle (the message names the chain), `E0311` a file that
cannot be read or does not exist, `E0312` two imported files taking the same
alias, `E0313` an import that is not a `.md` file, `E0314` an imported file that
is not a program, `E0318` an alias that is not a name or that a builtin already
uses. A name declared twice in one file is `E0200`.
`E0315`, `E0316`, `E0317` and `E0319` report an imported file that carries an
`exec` block, routes, commands or a `before` block: those are dropped, and a file
that looks like it runs and silently does not is the one outcome worth refusing
outright.

Diagnostics keep pointing at the file they came from: the checker reports the
imported file's own path, line and column.

A **project** is a directory with a `midad.toml`:

```toml
[project]
name = "ledger"
entry = "main.md"
```

`midad run .` and `midad check .` resolve the entry from the manifest. Passing
a file path still works and needs no manifest; that file's imports are resolved
either way. `midad build` bundles every file of the project, so a bundled
project keeps its file boundaries and its diagnostics.

The merge happens before checking, so the interpreter and both native backends
see one program and know nothing about imports.

## 3. AST node types

| Node | Source | Notes |
| --- | --- | --- |
| `FrontmatterConfig` | YAML header | `midad` (or the older `mdx`), `module`, `entry`, `persist`, `static`, `dependencies`, `imports`, `permissions`. Unknown keys are errors. |
| `StateDeclaration` | `state` block | typed, constant initializer |
| `TypeDecl` | `types` block | alias or interface; recorded for tooling, not yet resolved by the checker |
| `FunctionBlock` | `fn` block | name, typed params, return type, statements |
| `ControlFlow` | `if` / `while` inside bodies | `Stmt::If`, `Stmt::While` |
| `For` | `for x in list { }`: one iteration per element | spelled out at parse time as a `while` over an index with `at`, so every backend runs it |
| `Par` | `par i in A..B with total { }`: independent iterations, summed accumulator | `Stmt::Par` (C backend runs it on threads; the interpreter runs it serially) |
| `NativeBridge` | `native:` block | foreign symbol and signature |
| `AiIntent` | `ai:intent` block | schema-constrained LLM call with optional deterministic fallback |
| `BeforeBlock` | `before` block | middleware: statements that run on every matched request, in the scope its route then runs in |
| `RouteBlock` | `route:METHOD path [handler]` | a route body, or the name of a function that answers it, so the entry file mounts a library's handler |
| `HtmlTemplate` | `html:NAME` block | Pug-style indentation template, compiled to nodes at parse time; `html("NAME")` renders it to an escaped string, and `html("NAME", {"k": v})` binds the names its holes read. `if`/`else` and `for name in list` branch and loop over the lines indented under them; the loop variable is `any` and scoped to its body. Rendered by the interpreter (which runs the instruction list), by the C backend (which emits it as C) and by Cranelift (which emits it as blocks); a native loop binds a string, number or float, so a list of lists is refused. A native build binds holes by the variable of the hole's name, so the map must map each key to that variable and a mismatch is refused |

Types: `number` (i64), `float`, `string`, `boolean`, `list`, `map` (string keys), `any`, `void`.
No implicit conversions (`1` is not a `float`; write `1.0`). `any` is gradual
typing: it is accepted anywhere and checked at run time. `null` is the null value: its
`type_of` is `null`, it prints `null`, `is_null(null)` is true, and `is_none(null)` is a
runtime error because null is not an option. The empty option is spelled `None`.

## 4. Performance rules (for the native backend)

These rules exist so typed code can compile to fast native code. They are
normative for the language even where only the interpreter exists today:

1. Typed fast paths: when a function's parameters and locals are statically
   typed (not `any`), operations on them must not go through dynamic dispatch
   or runtime type lookup.
2. No implicit dynamic dispatch on typed code. Dynamism is opt-in via `any`
   and is boxed at the boundary.
3. Immutable by default: `const` is the recommended binding; `let` is
   required for mutation. State blocks are mutated only by assignment.
4. No null in typed code (goal; not yet enforced, `null` still exists and has
   type `any`).
5. Explicit errors (goal): `Result<T, E>` will be a real type; today it
   parses to `any` and runtime errors abort with a span.

Current status: the interpreter does not yet benefit from these rules; the
native backend (in progress) enforces 1-2 for all-`number` functions.

## 5. Security model

Frontmatter `permissions:` (all default to empty/false):

```yaml
permissions:
  fs_read:  ["config.txt"]     # literal paths, a directory ("data/" or "data/**"), or "*"; a relative one resolves against this file's directory
  fs_write: []
  net:      []                    # hosts `http_get` may reach: a scheme and host, and every path under it
  env:      ["HOME"]
  ffi:      ["libm.so"]
  ai:       true
  listen:   ["127.0.0.1:8787"]   # required if the file has route blocks
```

Frontmatter `persist: "state.json"` saves/loads `state` blocks (needs fs_read and fs_write for that path).

Static rules, enforced by `midad check`:

- `fs.read`, `fs.write`, `http.get`, `env.get` with a literal target must match
  an entry (or `"*"`) of the matching permission list. (`E0300`)
- A computed (non-literal) target requires an explicit `"*"` or, for
  `fs_read` and `fs_write`, a directory grant such as `"data/"`; the runtime
  then checks the resolved path against that directory. (`E0300`)
- Route blocks need `listen`; `persist` needs matching fs permissions; `static:`
  serves a directory, so it needs an `fs_read` grant that covers it. (`E0303`,
  `E0304`, `E0305`)
- A `db` grant names a database file and is decided on real paths like a file
  grant; `ATTACH` and `DETACH` are refused at run time. (`E0300`)
- A `native:` block needs its `lib` in `ffi`. (`E0301`)
- An `ai:intent` block needs `ai: true`. (`E0302`)

A native build (`midad build --native-all`) bakes the allowed paths and hosts
into the binary, so it refuses a `"*"` grant: a wildcard covers every file, and
a compiled binary cannot check a path against a set that has no members. The
interpreter honours `"*"` because it checks each call at runtime. Write the
paths you need, or run the program interpreted. (`midad check` still accepts
`"*"`; the refusal comes from the backend, with the reason in the message.)

The runtime enforces fs/env/ffi/ai/listen dynamically as well; the static check
alone is not a sandbox. Not a security boundary against hostile native libs:
once `ffi` is granted, the callee runs with the process's full rights.

## 6. Diagnostic codes

E0001 not an midad file, E0002-E0005 frontmatter, E0100 expression syntax,
E0110-E0111 names/function declarations, E0120-E0182 block syntax,
E0165 missing `;`, E0200-E0204 duplicates (E0204 is a route defined twice),
E0210 missing return,
E0220-E0222 entry point, E0230-E0234 types (E0234 const assignment),
E0235 `break`/`continue` outside a loop,
E0240-E0243 names/calls, E0245-E0250 `?` and `par`,
E0251-E0257 `html:` templates, `before` blocks and route handlers,
E0260 using the result of an in-place call (7.1),
E0300-E0305 permissions, E0310-E0319 imports, modules and projects,
E0341-E0346 function names passed to `fn` parameters (6.2).

## 6.2 Functions as arguments

A parameter typed `fn` takes the **name** of a function, with no parentheses:
`twice(double, 3)`. This is a compile-time feature, not a value. Before the
checker runs, every call to a function with `fn` parameters is rewritten to a
call of an ordinary copy made for the function names in those positions
(`twice__double`), and the original is dropped. Each distinct combination gets
one copy. The tree walker, the VM, the C backend and Cranelift never see `fn`,
so they cannot disagree about it.

- The argument must be the name of a function, a native, an `ai:intent` or a
  builtin, or a `fn` parameter of the enclosing function, which forwards it.
  Anything else is `E0342`.
- A function name anywhere else in an expression is `E0341`; `fn` as a return
  type, state type or native signature is `E0343`; the wrong argument count is
  `E0344`; assigning to or shadowing a `fn` parameter is `E0345`; passing a
  variable whose name is also a function's is `E0346`.
- Each copy is type-checked as ordinary code, so there is no signature syntax.
  A diagnostic inside a copy says which arguments the copy was made for.
- Permissions are the program's, so a function passed by name can do nothing the
  program could not already do by calling it directly.
- A function with a `fn` parameter that is never called is not checked at all;
  `W009` says so.
- Not supported, by design: storing a function name in a list or map, returning
  one, binding one with `let`, a function name computed at run time, and
  captured variables (closures).

## 6.1 `break` and `continue`

Both are statements, not expressions, and both apply to the innermost enclosing
`while`. The tree walker runs them, and so does the bytecode VM, by falling back to the
tree walker for any block that contains one. Both native backends compile them:
`break` jumps to the loop's exit block and `continue` to its head, which is the
same shape C uses, and the differential tests compare the printed output with
the interpreter's.

## 7. Runtime semantics (implemented)

- Tree-walking interpreter. Aggregates are shared copy-on-write values: a value
  copied earlier keeps its old contents when the original is changed.

### 7.1 The mutation rule (`push`, `set_at`, `remove_at`, `sort`)

`push`, `set_at`, `remove_at` and `sort` always change their first argument,
always, whatever that argument looks like. There is no special case for a bare
variable, and no pure version that answers a new list.

- `push(l, v)`, `set_at(l, i, v)` and `sort(l)` answer nothing (unit). Using
  their result is a compile error, `E0260`: `x = push(l, 1)` does not compile,
  and neither does `print(push(l, 1))`.
- `remove_at(l, i)` answers the element it took out, and shortens `l`.

Before (0.1.2 and earlier) and after:

    // before: push answered a new list, and the assignment was required
    xs = push(xs, 1);        // xs was replaced by a longer list
    push(xs, 1);             // silent no-op: the answer was thrown away

    // after (0.2.0): push changes xs and answers nothing
    push(xs, 1);             // xs is one longer
    xs = push(xs, 1);        // E0260, a compile error

Why not keep a pure `push` that answers a new list: it makes `push(l, 1)` with
no assignment a silent no-op, which is the failure mode that costs the most
time to find. A static error on the assignment is a better failure, and the
in-place form is what a reader of the program assumes anyway (C++ `std::sort`,
`Vec::push` in Rust, and the general advice to keep mutation explicit and
local).

Sources for the shape of the rule:

- C++ evaluation rules, `as-if`, and the aliasing assumptions the in-place form
  relies on: <https://en.cppreference.com/w/cpp/language/as_if>
- On avoiding implicit mutation in application code, and why an explicit
  statement is clearer than a returned copy: <https://sapegin.me/blog/avoid-mutation/>
- `Vec::push` in Rust, the in-place mutating method this mirrors:
  <https://doc.rust-lang.org/std/vec/struct.Vec.html>

The `spec --json` entry for each of the four carries `"mutates": true`, so a
model reading the spec sees the flag without reading this section.
- `/` is real division: `7 / 2` is 3.5, `7.0 / 2` is 3.5, and an integer pair is
  divided as floats. Integer division is the `idiv(a, b)` builtin, which floors
  (`idiv(-7, 2)` is -4, `idiv(7, -2)` is -4), refuses a zero denominator like `/`
  does, and reports `integer overflow` for the one pair that cannot be divided.
  `%` keeps its meaning, and it truncates with the quotient.
- A string with a `{name}` hole is a `+` chain built at parse time: the literal
  pieces, `str(name)` for a plain hole, and `float.fixed(name, n)` for
  `{name:.Nf}`. A hole holds a name, not an expression, so `{a + b}` is `E0100`.
  `{{` and `}}` write a literal brace; a lone `{` or `}` is `E0100` with the
  escape in the help. The count is 0 to 20. Nothing else is a format: no width,
  no padding, no alignment, and `{name:>8}` is refused rather than half-honoured.
  A hole on an `option` or a `result` is `E0262`, not the `W011` warning
  `str(...)` carries: a hole has no call in sight to explain the `Some(1)` it
  would print.
- Integer overflow, division by zero, bad index, wrong dynamic type: runtime
  error with a span, never a panic. An HTTP request runs under a 50M-step budget
  and a 2-second wall-clock budget; `midad run` and a compiled binary have no
  step budget.
- HTTP: one interpreter instance per core, each behind its own lock, so a
  CPU-bound route holds one instance and the others keep answering; a request
  that finds every instance busy gets 503. A program with a `state` block, or one
  served by native handlers, runs a single instance. `MIDAD_WORKERS` overrides the
  count; 1 turns the pool off.
- HTTP: `before` blocks run on every matched request, in source order, in the
  scope the route body then runs in; a `return respond(...)` in one answers the
  request. A path no route matches never runs them.
- HTTP: the request map holds `method`, `path`, `params`, `query`, `headers`,
  `body` and `ctx`. `ctx` starts as an empty map and is filled after every
  `before` block with the names that block declared, so a route answered by a
  handler, which receives only the request, reads middleware state through
  `get(get(req, "ctx"), "name")`. A body is parsed as JSON, or as a map when its
  content-type is `application/x-www-form-urlencoded` (an HTML form).
- `ai:intent` runs only `fallback:` (no LLM provider exists in this build).
- `midad build` with no flag bundles the interpreter with the source; it is not
  a compiler. `--native` compiles one function and `--native-all` compiles the
  whole program, to C or to Cranelift.

## 8. Design goals vs current state (honest)

| Goal | State |
| --- | --- |
| Static typing | Partial. Typed code is checked; `any` and `null` weaken it. |
| Typed collections | Not met. Lists and maps hold `any`; `at` and `get` payloads need `int()`/`str()` casts before use. Measured cost in [docs/LLM-EVAL.md](docs/LLM-EVAL.md). |
| No null | Not met. `null` exists. Plan: remove it, add option/result values. |
| Explicit errors | Partly. `Result<T,E>` and `Option<T>` keep their kind (so `?` is checked inside them) but the payload types are not tracked. |
| Immutable by default | Partial. `const` enforced statically; locals default to `let` in existing code. |
| Capability model | Met statically and at runtime (fs_read, fs_write, net, env, ffi, ai, listen, db). |
| Faster than Go / safer than Rust | Not met and not claimed. See BENCHMARKS.md. |
| Native code | Met for a typed subset, two ways: a C backend (whole-program AOT, needs `cc`) and a Cranelift backend (AOT and JIT, no external toolchain). The C backend refuses a construct it does not cover by name and falls back to Cranelift. |
| Multi-file projects | Met. `imports:` merges declarations before checking; `midad.toml` names the entry; imported permissions never flow. |
| HTML output | A `html:NAME` block renders escaped HTML from a Pug-style indentation template (`html("NAME")`, or `html("NAME", {"k": v})` to bind the holes). `if`/`else` and `for name in list` work inside a template, with indentation as the nesting and only a boolean as a condition. No partials. All three backends render a template that branches or loops: the interpreter runs the instruction list, the C backend emits it as C, and Cranelift emits it as blocks. A native loop binds a string, number or float, since the native subset has no dynamic values. |
| Small binary | Partly. The interpreter is one binary with nothing to install: `cargo build --release` from this tree is 11,825,240 bytes on x86_64 Linux, dynamically linked against glibc. A whole-program native build of a small program is about 17 KB. The release workflow builds four targets (gnu x86_64 and aarch64, darwin x86_64 and aarch64); it builds no static or musl binary, and no other target is tested. |

## 9. Roadmap (not built)

1. Native backend: widen the Cranelift builtin set beyond its current coverage
   (docs/NATIVE.md counts it). Whole-program AOT to a standalone executable is
   built, through the C backend.
2. Result/option types, remove `null`, package dependencies (local file
   imports are built; `dependencies:` is still parsed and unused).
3. Optional secondary backend: JS/Bun output target. Not a foundation.
4. Web target and mobile via code generation (Flutter/React Native) from the
   same Markdown definition. Not started.
5. Lightweight VM for small boards (Raspberry Pi class is plausible with the
   current binary; microcontrollers are not, they need a separate small
   bytecode VM without tokio or std).
6. Wasm modules, real `ai:intent` providers, `http.get`, Markdown tables as
   state, route headings.
