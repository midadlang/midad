# Agents: where midad stands next to five frameworks

This page answers one question with evidence: **if someone is building AI
agents, why would midad be better than Spring AI Agent, Koog, LangGraph, Mastra
or Pydantic AI?** It was written after the Spring AI Agent announcement in
December 2026, and it is deliberately unflattering where the evidence is.

It is a comparison, not a plan. Nothing here adds a surface to the language,
and nothing here is a promise about what midad will become.

## The two claims, kept apart

The question hides two different claims, and they stand or fall separately.

1. **A model writes a correct midad program more often than a correct program
   in Java or TypeScript.** This is measurable. Section
   [The one claim that can be a number](#the-one-claim-that-can-be-a-number)
   designs the measurement, and the pilot at the end ran a first slice of it.
2. **The runtime enforces the boundary that the frameworks leave to
   application code.** This is architectural: in midad a program cannot read a
   file, open a socket or reach a database without a grant written in its
   frontmatter, and the check happens in the interpreter, not in a library the
   program calls. In all five frameworks the equivalent is code the developer
   (or the model) writes inside a hook, a processor or a node.

Claim 2 is real today and is the one worth arguing. Claim 1 was **not**
confirmed by the pilot: midad did not beat Java on the task set that exists.
Section [Where midad loses outright](#where-midad-loses-outright) lists the
places where midad loses before either claim is reached.

## Method

Each framework was checked against its own documentation or source on
2026-12-07, at the version named, not against announcement posts. The only
announcement used is Spring's own, and only for two dates it states about
itself.

| Framework | Version checked | Source |
| --- | --- | --- |
| Spring AI Agent | 0.8.0 (incubating, `spring-projects-experimental`) | [README](https://github.com/spring-projects-experimental/spring-ai-agent), [DESIGN.md](https://github.com/spring-projects-experimental/spring-ai-agent/blob/main/DESIGN.md), [announcement](https://spring.io/blog/2026/12/03/spring-ai-agent-announcement) |
| Koog | 1.4.0 | [docs.koog.ai](https://docs.koog.ai/), [graph-based agents](https://docs.koog.ai/agents/graph-based-agents/), [agent persistence](https://docs.koog.ai/features/agent-persistence/) |
| LangGraph | current docs, Python | [checkpointers](https://docs.langchain.com/oss/python/langgraph/checkpointers), [interrupts](https://docs.langchain.com/oss/python/langgraph/interrupts), [graph API](https://docs.langchain.com/oss/python/langgraph/graph-api) |
| Mastra | current docs, TypeScript | [guardrails](https://mastra.ai/docs/agents/guardrails), [structured output](https://mastra.ai/docs/agents/structured-output), [suspend and resume](https://mastra.ai/docs/workflows/suspend-and-resume), [snapshots](https://mastra.ai/docs/workflows/snapshots), [A2A](https://mastra.ai/docs/connections/a2a), [sandbox](https://mastra.ai/docs/sandbox/overview) |
| Pydantic AI | current docs, Python | [output](https://pydantic.dev/docs/ai/core-concepts/output/), [guardrails](https://pydantic.dev/docs/ai/harness/guardrails/), [durable execution](https://pydantic.dev/docs/ai/capabilities/durable_execution/overview/), [deferred tools](https://pydantic.dev/docs/ai/tools-toolsets/deferred-tools/), [A2A via fasta2a](https://ai.pydantic.dev/a2a/) |

midad's side is read from this tree: `SPEC.md` sections 5 and 8,
[docs/SECURITY.md](SECURITY.md), [docs/DIAGNOSTICS.md](DIAGNOSTICS.md),
[docs/LIMITS.md](LIMITS.md), [docs/APP-GAP-ANALYSIS.md](APP-GAP-ANALYSIS.md), and
measurements run against the published `v0.5.0` binary, named where they appear.

## The five, on six axes

| | Spring AI Agent 0.8.0 | Koog 1.4.0 | LangGraph | Mastra | Pydantic AI |
| --- | --- | --- | --- | --- | --- |
| **Typed contract** | `Agent<I, O>`, `Graph<I, O>`, `Node<I, O>`; inputs and outputs are Java records or Kotlin data classes, and the compiler checks that an edge connects compatible nodes | `strategy<Input, Output>`; every node has an input and output type, and edges carry the condition and the transform between them | `StateGraph(State)` over a `TypedDict`; node inputs are whatever the function accepts, and the model's own output has no schema unless you add one | `outputSchema` as Zod or JSON Schema on the agent; workflow steps declare `inputSchema` and `outputSchema` | `output_type=` a Pydantic model, dataclass or union; the value is validated on the way back, and a mismatch raises `ModelRetry` |
| **Where guardrails live** | Hooks, interceptors and features: DESIGN.md calls them "the seam for durability, retries, fallback models, guardrails or tool approval" | Not a documented feature; a check is a node you write in the graph | No guardrails page in LangGraph's own docs; a check is a node or an edge condition. LangChain's own guardrails page builds them as middleware "around model and tool calls", which is the agent API, not the graph | Processors (`inputProcessors`, `outputProcessors`, hybrid), some of them model-backed (`PromptInjectionDetector` classifies with an LLM) | Input, tool and output guardrails that run a callable you supply before the model, around a tool, and before the caller |
| **Durable execution** | `CheckpointFeature`: a checkpoint after each node and each tool round, with an in-memory or file store; resume re-executes the step that was interrupted | `Persistence` feature: a checkpoint after each node, holding message history, the last node, its output, the model, the tools and the agent's storage; in-memory, file or no-op providers | A checkpointer saves state at each super-step into threads; pending writes from nodes that finished are kept, and a failed run restarts from the last successful step | Workflow snapshots plus `suspend()`/`resume()`, with storage behind them | Ten durable engines (Temporal, DBOS, Prefect, Restate, Hatchet, AWS Lambda, Absurd, pgtask, Azure Durable Task, Airflow), plus step persistence for save, resume and fork without an engine |
| **Human in the loop** | `AgentNodes.interrupt(..)` or a tool throwing `InteractionRequiredException`; `resumeResult(runId, value)` resumes, even in an agent rebuilt after a restart | Not in the docs index as a feature (persistence, streaming, tracing, history compression, structured output are); an approval is a node | `interrupt()` inside a node, resumed with a value against the same `thread_id` | `suspend()` with a `resumeSchema`, resumed with typed data | Deferred tool calls with `requires_approval`, resumed by a handler, a person or a durable engine |
| **A2A** | Yes: `spring-ai-agent-a2a-client` and `-a2a-server`, an A2A task is a run and `input-required` is an interrupted run | Yes, beta: server, client and Koog integration | Not in its own docs index | Yes: A2A 0.3.0, agent card plus endpoint | Not in its docs; A2A goes through [fasta2a](https://ai.pydantic.dev/a2a/), a separate project |
| **Footprint** | JVM 17.0.19+ with Spring AI 2.1 and Reactor; Gradle or Maven build | JVM 17+ and Kotlin 2.2.0+ (also JS, WasmJS, Android, iOS targets) | Python process, plus LangSmith's Agent Server if you want managed persistence | Node process | Python process, plus an external service for each durable engine |

The only footprint numbers measured for this page are language floors on one
x86_64 Linux machine, each a hello-world, median of 15 runs: `java` 34.6 ms from
a JDK 21 that takes 346 MB on disk, `node` 24.6 ms, `python3` 10.3 ms, and
`midad` 8.0 ms from an 11.9 MB binary. That binary is the linux x86_64 release
build as it stood on 2026-12-07, the day of these runs: it is not the musl
static binary of [READINESS.md](READINESS.md), which is 3.5 MB, and not the
engine figure in [IDENTITY.md](IDENTITY.md). A Spring Boot, NestJS or Pydantic AI
application adds framework startup on top of those floors. None of the five was
started here, so no framework startup time is claimed.

What all five have in common matters more than what separates them. In every
one of them the *type* stops at the framework boundary: the model's output is
validated by a schema after the fact, and everything the agent does to the world
goes through tools the application registered. Isolation, where it exists at
all, is a separate environment for code the tools run: Mastra's sandbox docs say
plainly that `LocalSandbox` "runs commands on the application host by default
and isn't isolated or secure", and Pydantic AI ships microVM sandboxes (Smol,
BoxLite, OpenSandbox, Kubernetes) as harness integrations. None of the five
gives the *program* a capability set that the runtime refuses to exceed.

## midad today

| Capability | What exists | Where it is written down |
| --- | --- | --- |
| Typed values and a checker | `number`, `float`, `string`, `boolean`, `list`, `map`, `option`, `result`; a variable's type is fixed at declaration; `midad check` refuses a program that does not type-check | [SPEC.md](../SPEC.md) section 8, [LLM-BRIEF.md](LLM-BRIEF.md) |
| A contract in the file | YAML frontmatter: `permissions`, `imports`, `static`, `persist`, `module`, `entry`. A Markdown file without it never executes | [SPEC.md](../SPEC.md) section 5, [getting-started.md](getting-started.md) |
| Permissions enforced by the runtime | `fs_read`, `fs_write`, `net`, `env`, `ffi`, `ai`, `listen`, `db` are checked statically against a literal argument and again at run time; a relative grant resolves against the program's own directory; a native build bakes the paths in and refuses a wildcard by name | [SECURITY.md](SECURITY.md), [SPEC.md](../SPEC.md) section 5 |
| SQLite in the language | `db.open`, `db.exec`, `db.query`, `db.begin`, `db.commit`, `db.rollback`, parameters bound and never interpolated, a `db:` grant decided on real paths | [DATABASE.md](DATABASE.md), [SQLITE.md](SQLITE.md) |
| Diagnostics a program can act on | Every refusal carries a code, a position, and where the checker knows it the expected type, the actual type and the fix; `midad check --json` is the same data, and `midad explain` prints the table of 104 codes | [DIAGNOSTICS.md](DIAGNOSTICS.md) |
| Three execution paths | Interpreter, C backend (whole-program AOT, needs `cc`), Cranelift (AOT and JIT, no external toolchain); a backend that cannot do something exactly refuses it by name | [SPEC.md](../SPEC.md) section 8, [BUILTIN-SUPPORT.md](BUILTIN-SUPPORT.md) |
| One binary, nothing to install | The `v0.5.0` `x86_64-unknown-linux-gnu` archive is 11,941,736 bytes and starts in 8.0 ms (median of 15 runs, measured here) | release page, this page |
| `ai:intent`, the block for a model call | Its syntax, a declared output type (`number`, `float`, `string`, `boolean`) and a `fallback:`; today a call answers the fallback and no model is called | [SPEC.md](../SPEC.md) section 3 |

That last row is where the comparison stops being favourable, and the next
section says why.

## What midad does not have

Each line is a fact about this tree, with the place it is recorded. None of
these is a plan.

- **No model provider.** `ai:intent` blocks run their `fallback:` and nothing
  else: "there is no LLM provider in the tree" ([LIMITS.md](LIMITS.md) section
  Runtime behaviour), and the README's block table says the same. midad cannot
  call a model today, so it cannot be an agent runtime today.
- **No streaming.** No server-sent events, no chunked or streaming response:
  `text/event`, `chunked` and `transfer-encoding` do not appear anywhere in
  `crates/`.
- **No A2A.** A grep of `crates/` for `a2a` finds nothing.
- **No retries.** A grep for `retry` finds nothing: a failed `http_get` is a
  failed `http_get`.
- **No scheduling and no sleeping.** No `cron`, no timer, no `sleep`.
- **No threads, channels, atomics, locks or `async`/`await`.** `par` is the only
  parallel construct, and the interpreter runs it serially. A program with a
  `state:` block runs on one interpreter instance ([LIMITS.md](LIMITS.md)
  section Concurrency).
- **No execution checkpointing.** `persist:` saves `state` blocks to a JSON file
  between runs. That is program state, not a checkpoint of a run in flight, and
  there is no resume-from-step.
- **Untyped collections.** Lists and maps hold `any`, so every read needs a cast
  before it is useful: `int(at(xs, i))`. Recorded as a goal not met in
  [SPEC.md](../SPEC.md) section 8 and measured as the main cost in
  [LLM-EVAL.md](LLM-EVAL.md).
- **No package manager, by decision.** `imports:` merges local files;
  `dependencies:` is parsed and unused ([LIMITS.md](LIMITS.md)).
- **No language server.** `editors/vscode` ships syntax colouring only
  ([LIMITS.md](LIMITS.md) section Not built at all).
- **The compiled backends refuse uploads, and a Cranelift build refuses
  `db.query`**, so an app that reads rows back out of a database runs
  interpreted or on the C backend, while one that only writes can be compiled
  ([APP-GAP-ANALYSIS.md](APP-GAP-ANALYSIS.md)).
- **No migrations, no revocable sessions, no rate limit, no background work**
  ([APP-GAP-ANALYSIS.md](APP-GAP-ANALYSIS.md)).

## Where midad loses outright

Before any measurement, midad loses these, and no result below changes it.

- **Ecosystem.** The five sit on top of libraries that already exist: every
  model provider, every vector store, every observability vendor, MCP servers,
  auth, queues. midad has `lib/midad-web` and whatever you vendor in by hand.
- **Tooling.** IDE completion, debuggers, tracing UIs, time-travel through a
  run, evaluation dashboards. LangGraph has LangSmith, Mastra has Studio and
  evals, Pydantic AI has Logfire, Koog has OpenTelemetry tracing. midad has
  `midad check --json` and nothing that watches a run.
- **Hiring and familiarity.** JVM, Python and TypeScript developers exist. midad
  developers do not, and no model has seen midad in training, which is exactly
  why the brief in [LLM-BRIEF.md](LLM-BRIEF.md) has to be handed to the model
  before it writes anything.
- **Vendor support and documentation depth.** Five teams with release trains,
  security policies and support contracts, against one author and a docs folder.
- **Everything in the previous section.** No provider, no streaming, no A2A, no
  retries, no scheduling, no checkpointing.

The honest summary for someone deciding today: to build an agent product this
quarter, use one of the five. midad is not a candidate, and saying otherwise
would be marketing.

## The one claim that can be a number

What is left is the claim a language can be held to: **given the same tasks,
the same model and one attempt each, does a model produce a working midad
program more often than a working Java or TypeScript program, and when it does
not, does midad catch the error before the program runs?**

The tree already has most of the measuring half:

- [../eval/tasks.json](../eval/tasks.json): 20 small function tasks, 63 hidden
  tests, each naming a signature, a description and the exact expected output.
- [../eval/run.py](../eval/run.py): runs a writer command (`--model-cmd`, which
  takes the prompt on stdin and prints code) and scores what comes back, per
  language.
- [../eval/PRIMER_midad.md](../eval/PRIMER_midad.md): the 21-line brief the
  midad arm gets, because no model has seen the language.
- [../bench/llm_eval.py](../bench/llm_eval.py): the same idea for a directory of
  files already on disk, with the stages split into parse, type-check and run.

What it does not have: a TypeScript or Java arm, a count of compiler errors, a
count of iterations to green, or a task set hard enough to make any of those
numbers move. The pilot below is the first slice.

Its own self-check is red as this page is written, which has to be fixed before
any of it is trusted: `MIDAD=<v0.5.0 binary> python3 eval/run.py --refs --lang
midad` scores 19/20, because `eval/ref/mdx/is_anagram.md` writes
`join(sort(chars(lower(a))), "")` and the checker refuses `sort` as an
expression: it changes its list in place and answers nothing, so it can only be
a statement. [EVAL.md](../EVAL.md) records the 20/20 that no longer holds.

### The design

**Hypothesis.** On the same prompts with the same model, the first attempt at a
midad program compiles and produces the right output more often than the first
attempt in Java or TypeScript, and the errors midad does report are the ones a
machine can act on without a human reading them.

**Three arms, one prompt set.** `midad`, `java` (javac, no framework), and
`typescript` (`tsc --strict`). Java + Spring is not a separate arm: Spring is a
framework around a language, and for a task that fits in one function it adds
build time and nothing else. A Spring arm belongs only in tier 3 below, where
the task is an agent.

**Three tiers, because one tier cannot answer the question.**

- **T1, functions.** The 20 tasks in `eval/tasks.json`. Cheap, already written,
  and too easy: see the pilot. Use it as a smoke test, not as evidence.
- **T2, programs.** 20 tasks that are a whole `.md` file or `Main.java` or
  `main.ts`: an HTTP route that reads a SQLite table, a route that writes a file
  it must have a grant for, a program that must refuse to read a path it was not
  granted, a JSON transform, a `persist:` state round-trip. Score compile,
  correctness and **whether the program refuses what it should**.
- **T3, agents.** 10 tasks shaped like the frameworks' own examples: a typed
  model call with a declared output type, a guardrail that must block a bad
  value, a checkpoint that must resume after a simulated crash, an approval
  step. Only this tier can compare midad to Spring AI Agent, Koog, LangGraph,
  Mastra or Pydantic AI, and a Spring AI Agent arm belongs here rather than in
  T1: it needs Maven, Spring AI 2.1 and a model key, and midad needs a provider
  before it can be its counterpart. Today midad has no provider, so **tier 3
  cannot be run at all**. That is the gap the comparison really exposes.

**Harness.** One process per (task, language, attempt):

```
python3 eval/run.py --model-cmd "<writer>" --lang midad --samples 1
python3 eval/score.py --lang midad ts           # pilot scorer, both arms
python3 eval/java_score.py                      # javac arm
```

Each arm writes into its own directory; nothing is retried inside an attempt.
The writer gets the task prompt and, for midad only, the frozen brief, hashed
before the run (`sha256sum eval/PRIMER_midad.md`) so a later edit to the brief
cannot explain a better score.

**Scoring, five numbers per arm.**

1. **First-pass compile rate**: the share of attempts the compiler accepts.
2. **First-pass correctness rate**: the share that also prints the expected
   output for every test case.
3. **Compiler errors per failed attempt**: how much the compiler had to say.
4. **Iterations to green**: how many fix-and-recompile cycles until correct,
   capped at 5, with the error text kept for each cycle. This is the number that
   separates "the compiler found it" from "the compiler stayed quiet".
5. **Silent-wrong rate**: programs that compile, run, and print the wrong
   answer. For an agent writing code unattended this is the only failure that
   reaches production, and it is the one a typed runtime should drive to zero.

**Sample size.** Report counts, not percentages, and never fewer than 50
attempts per arm: on 10 tasks one task is ten points, which is not a result. One
writer is not a measurement either; the honest minimum is three writers, one of
which has never seen the midad brief.

**What would falsify the claim.** Any of these ends it:

- midad's first-pass correctness is not better than the best other arm by more
  than the sample's noise, on T1 **and** T2, with the brief frozen.
- midad's iterations-to-green is higher than Java's on T2, where both languages
  have real structure to get wrong.
- midad's silent-wrong rate is not lower than TypeScript's on T2.

If any of those holds, the sentence "midad is a better target for AI-written
programs" is false as stated, and these docs should stop implying it. Claim 2
(the runtime enforces the boundary) survives independently, because it is a
fact about the interpreter, not a rate.

## The pilot: 10 tasks, three languages, one attempt each

Run on 2026-12-07 against the published `v0.5.0` binary
(`sha256 b0dd87e7017c06206af235d6a99292c3621e8be62cd1f1d97ab26a185a40c46f`,
`x86_64-unknown-linux-gnu`), `javac 21.0.13.1`, `tsc 7.0.2`, `node 22.23.5`.

Tasks: the first ten in `eval/tasks.json` (`sum_list`, `max_of`,
`reverse_string`, `is_palindrome`, `fizzbuzz`, `count_vowels`, `factorial`,
`gcd`, `is_prime`, `fib`), 33 test cases.

| Arm | Compiled first try | Correct first try | Compiler errors | Iterations to green | Silent wrong |
| --- | ---: | ---: | ---: | ---: | ---: |
| midad | 10/10 | 10/10 | 0 | 0 | 0 |
| Java 21 | 10/10 | 10/10 | 0 | 0 | 0 |
| TypeScript (`--strict`) | 10/10 | 9/10 | 0 | 1 | 1 |

The TypeScript failure is the interesting one and it is not a mistake by the
writer: `fib(90)` is 2880067194370816120, and JavaScript's only number type is a
float64, so the program prints 2880067194370816000. It compiles clean, runs, and
is wrong by 120. Java and midad both carry 64-bit integers, so both are exact,
and midad turns an overflow into `R0001: integer overflow` rather than wrapping
([SECURITY.md](SECURITY.md)).

**What this shows.** midad imposes no first-pass tax on a writer who has never
written it before and has only a 21-line brief: ten for ten, no compiler errors,
no repairs. That is a narrower claim than "better", and it is the only one the
numbers support.

**What it does not show.** Anything about difficulty. All three arms were
written by one model in one sitting, and a task set on which every arm compiles
ten for ten cannot separate them. It is also not a clean test of the
brief: the writer had read [LLM-EVAL.md](LLM-EVAL.md), which documents the
`int(..)`/`str(..)` cast pitfall around untyped lists, and had seen one
reference solution (`is_anagram`) while checking a stale-ref failure. Neither
is one of the ten tasks, but both are information a cold writer would not have.

**Reproducing it.** The two scorers are not in this tree: this page was written
under the docs-only freeze that runs until 1.0, so `score.py` (midad and
TypeScript arms) and `java_score.py` (javac arm) were kept outside the
repository. They belong under `eval/` before the first real run, and the
commands are otherwise exactly what was run:

```
curl -L -o /tmp/m.tgz https://github.com/midadlang/midad/releases/download/v0.5.0/midad-x86_64-unknown-linux-gnu.tar.gz
sha256sum /tmp/m.tgz     # b0dd87e7017c06206af235d6a99292c3621e8be62cd1f1d97ab26a185a40c46f
mkdir -p /tmp/bin && tar xzf /tmp/m.tgz -C /tmp/bin
MIDAD=/tmp/bin/midad python3 eval/score.py --lang midad ts
python3 eval/java_score.py             # javac 21 and java on PATH, paths at the top of the script
```

The pilot's programs, scorers and raw results are not in this repository: one
run's output is not a fixture, and committing the generated programs would
invite treating one pass as a standard. The design above is what should be
committed, with the scorers beside it.

## Verdict

midad wins one thing today, and it is not features. A program written in midad
carries its own contract: what it may read, write, reach and listen on, checked
twice, in a file a person can read and a model can be handed. The five
frameworks put that boundary in application code, and the type stops at the
framework edge. That is a real difference, it is the difference a language can
own, and no framework can copy it without becoming a language.

Everything else goes the other way. They have providers, streaming, A2A,
retries, checkpointing, human-in-the-loop, tooling, hiring and users. midad has
none of those, and the one primitive that would make it an agent runtime,
`ai:intent`, runs its fallback because there is no provider behind it.

So the answer to "why would we be better than them" is: not as an agent
framework, and not today. The bet worth making is narrower and slower, that
agents will be written *in a language* rather than *configured inside a
framework*, and that the language which wins that is the one whose runtime can
say no. That bet is unproven, the pilot above does not prove it, and this page
should be re-read rather than quoted whenever the claim is made.
