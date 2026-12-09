# The docs, and what each one answers

The code is the truth; these pages say what it does today and what it does not
do yet. When a page and the code disagree, the code wins and the page is a bug.

## Start here

| Page | The question it answers |
| --- | --- |
| [IDENTITY.md](IDENTITY.md) | What is midad for, and what is it not |
| [PHILOSOPHY.md](PHILOSOPHY.md) | The four rules this project holds itself to, and how to check each one |
| [getting-started.md](getting-started.md) | Install it and run something |
| [tutorial.md](tutorial.md) | A reading list from the first line to a running server |
| [cookbook.md](cookbook.md) | Recipes for the things programs do |

## Reference

| Page | The question it answers |
| --- | --- |
| [LLM-BRIEF.md](LLM-BRIEF.md) | The language in one page, for writing programs |
| [LIMITS.md](LIMITS.md) | What does not work yet, and what the caps are |
| [DIAGNOSTICS.md](DIAGNOSTICS.md) | Every diagnostic code and the machine-readable form |
| [EDITORS.md](EDITORS.md) | The language server: what an editor does with a midad file while you type, and the Neovim and VS Code setup |
| [NATIVE.md](NATIVE.md) | How a native binary is built and what it needs |
| [DATABASE.md](DATABASE.md), [SQLITE.md](SQLITE.md) | The database layer: what exists and the design behind it |
| [DEPENDENCIES.md](DEPENDENCIES.md) | What a dependency is without a registry, what `midad.lock` records, what `vendor --update` does and what `check` refuses |
| [TIME.md](TIME.md) | Time, fixed offsets, and the decision on where zone rules come from |
| [RESOURCES.md](RESOURCES.md) | `resource`, `par` and the gaps around them |
| [FUZZING.md](FUZZING.md) | The fuzz harness: what it generates, what it does not cover, and the defects it has open |

`midad spec` prints the same language surface from the binary, and
`midad explain CODE` prints one diagnostic with its fix.

## What is true today

| Page | The question it answers |
| --- | --- |
| [READINESS.md](READINESS.md) | Could a real project be built on this, need by need |
| [SECURITY.md](SECURITY.md) | What is checked, what is not, and what is refused by name |
| [REVIEW.md](REVIEW.md) | The code review, finding by finding, with what is still open |
| [SCOREBOARD.md](SCOREBOARD.md) | The scoreboard, and `scoreboard-history.json` behind it |
| [READINESS-SCORE.md](READINESS-SCORE.md) | The readiness score: one number for launch, six dimensions, and every measurement behind it |
| [friction-log.md](friction-log.md) | What got in the way while writing real programs |
| [PROGRAMS.md](PROGRAMS.md) | What has been built in midad, and whose it is |
| [APP-GAP-ANALYSIS.md](APP-GAP-ANALYSIS.md) | Could a Facebook-shaped multi-user app be built on this today, capability by capability |
| [AGENTS.md](AGENTS.md) | Where midad stands next to Spring AI Agent, Koog, LangGraph, Mastra and Pydantic AI, and how to measure the one claim that can be a number |
| [POSITION.md](POSITION.md) | The position in one page: a step a model wrote, in a file, that the runtime can refuse to run, and why the agent frameworks cannot |
| [THESIS.md](THESIS.md) | The thesis, the antithesis and what survives: why the criterion moves when a model writes the code, with sources |

## Plans and work in progress

| Page | The question it answers |
| --- | --- |
| [ROADMAP.md](ROADMAP.md) | What is next, in order |
| [PERFORMANCE-PLAN.md](PERFORMANCE-PLAN.md) | The route to faster than Go, milestone by milestone, with numbers |
| [interpreter-plan.md](interpreter-plan.md) | Making the interpreter faster |
| [option-result-design.md](option-result-design.md) | The Option/Result proposal, not implemented |
| [SPRINTS.md](SPRINTS.md) | What each sprint changed and what it measured |

## Running it somewhere

| Page | The question it answers |
| --- | --- |
| [macos.md](macos.md) | Install and run on macOS |
| [vps-deploy.md](vps-deploy.md) | Put a site on a VPS |
| [SEO.md](SEO.md) | How midad.dev is built for search engines and AI answer engines, and how to verify a page is live and correct |
| [architecture.md](architecture.md) | How the pieces fit together |

## Elsewhere

- [../BENCHMARKS.md](../BENCHMARKS.md): every number, with the method and the losses.
- [../EVAL.md](../EVAL.md): the task set, and [LLM-EVAL.md](LLM-EVAL.md) for the
  two runs that were made.
- [../CONTRIBUTING.md](../CONTRIBUTING.md): the gates a change has to pass.
- [RELEASING.md](RELEASING.md): how a version is cut.
- `brief/`: the two briefs the model runs were given.
