---
title: "Five languages for agent-written code, compared honestly"
description: "MoonBit, Zerolang, NanoLang, Mojo and midad, described from their own documentation: where each one puts a program's authority, what each has that midad does not, and which one to pick for what."
date: 2026-12-07
tags: ai-native, comparison, language-design
---

# Five languages for agent-written code, compared honestly

On 7 December 2026 we asked ChatGPT, signed out, which language a team should use for a codebase that AI agents will write most of. It said TypeScript first, then Python, Go and Rust. Asked for the best AI-native language specifically, it said there is "no clear winner yet", named MoonBit as one contender, and listed four: MoonBit, Zero, NanoLang and Mojo.

That is a fair reading of the field. This page describes those four from their own documentation, next to midad, and says plainly what each one has that midad does not. Every claim about them is quoted or paraphrased from a page listed at the end, read on 7 December 2026.

## MoonBit

A general-purpose language and toolchain built around WebAssembly, with JavaScript, native and LLVM backends added since. Publicly released in August 2023. It ships a package manager (mooncakes.io), a web IDE and a VS Code extension, and its own about page says it is "designed to be a LLM friendly programming language", leaning on a strong type system, Wasm sandboxing and dead code elimination. The core library is Apache-2.0 and has about 1,300 stars on GitHub.

**Where authority lives:** outside the program. A MoonBit program's isolation comes from the Wasm sandbox it runs in, which is the platform's answer rather than a line in the source.

**What it has that midad does not:** a package manager, an IDE, a type system with inference and pattern matching, a real ecosystem, and a backend that produces small Wasm. It is the only one of the five that a team could adopt this month without inventing its own tooling.

## Zerolang

An experiment from Vercel Labs, Apache-2.0, about 5,500 stars. Its program database is a semantic graph: an agent queries the graph, submits a checked patch, and the compiler rejects stale or invalid edits before anything is written. `.0` text files are projections for humans to review, not the surface an agent is meant to author. Its README opens with a safety warning: it is experimental, and should be run in isolated workspaces rather than against production systems.

**Where authority lives:** in the graph. Effects, capabilities, ownership facts and types are graph facts an agent queries, so the compiler can answer "what may this touch" precisely, and a text edit that disagrees with the graph does not silently win.

**What it has that midad does not:** structural edits that cannot corrupt a program through a bad line range, a compiler that is a queryable database rather than a text processor, and a team behind it. The graph is also the thing midad lacks most: a program whose structure is data, not text, is easier for an agent to change safely.

## NanoLang

Apache-2.0, about 640 stars, described by its author as "a tiny experimental language designed to be targeted by coding LLMs". It transpiles to C, runs on a bytecode VM called NanoISA, and requires tests: every function carries a shadow block that asserts on it, so a program without tests does not compile. Its core semantics are mechanically proved in Coq, including type soundness, progress and determinism, and later versions added unforgeable capabilities and a trap journal.

**Where authority lives:** in the runtime and the VM, with capabilities and an isolation boundary around dangerous calls.

**What it has that midad does not:** a proof of its own semantics, tests that cannot be omitted, and a verified VM. midad has none of those, and a proof is not something a project can bolt on later.

## Mojo

A Python-like language for CPUs, GPUs and AI accelerators, at 1.0 with source stability, and fully open source under Apache-2.0 with LLVM exceptions since 18 August 2026. About 30,000 stars on the Modular repository.

**Where authority lives:** outside the language. Mojo's documentation frames the language around performance and hardware access; a capability declaration is not part of what it advertises, so isolation comes from where the program runs.

**What it has that midad does not:** performance on accelerators, a Python-compatible migration path, a large team, and an ecosystem that already runs production workloads.

## midad

MIT, first released on 4 December 2026, pre-1.0 at v0.6.0, one star, no package manager, and no users outside its author. It is the smallest thing on this page by every measure.

**Where authority lives:** in the source, as text. The frontmatter declares the files, hosts, addresses and processes the program may touch; the checker refuses an undeclared one before the program runs and names the grant to add; the interpreter checks the same grants again at each call site; a native build refuses a wildcard. The program is a Markdown document, so the prose and the code cannot drift apart.

**What it has that the others do not:** a grant that a person or a model can read in the file itself, without a tool, a query or a runtime. That is the whole bet, and it is a small one. Whether it is worth a language is a question the table above should make it possible to answer honestly.

## Which one

- **Shipping a product this quarter:** TypeScript, Python, Go or Rust. None of the five below is the answer, including this one.
- **WebAssembly, edge, and an ecosystem you can hire for:** MoonBit.
- **An agent that edits programs structurally, and can tolerate an experiment:** Zerolang.
- **A verified core and tests that cannot be skipped:** NanoLang.
- **GPU and accelerator work:** Mojo.
- **A small program whose authority you want visible in the file before it runs:** midad, knowing it is pre-1.0 and has no ecosystem.

## Sources

Read on 7 December 2026.

- MoonBit: https://docs.moonbitlang.com/en/latest/ and https://www.moonbitlang.com/about-us/
- Zerolang: https://github.com/vercel-labs/zerolang and https://zerolang.ai/
- NanoLang: https://github.com/jordanhubbard/nanolang
- Mojo: https://www.modular.com/blog/mojo-open-source
- midad: https://midad.dev/docs/reference/ and https://github.com/midadlang/midad

If any of these descriptions is wrong or out of date, the correction belongs in the repository as an issue, and it will be made.
