---
title: "midad: the AI-native language, a Markdown file that runs"
description: "A small language where the file that explains the program is the program: the launch post, with the first-try eval and both tables."
---

A small language where the file that explains the program is the program.

midad is a programming language whose source files are Markdown. A `.md` file
with an `midad:` header is a program: the prose is the documentation, and the
fenced blocks are the code. `midad check` type-checks every block before
anything runs. `midad run` executes the file. `midad build --native-all`
compiles the typed subset to a native binary.

<figure class="video-embed">
  <iframe src="https://www.youtube-nocookie.com/embed/GVWy9hwtpIE" title="One Markdown file is the whole program — midad" loading="lazy" allowfullscreen></iframe>
</figure>


````
---
midad: "0.1"
module: hello
---

# Order report

The prose stays. `total` adds the prices. The `exec` block prints.

```fn
function total(prices: list): number {
  let sum = 0;
  for p in prices {
    sum = sum + int(p);
  }
  return sum;
}
```

```exec
let prices = [120, 45, 300, 16];
print("orders: " + str(len(prices)));
print("total: " + str(total(prices)));
```
````

```
$ midad run hello.md
orders: 4
total: 481
```

The same program runs in the browser, on the playground page: write it, press Run,
read the output. https://midad.dev/docs/playground/

A file can also be a server. A route is a block, not a decorator:

````
---
midad: "0.1"
module: api
permissions:
  listen: ["127.0.0.1:8787"]
---

# Todos

```route:GET /todos/:id
let id = get(get(req, "params"), "id");
return respond(200, {"id": id});
```
````

```
$ curl http://127.0.0.1:8787/todos/42
{"id":"42"}
```

## Two properties worth having

**The documentation cannot drift.** There is no second file to keep in sync,
because the file that explains the program is the program. This site is built the
same way: every code example on it is executed by the build, the build fails if
an example stops printing the output printed next to it, and it runs twice so the
two outputs have to match byte for byte.

The same gate covers the web library at
[docs/web](https://midad.dev/docs/web/): eight pages on the framework that ships
with the language, every example on them executed by the build.

**A program declares what it may touch.** File, network, process and listen
access is granted per program in the header, checked by `midad check` before
anything runs, and enforced again at runtime. There is no ambient authority, and
a native build refuses a wildcard grant outright, because a compiled binary has
no permission table to consult. If a model wrote the file, the header is the part
you can read before you run it.

## What it does not do

- No package manager, no registry, no lockfile. Also no libraries.
- No structs, records or enums. A map with string keys is the only record.
- Lists and maps are untyped, so `at(list, i)` returns `any` and needs a cast.
- No generics, no closures, no threads you create. `par` is the only parallel
  construct.
- The native path is narrower than the language: routes with inline bodies, FFI,
  blocking builtins and state persistence are refused by name.
- No debugger and no test framework. `midad check`, `midad fmt` and running the
  program are the tooling.

The full list is at [docs/limits](https://midad.dev/docs/limits/).

## Speed

`midad run` interprets, and the interpreter is the slow path: on a loop it is
tens of times slower than the same program compiled. `midad build --native-all`
compiles the typed subset through `cc -O2` or through Cranelift, and a compiled
route handler runs about three times the interpreted handler on the same work.
That ratio held when the same driver was run on a second machine; the absolute
milliseconds did not, which is why none are quoted here. The compiled path covers
a subset and refuses the rest by name.

Speed is not the claim of this launch. The measured numbers, the method and the
caveats are at [docs/handbook/performance](https://midad.dev/docs/handbook/performance/),
including the rows where midad is ahead and the rows where it is behind.

## Install

```
cargo install midad
```

Or take a prebuilt binary for {{platforms}} from the [latest
release](https://github.com/midadlang/midad/releases/latest); each archive has a
`.sha256` next to it.{{platforms_gap}} There is also a Homebrew tap and a
build-from-source path on the
[install page](https://midad.dev/docs/getting-started/install/).

The C backend needs `cc`. The interpreter needs nothing.

```
$ midad new notes
$ cd notes && midad run .
```

## Status

Early, pre-1.0, version {{version}}. One maintainer. No known users. No external
security audit: the review in the repo was written by the authors. MIT licensed.

There is an eval below this line, in the same post: pre-registered before the
first run, one task, four languages, three models, one attempt each, both tables
and every raw reply. It does not go the way we wanted, and it is the part worth
reading.

The code, the pre-registration and the raw replies:
https://github.com/midadlang/midad

<h2 id="eval">The eval</h2>

The claim: a model writes midad right on the first attempt more often than Python,
Go or TypeScript. The task, the prompts, the scoring rule and the definition of a
first attempt were committed before a cell ran: one task, four languages, three
models signed out on the same interface, one attempt per cell, no retries, no
feedback. midad's prompt carries the language's own brief, because no model has
seen midad; the other three get the task alone, which favours midad.

| run 1 | midad | Python | Go | TypeScript |
| --- | --- | --- | --- | --- |
| GPT-6 Luna | fail | pass | pass | pass |
| Claude Haiku 5.5 | fail | pass | pass | pass |
| Mistral Small 4 | fail | pass | pass | pass |

All three midad failures are at line 1, in the frontmatter: `docs/LLM-BRIEF.md`
said a frontmatter was required and never printed one, and pointed at an example
file a model reading a pasted brief does not have. Three models, three different
wrong shapes, the language never reached. That is a defect on our side, and the
most useful thing run 1 produced.

One disclosure that belongs with the numbers rather than in a footnote: the
interface renders Markdown, and a midad program is fenced Markdown, so midad
replies were mangled in capture. Python, Go and TypeScript contain no fences and
were not affected, and the midad column is a lower bound rather than a clean
result.

Run 2, with the brief printing the frontmatter block verbatim and the answer
format changed to a tilde fence with sentinel lines, the same instruction for all
four languages:

| run 2 | midad | Python | Go | TypeScript |
| --- | --- | --- | --- | --- |
| GPT-6 Luna | pass | pass | pass | pass |
| Claude Haiku 5.5 | fail | pass | pass | pass |
| Mistral Small 4 | not counted | pass | pass | pass |

Luna passed first try with no feedback: correct frontmatter, correct tie-break,
byte-identical output. Haiku failed on real code, writing `words = push(words, x)`
when push mutates in place and returns nothing; `midad check` named the fix, one
step after the point a first attempt is scored. Mistral's cell was lost to the
interface: correct frontmatter, but the reply came back as bare Markdown and the
closing `---` was rendered as a horizontal rule and dropped.

Across both runs midad passed once in five scored cells, with one further run-2
cell lost to the interface. Python, Go and TypeScript each passed all six of
theirs. So this does not show that a model writes midad first time more often than
the languages it is compared with; on this evidence it does not. What it shows is
narrower: a model with no exposure to the language, given the language's own
brief, produced a correct program on the first attempt with no feedback, and the
one failure was a real mistake the checker described exactly.

The brief now prints the frontmatter block, and the next run is the same task at a
larger size, with more models, published the same way whichever way it goes.

The pre-registration, all three amendments, every prompt, every raw reply and
every extracted program are in the repository:
https://github.com/midadlang/midad/tree/eval/preregistration-first-try
