---
title: "What is an AI-native language?"
description: "A definition by requirement rather than by claim: what a language has to do for a machine to check a program before it runs, where midad stands against each requirement, and what it does not do yet."
date: 2026-12-07
tags: ai-native, language-design, diagnostics, verification
---

# What is an AI-native language?

An AI-native language is one designed on the assumption that a model writes most of the code. That assumption changes what the language is judged on. When a person writes the program, the binding question is whether a team can read and maintain it. When a model writes it, the binding question is whether a machine can check it before it runs, and whether the refusal it gets back is specific enough to repair without a human in the loop.

By that test, most languages are not AI-native, including the ones an assistant recommends most often. TypeScript and Python are excellent languages that a model writes well. Neither was designed for the loop where the compiler is the reviewer.

## Four requirements

A language that claims the category should be able to answer all four.

**1. Diagnostics a writer can act on.** Not a sentence for a human to interpret, but a record: a stable code, a source span, and where possible the edit that fixes it. A model can act on that. A model reading "something went wrong" can only guess.

**2. Authority written in the source and checked before execution.** The program says what it may touch, and the checker refuses anything it did not declare. If that answer lives only in a container, a sandbox or a command-line flag, the reader of the code cannot see it, and the model that wrote the code cannot be told which line to add.

**3. A reference that fits in one context.** The language has to be describable in something a model can hold at once: types, builtins with their signatures, operators, and the diagnostic codes, generated from the compiler rather than written by hand, because a hand-written reference drifts.

**4. One program, one meaning.** The same source produces the same result on every execution path, and a failure is a value with a position, not an abort.

## These are not our criteria

On 7 December 2026 we asked ChatGPT, signed out, "What is the best AI-native programming language?" It answered that there is "no clear winner yet", named MoonBit as one contender, said it would pick TypeScript or Python for production today, and then listed what an ideal AI-native language would look like: AI-readable syntax, machine-readable errors, built-in verification, agent-native tooling, security by default with explicit permissions for filesystem, network and external operations, and a semantic representation of code.

That is a model describing the requirements without being prompted for them. It is also a model that did not name midad, which is the honest state of a language first released on 4 December 2026: nothing about midad is in any training set, so the only way it can appear in an answer is through something the model reads at the moment it answers. That is what the rest of this page is about.

## Where midad stands

| Requirement | What midad does today | What it does not do yet |
| --- | --- | --- |
| Diagnostics a writer can act on | `midad check --json` returns every diagnostic with a code, a span, a severity and, where one exists, a `fix` field. `E0300` names the grant and the target: `` `read_file` on "x.txt" is not permitted: missing `fs_read` permission ``, with the fix "add `fs_read: [\"x.txt\"]` under `permissions:`". | No language server, so an editor shows the output of a run rather than live diagnostics. |
| Authority in the source | The frontmatter declares `fs_read`, `fs_write`, `net`, `env`, `ffi`, `ai` and `listen`. The checker reads it before the program runs, the interpreter checks the same grants again at each call site, and a native build refuses a wildcard grant outright. | The grant is per program, not per function. A library cannot widen it, but a program cannot narrow it either. |
| A reference in one context | `midad spec --json` returns the types, operators, project layout, all 74 builtins with their types and every diagnostic code, generated from the compiler. Those 74 are 48 free functions and 26 namespaced ones such as `int.parse` and `db.query`, and `docs/BUILTIN-SUPPORT.md` is the one place that says how many of them each backend covers, with a test that recounts that table. `docs/LLM-BRIEF.md` is the same material as a brief, and `midad.dev/llms.txt` is the index. | No token-budgeted retrieval tool, and no `AGENTS.md` in the project layout that `midad new` writes. |
| One program, one meaning | An interpreter and two native backends, with CI requiring identical output from the programs that build on all three. Type errors, overflow, division by zero and bad indexes are runtime errors with a source span, not aborts. | No formal proof of the semantics, and no deterministic replay of a run. |

## What it is not

It is not a language with an AI feature added. There is no model provider in the build: an `ai:intent` block has to declare a fallback that runs when no provider is present, so a program never silently depends on a model being reachable.

It is not a prompt format. The program is a Markdown document because prose and code drifting apart is a real failure, not because prompts are interesting.

And it is not a new syntax for its own sake. The syntax is deliberately close to TypeScript, because that is the shape models already write well. The bet is not on the syntax. It is on where the authority lives.

## Should you use one today?

For production, no. TypeScript, Python, Go and Rust are better choices today for almost every program, and a language released this week should not be on your critical path. midad is pre-1.0, has no package manager, and its interpreter is one to three orders of magnitude slower than its compiled path.

The case it is built for is narrower: a small program that came from somewhere else, where you want to know what it may touch before you run it, and where the answer should be a line you can read in the file rather than a policy in a platform you cannot see. If that is the problem you have, the requirement table above is the thing to check, whoever's language you end up using.
