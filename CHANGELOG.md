# Changes

midad is pre-1.0 and breaking changes are cheapest now, so they are made
deliberately and written down here rather than smoothed over. Each entry says
what changed and what to do about it.

## Unreleased

### Changed

- **A native build's refusal says each fact once.** `midad build --native-all` used to weld the two layers into one sentence: "the C backend does not cover it (the C backend does not cover this yet: argument 1 of `split` has the wrong type is not supported there), and the Cranelift backend refused it too (unsupported in native subset: call to non-native function json.parse in native subset (in function `midad_cmd_remote`))". Each backend now gives its own reason once, after a colon, and a command is named the way the program names it: "no native build for this program: the C backend does not cover it: argument 1 of `split` has the wrong type; the Cranelift backend refused it too: call to non-native function json.parse in native subset (in function `remote`); `midad run` runs it in the interpreter". A C compiler that fails is reported once, as "the C backend could not build it: cc failed with exit status: 1; kept app.c", where it used to stack two prefixes in front of cc's own words. What to do: nothing; no behaviour changed, and a script that matched the old prefixes on stderr should match the new words. [What changed](https://midad.dev/changelog/a-refusal-says-each-reason-once/)

### Fixed

- **`midad build .` writes the binary beside the project instead of over it.** Building a directory without `-o` handed that directory to the linker as the output file and failed with `cannot open output file .: Is a directory`, which made `midad build . --native-all --backend c` — the command a project's own README gives — impossible to run. The name now comes from `[project] name` in `midad.toml`, or from the entry file's stem when the manifest names no project, and the binary is written inside the directory: `midad build . --native-all` in a project named `ffi` writes `./ffi`. An explicit `-o` still wins, and a file argument behaves exactly as before. What to do: nothing, unless a script relied on the failure.
- **A `let` type annotation was parsed and then ignored.** `let s: string = 1;`
  checked clean, and so did every other annotation in every program: the parser
  read the type, validated that it named a type, and threw it away, so the
  checker never compared it to the initializer. An annotation is now part of the
  declaration, checked against the value it is given, and it is the type the name
  carries afterwards. What to do: an annotation that disagrees with its
  initializer is now `E0230` and the message names both sides. Nothing in this
  repository's own examples, docs or tests changed: they were checked against the
  new rule and none of them disagreed with itself.

### Added
- **A project can build C and C++ sources and link them into the program.** `[native]` in `midad.toml` lists `sources` (a `.c` file is compiled with `cc`, a `.cc`/`.cpp`/`.cxx`/`.c++` file with `c++`), `include`, `libs`, `cflags`, `cxxflags` and `ldflags`, and `midad build --native-all --backend c` compiles them and links the objects into the executable it produces, so an `extern "C" fn` declaration resolves. `midad run` builds the same objects into a shared object and loads it, which is what puts the project's own symbol where the interpreter's lookup finds it. A C++ definition has to be `extern "C"`: one that is not fails at link with the file and line that defines it rather than a linker dump, and a symbol the program declares that nothing defines names the `.md` file that declared it. A machine with no compiler is told which package to install. Objects are cached outside the project, so the interpreted path compiles a source once. See [docs/FFI.md](docs/FFI.md) and [examples/ffi](examples/ffi/). [What changed](https://midad.dev/changelog/ffi-builds-c-and-cpp/)

- **A served program can say how long one request may take.**
  `--request-budget <ms>` on `midad run`, or `request_budget_ms` under `[serve]`
  in `midad.toml` (the flag wins), raises the per-request budget for the whole
  process: the wall clock and the step allowance together, at 25,000 steps per
  millisecond. The default is unchanged at 2000 ms and 50,000,000 steps, and both
  paths get the same pair, so a compiled handler and an interpreted one still
  stop on one rule. Before this, a handler that needed three seconds answered
  `500 {"error":"time budget exhausted"}` and the only way past it was to edit
  the compiler. See [docs/LIMITS.md](docs/LIMITS.md) for why the default is what
  it is.

- **A program calls C.** A `fn` block can take `extern "C" fn add(a: number, b: number): number;`, with `as "mx_add"` when the C symbol differs from the name the program calls. The checker treats the declaration as an ordinary signature and keys the `ffi` grant by the symbol, so `ffi: ["mx_add"]` is what a program needs. What crosses: `number` as a 64-bit `long`, `float` as `double`, `boolean` as a C `int` holding 0 or 1; a `string` in the signature is refused by name (E0306) in both directions, because a midad string is a reference-counted object and there is no conversion yet, and the rule that will govern one (who frees a returned `const char *`) is written in [docs/NATIVE.md](docs/NATIVE.md) before the conversion exists. The interpreter resolves the linked symbol against the process image, the C backend emits the prototype and a direct call, and Cranelift refuses the program by name and says to build with `--backend c`. What to do: nothing until a program declares one; one that declares an `extern "C"` function without listing its symbol under `ffi` is refused.
- **`test` blocks and `midad test`.** A file can carry `test:NAME` blocks next to the code they are about, and `midad test <file.md|dir>` runs every one of them, in the file and in every file it imports, printing one line per test and exiting 1 when one failed. Each test gets a fresh runtime: the `exec` block does not run first, `persist:` is never written, and a `state` a test changes is back to its initial value before the next test starts, so the order the tests are written in cannot change what they prove. Two builtins exist for tests and nowhere else: `assert(condition)` and `assert_eq(got, expected)`, the second naming both sides when it fails; a program that calls either from `exec`, a function, a route or a command is still refused with `unknown function`. What to do: nothing. A file with no `test` block behaves exactly as before, `midad run` never runs one, and no backend compiles one. Not in yet: the checker does not type-check a test body, and there is no setup, teardown, filter or parallel run.
- **`test` blocks and `midad test`.** A file can carry `test:NAME` blocks next to the code they are about, and `midad test <file.md|dir>` runs every one of them, in the file and in every file it imports, printing one line per test and exiting 1 when one failed. Each test gets a fresh runtime: the `exec` block does not run first, `persist:` is never written, and a `state` a test changes is back to its initial value before the next test starts, so the order the tests are written in cannot change what they prove. Two builtins exist for tests and nowhere else: `assert(condition)` and `assert_eq(got, expected)`, the second naming both sides when it fails; a program that calls either from `exec`, a function, a route or a command is still refused with `unknown function`. What to do: nothing. A file with no `test` block behaves exactly as before, `midad run` never runs one, and no backend compiles one. Not in yet: the checker does not type-check a test body, and there is no setup, teardown, filter or parallel run. [What changed](https://midad.dev/changelog/tests-live-next-to-the-code/)
- **A language server, `midad-lsp`, and the first thing it does is diagnose.**
  `crates/midad-lsp` speaks LSP over stdio: on `initialize` it advertises
  full-document sync and UTF-16 positions, on `didOpen` and `didChange` it checks
  the buffer the editor holds and publishes the diagnostics `midad check` reports
  for that file (the code, the range, the severity, the message, and `source:
  "midad"`), and on `didClose` it publishes an empty list so nothing stays on
  screen. It calls the checker as a library, the same three functions the command
  calls, so the two cannot disagree, and it checks the editor's unsaved buffer
  against the imports on disk instead of checking the buffer as a file on its
  own. Nothing else: no completion, hover, code actions or formatting, and the
  checker's `fix` is not published. What to do: `cargo install --path
  crates/midad-lsp`, then [docs/EDITORS.md](docs/EDITORS.md) for the Neovim
  configuration and the VS Code client this repository does not ship yet.
  `midad check` is unchanged, and nothing in `midad-core` moved. [What changed](https://midad.dev/changelog/editor-diagnostics/)

- **`midad vendor` records what it copied in `midad.lock`.** The lockfile at the project root holds one block per dependency: `into` (where the copy lives, relative to the project), `source` (the directory or URL it came from), `version` (`--version` if you gave one, else `git describe --tags --always --dirty` when the source is a git work tree, else the commit for a URL, else `unversioned`), `commit` when the source is a git repository, a `hash` over the file list, and a `file` line with the sha256 of every file. `midad check` now refuses a copy that does not match it: a changed file, a missing file, a `.md` file the lockfile does not list, a directory that is gone, or a lockfile whose `hash` line disagrees with its own `file` lines. That refusal is `E0405`: it prints with the copy's path and the command that repairs it, `check --json` reports `"code": "E0405"` with a `null` position, and it counts in `summary.errors`. A copy that does not land inside a project still gets only `.vendor` and the `W003` warning it always had. What to do: existing projects need nothing; run `midad vendor <src> --into <dir>` once to start recording, and see [docs/DEPENDENCIES.md](docs/DEPENDENCIES.md) for the format. [What changed](https://midad.dev/changelog/vendored-dependencies-are-checked/)
- **`midad vendor --update [DIR] [--version V]`** re-reads a dependency from the source the lockfile records, at the version it records, and copies what is there now: changed files are rewritten, files the source no longer has are deleted from the copy, and a copy edited by hand is put back with the file named in the output. The lockfile is rewritten only when something changed, and `--version` is the only way a version changes. With no directory it refreshes every dependency. When the source's content changed under the same version the command takes the new bytes and says that the version no longer names one content; the `commit` line in the lockfile shows what moved. A URL source (`http://`, `https://`, `ssh://`, `git://`, `file://` or `git@`) is fetched with `git` at the ref `--version` names.
- **`lib/midad-web` can call another service.** `client.get(url)` and
  `client.post(url, body, content_type)` answer a typed `result` where `http_get`
  answers an option: `Ok({"url": ..., "body": ...})`, or
  `Err({"code": ..., "url": ..., "message": ...})` with a code out of
  `empty-url`, `not-http`, `no-answer` and `not-json`. `client.get_json` parses
  the body, `client.post_json` builds one from a map, and the new `answer` module
  reads either answer with `answer.text_at(r, "user.name")` instead of a cast at
  every step. What it cannot do is name a status or a header: the builtin under
  it answers the body of a 2xx and nothing else, so a `404`, a `500` and a host
  that does not answer are the same `no-answer` here, and the page says so.
  What to do: nothing, unless you were writing `if let Some(body) = http_get(...)`
  by hand. A program that imports `client` needs `net: ["*"]`, because the URL is
  an argument and the checker cannot see the host, and a native build refuses
  that grant by name, so such a program runs interpreted. `sh
  lib/midad-web/tests/run.sh` runs its tests against the demo app. [What changed](https://midad.dev/changelog/a-typed-client-for-another-service/)
- **A map of strings builds and runs on every path.** A map literal whose values are strings used to build in the interpreter and under C and be refused by Cranelift; it now builds and runs on all three, and the three print the same text for `get`, `has`, `len`, `keys`, `put` and `del`. `get` answers an `option`, so a key that is not there answers `none` instead of stopping the program, and `put` and `del` answer a new map and leave the one they were given as it was. A local of that type declared with no initial value now starts as a real empty map instead of releasing whatever the empty slot held. What to do: nothing; a program that ran in the interpreter prints the same text in a native build. [What changed](https://midad.dev/changelog/a-map-of-strings-on-every-path/)
- **`abs`, `min`, `max`, `round`, `floor` and `ceil`.** The first three answer a value without its sign, or the smaller or larger of two numbers of one type; the three rounding calls answer an `int`, so `ceil(n / per_page)` is a page count with no second conversion, and `int()` still truncates. An `int` and a `float` in one call are refused rather than widened, and a rounded value that cannot be a whole number is refused in the words `int()` uses. All six run on the interpreter, the C backend and Cranelift and print the same answer. What to do: nothing; call them. [What changed](https://midad.dev/changelog/numbers-without-writing-the-branch/)
- **`ends_with(s, suffix)` and `lines(s)`.** `ends_with` answers the suffix question `starts_with` answers for prefixes, without the length guard the workaround needed. `lines` takes the `\r` off a CRLF line and drops the empty last line a file that ends in a newline produces, and changes nothing else, so a blank line in the middle of a file stays a line. Both run on every backend and are checked by the same type rules as `starts_with` and `split`. What to do: nothing; call them. [What changed](https://midad.dev/changelog/the-other-halves-of-starts-with-and-split/)
- **Typed collections: `list<T>` and `map<K, V>`.** The element type is written
  in the annotation, `at(xs, i)` answers the element type rather than `any`,
  `keys(m)` answers a `list` of the key type, `push` and `set_at` refuse a value
  of the wrong type at the argument, a list literal takes the type its elements
  agree on, and assigning a `list<string>` where a `list<number>` is expected is
  a static error that names both sides. A bare `list` or `map` still means
  `list<any>` / `map<any, any>`, so nothing that compiles today stops compiling.
  `get` keeps answering `any`: it answers an option at runtime and the option
  type carries no payload yet, so the checker has nothing narrower to say about
  its result.

### Fixed

- An `html:NAME` template nests at most 64 levels. Indentation is the nesting and the template compiler recurses once per level, so a template nested deep enough took the process down instead of answering: about 1,644 levels overflowed an 8 MiB stack in the parse stage (407 on 2 MiB, 8,583 in a release build), which is the first thing `midad check` does with the file, and `project::load` reached the same recursion. Past the cap it is a diagnostic naming the line and the cap, the same shape as the expression cap (256) and the block cap (64). Found by the fuzz harness in this release; `crates/midad-core/tests/template_depth.rs` holds a case at the cap and one past it.
- `cargo run --manifest-path fuzz/Cargo.toml -- run --seconds 60` fuzzes the parser, the checker, the formatter, the project loader and the interpreter with generated programs, and reports a panic, a hang or a signal with the smallest input that still reproduces it. The generator is structure-aware: frontmatter, blocks, statements and expressions are built from the grammar, so most cases reach the checker and the interpreter instead of dying in the parser. CI runs 2,000 cases on every pull request inside a thirty-minute job and 8,000 cases nightly, and a case's hang budget grows with its source size up to twenty seconds, so a big healthy program is not reported as a hang. Its first run found one crash, a missing depth cap, which is fixed below, and one checker defect, which is not a crash and is recorded in `docs/FUZZING.md`. The compiled backends are a stage of their own (`--stages parse,check,jit,native`): the same programs go through Cranelift and through the C backend as a real executable, which is run with a budget. A finding there is a signal or a hang from the generated binary; a program a backend refuses is not. An `extern "C"` program that calls a symbol nothing defines must fail at the link step, and Cranelift's refusal of an extern program is excused only when it names the C backend. A tenth of the generated programs are an `extern "C"` family over the types a C signature takes, including the shapes the checker must refuse.


## 0.7.0 - 2026-12-08

Two changes to what a string means, and one new builtin behind them.

### Changed

- **A `{` in a string now starts a value hole.** `"price {p:.2f}"` prints the price with two decimals, `"n {n}"` prints the value the way `str(n)` does, and `{{` / `}}` write a literal brace. That is the whole format language: no width, no padding, no alignment, and `{name:>8}` is refused rather than half-honoured. A hole holds a name, not an expression, so `{a + b}` is `E0100`. What to do: a string that printed a brace on purpose now needs `{{` for each one. The corpus here is migrated: the two inventory examples, `if_let.md`, `json_config.md`, the JSON programs inside the core tests, the `json` bench workload and the LLM reference program. Everything else is unchanged: `"a" + "b"`, `str(x)` and a string with no brace in it print exactly what they printed before. [What changed](https://midad.dev/changelog/a-string-can-carry-a-value/)
- **A hole over an `option` or a `result` is `E0262`, not a warning.** `"v {o}"` with `o = Some(1)` used to print `Some(1)`, and a result printed `None`; both are now a static error with the fix in the message. An explicit `str(o)` keeps the `W011` warning, because a written call can be read at the call site. What to do: bind the text first, `let t = unwrap_or(o, "");`, then `{t}`. [What changed](https://midad.dev/changelog/a-hole-cannot-print-an-option/)

### Added

- **`float.fixed(x, n)`**, the builtin behind `{x:.Nf}`: a fixed number of decimals, 0 to 20, answering a string. It runs on the interpreter, the C backend and Cranelift, and all three print the same text, including the way NaN and the infinities are spelled. Callable directly as well as through a hole.

### Not in this release

- **The macOS arm64 archive is missing.** `midad-aarch64-apple-darwin.tar.gz` is not
  attached to 0.7.0, and the Homebrew formula has no macOS arm block, so Apple-silicon
  machines have no archive and no formula install for this version. Four attempts
  asked GitHub for an Apple-silicon runner and none was assigned: the `macos-latest`
  job was cancelled after about fifteen minutes with no steps run, three times, and
  `macos-14` eleven seconds after it started. Nothing in the source is at fault; the
  other three targets build and pass. `cargo install midad --version 0.7.0` and the
  curl installer work on the three published targets.

## 0.6.0 - 2026-12-07

Two builtins stop losing the reason a write failed, and the checker stops letting a result be thrown away.

### Changed

- **`write_file` and `fs.write` answer a `result`, not a boolean.** They answered `true` or `false`, so a permission problem, a full disk, a read-only mount and the 16 MiB cap all arrived as `false` and the reason was gone. They now answer `Ok(bytes written)` or `Err(the OS message: path)`, the shape the read path already had with options, and a compiled program gets the same message as the interpreter: `midad_rt_write_file` builds the same result block instead of 1/0. What to do: wrap the call in `is_ok(...)` where you only need the answer, or read the message with `if let Err(e) = ...`. The grant refusal is unchanged: a write outside the grant still stops the program with a named error, because that is a decision about authority, not about error plumbing.

### Added

- **`E0244`, an unused result is a static error**, with a fix-it naming `is_ok(...)` and `if let Err(e) = ...`. A `result` used where a boolean is wanted already failed as `E0230` and now carries the same fix-it. The rule landed before the two signatures changed, so the change could not pass silently.

## 0.5.1 - 2026-12-07

0.5.0 shipped with `serde_json` 1.0.154, which has two open advisories. This release moves to 1.0.157 and changes nothing else.

### Changed

- **`serde_json` 1.0.154 to 1.0.157**, which closes RUSTSEC-2026-0649 and RUSTSEC-2026-0650 ("Deserializing RawValue from Map skips JSON validation"). The crate reaches the tree through `midad-rt`, which links into emitted code, and through the CLI. No language, checker, runtime or backend behaviour changes: the upgrade is the whole diff outside the version numbers, and every gate runs again on it. The audit job on this commit is the proof that both IDs are gone; it was red on 0.5.0 with exactly these two.

## 0.5.0 - 2026-12-07

The release that makes the checker say what to write. Most of it is messages: a warning that could not fire, a permission error that sent you looking for a grant you already had, a fence tag with one wrong character that turned code into prose, and `explain` printing a dash where the fix belongs. The frontmatter parser is new, because the old one is deprecated and carries an unpatched advisory.

### Changed

- **The frontmatter is read by a new parser, because the old one is deprecated.**
  `serde_yaml` is unmaintained and reaches `unsafe-libyaml`, which
  RUSTSEC-2024-0449 flags for every version with no patched release; the
  advisory names the forks too. The reader is now a small one over `saphyr`'s
  parser events, and `cargo tree -i unsafe-libyaml` finds nothing in the tree,
  which is the proof the dependency is gone. `cargo audit` is not a gate yet: the
  job is allowed to fail and is failing, so it proves nothing either way. What you
  notice is a better sentence when the
  frontmatter is wrong: a duplicate key says which lines, a wrong type says
  which field must be a string, and a missing one says `` `module` is required ``.
  Spans are unchanged, so the error still lands on the line it did before.
- **`W002` fires for a file named on its own, and `W007` no longer does.**
  `midad run tests/t.md` used to take the file's own directory as the project
  root, so `../lib/f.md` was reported as an import that leaves the project
  (`W002`), and a file with no `midad.toml` above it got the layout warning
  (`W007`) instead, because the root it compared against was empty. The root is
  now the nearest directory at or above the file that holds `midad.toml`, so a
  file inside a project imports its own project's files with no warning, and an
  import that really climbs out of a directory with no manifest above it is
  `W002`, which is the accurate code. What to do: nothing, unless you were
  matching on `W007` for an import that climbs out; that case is `W002`.
- **The Cranelift refusal for a map of strings says what it means.** It read
  "native map literals only hold string keys and number values for now"; it now
  says a compiled program cannot hold a map of strings yet, though the
  interpreter can, and names `midad run`. The gap itself is unchanged and is
  listed in [docs/LIMITS.md](https://github.com/midadlang/midad/blob/main/docs/LIMITS.md).

### Added

- **`W011`**: `str` of an `option` or a `result` warns that it prints the value
  itself, so a page shows `Some(12)` or `None`. The output does not change;
  `unwrap_or(o, "")` is the text you probably meant.

- **`W010`**: a fence tag that is a typo of a block tag is named instead of
  quietly turning the block into prose. `fnx`, `fn:x` and a bare `route` are
  prose and `W010` says which tag was probably meant, because one wrong
  character used to drop a function from the program and leave only
  `E0222: no entry point` behind. A fence tagged with a real documentation
  language (`sh`, `json`, `html`, `python`, `output`, ...) stays quiet.
- **Cranelift builds four more builtins**: `crypto.sha256`,
  `crypto.hmac_sha256`, `del`, and an `Err` with no message. 39 of the 74
  builtins build on Cranelift now, up from 35. Each is checked the way the
  interpreter is: the published SHA-256 vectors and RFC 4231's second HMAC
  vector run through the interpreter, the C backend and Cranelift, and a
  disagreement on any path fails the build.
### Fixed

- An element read with `at` on the left of `+` builds on the C backend.
  `at(xs, 0) + "v"` printed `av` under `midad run` and failed with `--backend
  c`: the emitter called the expression a boxed `MxVal` while the code it had
  already generated for `+` was a `MxStr *`, so `mx_rv` was handed the wrong
  type and `cc` stopped on a generated line that names nothing in the source.
  A dynamic value now takes the type of the other operand, which is what the
  lowering was doing all along. Nothing to do; wrapping the element in
  `str(...)` still works.

- A `before` block can call an imported module function. It was `E0242: unknown
  function` there and fine in a route body and in a function body, because the
  pass that resolves `module.fn` names never walked `before` blocks.
- `http_get`/`http_post` accept a URL built from a granted prefix:
  `"https://api.example.test/" + path` checks clean when that host is granted,
  because the runtime checks the URL it actually requests against the same
  grant. The prefix has to end after the host, since `"https://h:1" +
  "@evil.test"` is a different host.
- `static:` serves `.webmanifest` as `application/manifest+json`, so a web app
  can be installed. `.map`, `.xml` and `.csv` got types too; they were
  `application/octet-stream` and are `application/json`, `application/xml` and
  `text/csv`.
- A function of your own whose name is a builtin's shadows it, and the type
  error now says so: "`x.has` here is your own function, and its name shadows
  the builtin `has(...)`".
- `none` gets a message of its own: "`none` is not a value", with `is_none(x)`
  and `None` in the help. It used to read as an unknown variable, which sent
  people looking for a missing import.
- A `{{ ... }}` hole inside an attribute value parses when the expression holds
  a string literal, e.g. `div(data-id="{{ get(p, "id") }}")`. It was reported as
  an unclosed `{{`.
- `midad build --native FN` compiles the functions `FN` can reach instead of
  every function in every imported module, so a helper outside the native
  subset no longer fails a build that never calls it. A refusal now names the
  function it came from.
- `write_file` into a directory that does not exist names the directory instead
  of a missing `fs_write` permission. The grant check resolves the part of a
  path that exists, so a target whose parent is absent could not resolve and the
  refusal blamed the grant, which sent the reader looking for a permission that
  was in the frontmatter all along. The check itself is untouched: a path
  outside the grant is still a permission refusal, and a symlink at a granted
  path is refused as it was.
- A path outside the grant keeps its permission refusal even when its directory
  is missing. The first cut of the message above chose the words from the
  filesystem alone, so a program granted one file that read `/etc/hostname` was
  told a directory did not exist, which both misleads the reader and answers a
  question the program was never granted. The text-level grant is asked first
  now. The compiled paths keep the message they had: a directory grant does not
  build for them and an exact grant is compared as text, so they cannot reach
  this refusal at all.
- `midad explain` prints a fix for every code. 46 of the 91 rows carried a dash
  in the fix column and printed `fix: -`; each states what to do now, in
  `E0001`'s voice, and two rows (`E0100`, `E0311`) had no message either. Two
  tests hold it: one rejects a placeholder anywhere in the table, and one runs
  the binary for all 91 codes and asserts the printed fix is the table's.

## 0.4.0 - 2026-12-07

A form with a photo in it can be a midad route now. `upload` is the second
builtin that reaches outside the program's own memory, and the first that takes
bytes in rather than sending them out.

- `multipart/form-data` is parsed by the server. A text field lands in the body
  map exactly as a urlencoded form's field does, so a route that already reads
  `get(body, "caption")` keeps working. A file part lands as its own map:
  `{filename, content_type, size, part}`, where `part` is a handle.
- `upload(part, path)` writes that part's bytes to a path the program names. The
  bytes never become a string: the language's only byte carrier is UTF-8 text,
  and a JPEG is not. The write goes through the same `fs_write` check `fs.write`
  gets, so the grant is the whole story about where an upload can land, and a
  refused write says which grant is missing.
- A handle is live only inside the request that carried it. The server allocates
  an epoch per request and drops it the moment the response exists, and taking a
  part removes it, so a handle a client keeps and sends again names nothing
  rather than the next request's bytes.
- The caps are the body's and the file's: a body over 1 MiB is a 413 before a
  program sees it, and `upload` refuses a part over 16 MiB, the ceiling
  `write_file` has. A body whose delimiter disagrees with the boundary in its
  header is a 400 and writes nothing.
- The C backend and Cranelift refuse `upload` by name, as they refuse the other
  builtins that need the interpreter's capability checks. The measured row and
  the counts are in `docs/BUILTIN-SUPPORT.md` (74 builtins).
- `examples/signin` takes a photo at `POST /photos` and serves it back from
  `public/`, and its page is the curl sequence that proves each route.
- The checker now reads a builtin's target argument by position rather than
  always reading the first one: `upload(part, path)` names its path second, and
  reading the handle as a path made every literal target look computed.
  `crates/midad-cli/tests/upload_grants.rs` holds `upload` and `fs.write` to the
  same answers for a literal path, a computed path, a directory grant and the
  wildcard.
- CI has a `test-release` job: the whole suite in the release profile on every
  push, so a machine that cannot build it locally is no longer the last word.
  Locally, the release-profile cells are attempted once and a run that cannot
  finish them says so in one line.

## 0.3.0 - 2026-12-07

`http_post` is the first new builtin since 0.2.0 that reaches the network with
something to say, and it is the one a signup or a password reset needed.

- `http_post(url, body, content_type)` answers the body of a 2xx answer as text,
  or `None`. It takes the same `net` grant as `http_get`, goes through the same
  in-process client, and is checked and pinned the same way, so the address that
  was validated is the address connected to.
- A POST is never redirected. A redirect answers a POST without having taken its
  body, and following it would send the body a second time to a host the program
  never named, so a 3xx answers `None` and the program decides. `http_get` still
  follows up to three hops.
- The interpreter runs it and Cranelift builds it through `midad_rt_http_post`;
  the C backend refuses it by name, exactly as it refuses `http_get`, and
  `docs/BUILTIN-SUPPORT.md` carries the measured row and the counts it
  summarises (73 builtins, Cranelift 35).
- The CLI's release-profile test binary cannot finish inside the sandbox's 120 s
  command cap, so that one cell of the release checklist was not run: the CLI
  carries no `http_post` code, the four crates that do pass their release tests,
  and CI runs the CLI tests in debug on the pushed commit.

## 0.2.8 - 2026-12-07

A build that said it was falling back and then failed, and a documentation set
that described 29 of the 72 builtins. Both are fixed; nothing in the language
changed.

- `midad build --native-all` printed "using the Cranelift backend" before trying
  it, so a program neither backend covers was told it was falling back and then
  failed with "unsupported in native subset". The attempt comes first now: if
  Cranelift builds it the build says so and `--json` carries the C refusal as a
  warning; if Cranelift refuses too, the error names both refusals and points at
  `midad run`. `--backend c` says "does not cover this program" rather than
  "failed" when the construct is outside the C subset.
- `docs/LLM-BRIEF.md` lists all 72 builtins with the signature from `midad spec
  --json` and the one-line behaviour from the reference page. It listed 29, so a
  model writing midad had no way to know `time.parse`, `json.parse`, `int.parse`,
  `http_get`, `read_file` or `sort` exist.
- Three handbook chapters: strings, time, and hashing/hex/randomness. Every
  example is run by the site build and its output compared.
- The site has not deployed since 0.2.2: `site/landing.html` still carried the
  old version badge, and four release-note links resolved one directory short.
  The badge, the footer, the download line and the links are fixed, so the pages
  workflow is green again.
- `docs/RELEASING.md` names every place the version is written instead of saying
  "every place it appears", and `docs_claims.rs` fails when the landing badge,
  the formula version or the README status line disagree with `Cargo.toml`.
- Three claims that had stopped being true are gone from `docs/READINESS.md` and
  `docs/ROADMAP.md`, with STALE guards so they cannot come back: `random.bytes(n)`
  was named beside builtins that ship (`random.hex(n)` is the one that exists),
  cookie/session helpers and password hashing were listed as unbuilt after
  `lib/midad-web` shipped them, and the roadmap claimed there was no stdlib
  table while `docs/BUILTIN-SUPPORT.md` was one.

## 0.2.7 - 2026-12-07

Every release archive now carries `libmidad_rt.a`, the runtime archive a
whole-program Cranelift build links against, and the Homebrew formula installs
it beside the binary. Before this, `midad build --native-all --backend cranelift`
failed on any machine that did not have a midad build tree.

- The release workflow builds the archive for each of the four targets and puts
  it in the tarball next to `midad`. It also proves the pairing in the same job:
  it copies both files into an empty directory and compiles and runs a
  whole-program binary there, which is the arrangement a stranger gets after
  extracting the tarball.
- The formula installs `midad` and `libmidad_rt.a` into `libexec` and symlinks
  the command from `bin`, so the archive sits beside the binary that searches for
  it. Its `test` block now compiles a whole-program Cranelift binary, which fails
  if the archive is missing.
- Route handlers and the C backend's whole-program build never needed the
  archive, so nothing about them changes.

The search order is unchanged: `MIDAD_RT_A`, then next to the running binary,
then the build tree the binary was compiled in. That last candidate is a
`/home/runner/...` path baked in at compile time, which is why the error message
used to name a directory on a CI machine; it still does, but the archive is now
found before it is reached.

## 0.2.6 - 2026-12-07

`native-handlers` is genuinely optional now, so `--no-default-features` is a
configuration that compiles and passes rather than one that does not build.
Nothing changes for a default build.

- `mod progress;` is behind the feature. A build without it reaches a no-op
  `clear_now` and a `Progress` that never draws, so the call sites read the same
  in both configurations and nothing that cannot be used is compiled in.
- The route-handler load sits inside `#[cfg(all(feature = "native-handlers",
  unix))]`. Without the feature, or off Unix, that load is empty and every route
  answers with the interpreter; `--native-handlers` still fails by name, because
  a caller who asks for it meant it.
- Before this, `cargo check -p midad --no-default-features` stopped with two
  errors in `main.rs`: `cannot find module or crate native_routes` at the load,
  and `cannot find value progress` at the line after it.

`cargo test --workspace --no-default-features` and the matching clippy run are
part of the release gates now, and [docs/RELEASING.md](https://github.com/midadlang/midad/blob/main/docs/RELEASING.md) says
what each gate covers.

## 0.2.5 - 2026-12-07

The Cranelift whole-program build now frees what a loop body allocates. 0.2.4
measured the leak and named it; this release fixes it. There were two
independent bugs, and fixing either alone left the program growing:

- **A block exit jumped past the release of what the block had built.** The
  generated code released its locals at a `return` and where a function fell off
  its end, but not at a loop body's back edge, the end of an `if` arm, a `break`
  or a `continue`. `decref_introduced` releases what the block added and nothing
  else, and is called at all five of those exits.
- **The runtime's builders handed back a reference and the code kept both.**
  `list_push`, `list_set` and `map_put` borrow their container and return a
  reference the caller owns. All five call sites took the new reference and kept
  the old one, so a container ended every iteration one reference short of free,
  whatever it held. `emit_builder_call` states the convention in one place and
  releases the borrow, so no call site repeats the two steps.

Measured, peak resident set:

- the allocating loop in `bench/memory/loop.md`, 200,000,000 iterations: 31.9 s,
  2032 kB to 2032 kB, seven samples. On 0.2.4 the same program leaked 672 bytes
  an iteration and the kernel killed it at about 2.8 million iterations on a
  2 GB machine.
- the three constructs at 2,000,000 and 10,000,000 iterations: map 1940 to 1880
  kB, list 1904 to 1872 kB, string 2072 to 2056 kB. The differences are the
  sampling floor, not shrinkage.

`crates/midad-cli/tests/memory_loop.rs` builds each of the three with
`--backend cranelift` at two iteration counts and fails at one byte an iteration
or more, so this is caught by `cargo test` rather than by a long run.

[docs/MEMORY.md](https://github.com/midadlang/midad/blob/main/docs/MEMORY.md) and the memory section of
[docs/LIMITS.md](https://github.com/midadlang/midad/blob/main/docs/LIMITS.md) now say what is true, and keep the 0.2.4
measurements as the record of what was wrong. There is no API change and
nothing to do to upgrade.

## 0.2.4 - 2026-12-07

Memory, measured rather than asserted, at [docs/MEMORY.md](https://github.com/midadlang/midad/blob/main/docs/MEMORY.md). The
page answers one question - does a native build give memory back - for each of
the four paths that can run a program, with the command that produced every
number and the harness in `bench/memory/`.

What it found, in its own words:

- The C backend frees everything it allocates. A whole program that made three
  billion objects in one `exec` loop held none of them at exit, and its resident
  set did not move across ninety-two seconds.
- The Cranelift whole-program backend frees nothing it allocates inside a loop
  body: 672 bytes an iteration, doubling with the iteration count until the
  kernel kills the process at about 2.8 million iterations on a 2 GB machine.
  This is a bug with a named cause and a named fix, not a design choice; it is
  not fixed in this release. Where the release is missing is in the page.
- A compiled route handler reclaims a call's objects for the next call and keeps
  its high-water mark: one request that builds tens of megabytes leaves the
  process 70 MB heavier for as long as it runs.
- The interpreter is flat over a hundred million iterations.

No behaviour changed in this release. `bench/memory/run.sh` reproduces every row.

## 0.2.3 - 2026-12-06

The project lives at `github.com/midadlang/midad`. The repository moved from the
`mdexec` organisation, the tap moved with it, and the install line is now
`brew install midadlang/tap/midad`. Old `mdexec` URLs redirect, so existing
clones and links keep working; the Cargo `repository` field, the badges, the
workflows and the site's GitHub links all point at the new owner.

The playground: the interpreter builds for WebAssembly and runs a program in the
browser, on the site at `/docs/playground/`. Nothing about the language changed
for it - the module is built from the same `midad-core`, and a build with no
operating system under it refuses `db.open`, a `native:` library and `http_get`
by name instead of dropping them.

Two behaviour changes in the sandbox behind that page, which is also what the
`eval_source` builtin runs. `midad run` is untouched: it does not go through the
sandbox.

- A structural warning no longer refuses the program: the sandbox runs it and
  reports the warning, which is what `midad run` has always done. Before, one
  warning and the snippet did not run at all.
- A program with `imports:` is refused. Before, the import was silently missing
  and the program ran as if it had not asked for it, which is a wrong answer
  that looks like a right one.

Documentation: a readiness score for the language, at
`docs/READINESS-SCORE.md` and on the site under Status. One number out of 100
across six dimensions with fixed weights (install and run 15, documentation 15,
tests and CI 15, the language surface 20, tooling 15, ecosystem 20), each built
from checks that print what they measured and the file they measured it in.
`bench/readiness.py` regenerates it, `--check` fails when the committed page and
the generator disagree, and a CI step runs that check, so the number cannot
drift away from the tree. External counts (stars, downloads, dependents) live in
`docs/readiness-external.json` with the URL each came from and the date it was
read; `--online` refreshes them. Nothing about the language changed.

Documentation: the docs index said "midad is version 0.1". 0.1 is the language
version a program declares in its frontmatter, not the release; the index now
states the release version, substituted from the workspace `Cargo.toml` at build
time as the install page does, and says what 0.1 means.

Fix: `bench/score.py` wrote a scoreboard it could not date on a shallow
clone. On a `git clone --depth 1` the write path put " (no history: shallow
clone)" where each measurement's date goes, wrote the page and exited 0, so a
checkout that cannot know when a number was measured produced a page that looked
generated. It now refuses before rendering or writing, for the write path and for
`--check`, and says to run `git fetch --unshallow`. Nothing about the language
changed; a contributor on a shallow clone sees why the scoreboard check cannot
run instead of a page with a non-date in it.

Benchmarks: every table in `BENCHMARKS.md` now says whether a script in the tree
produces it. 21 of the 37 have one (`bench/suite.py`, `bench/resources.py`, or
`crates/midad-native/examples/abi_handler.rs`); the other 16 carry a line saying
they are a one-off measurement on a one-vCPU sandbox, with the date the section's
history gives them. The `par` table became reproducible: the two programs it was
missing are now `bench/workloads/heavy_bound.md` and `heavy_fn.md`, and re-running
it puts `par` at 13% over the serial loop at one thread where the 3 December run
recorded 33%. The route-handler row says which request construction each line
measured (map literal 0.82 us, field by field 2.23 us on this box), because the
old single row described one and measured the other.

Fix: `midad run --listen 127.0.0.1:0` now prints the port it bound instead of
printing `0`. The port the operating system chose is what a client can reach, and
the line is how a caller that asked for 0 finds the server. Nothing about the
language changed.

## 0.2.2 - 2026-12-06

Security: a directory grant let a symlink write out of it, and 0.2.0 and 0.2.1
shipped that. `fs_write: ["data/"]` and `db: ["data/"]` decided a target that
did not exist yet by resolving its parent and keeping its own name, so a symlink
standing at that name stayed inside the grant as text: `write_file` through
`data/link.txt`, or `db.open` on `data/link.db`, created the file the link
pointed at, outside the directory the grant named. A link whose target already
existed was refused, which is why the ordinary case looked right. Both now refuse
a symlink at the target's final name the same way an exact grant does, a read of
that shape is refused instead of answering `None`, and the middle-of-the-path and
symlinked-parent shapes are covered by tests rather than by argument. Native
builds were never exposed: they refuse a directory grant by name. If you run
0.2.0 or 0.2.1, the grant did not hold; upgrade.

The same rule now covers `persist:`. The state file is loaded at startup and
rewritten after every run, and neither path was decided as a slot: a symlink
standing at the persisted name made the program load its state from any file it
could read, and `persist()` wrote `<path>.tmp`, a name no grant covers, so a
symlink standing there carried the write outside the grant. Both are refused now,
with the same messages the file grants use. 0.2.0 and 0.2.1 have this too.

A route answered by a compiled handler had no budget, and 0.2.0 and 0.2.1
shipped that. A named handler runs as native code, and the 50M steps and 2 second
deadline that bound an interpreted request never reached it: one request to a
handler whose loop does not end ran forever, held the runtime every other request
waits for, and kept a core busy while the server answered nothing. The compiled
path now spends the same steps from the same two numbers the server sets for the
interpreter, one per loop iteration, checked every 1024 iterations, and the
request answers `500` with the budget error an interpreted loop gives while the
server goes on serving. It does not bound a handler that is blocked inside an
external call, and `docs/LIMITS.md` says so where the budget is described. If you
serve a named handler on 0.2.0 or 0.2.1, one request could stop your server;
upgrade.

`midad run` prints the warnings `midad check` prints. The project lints ran only
in `check`, so a program whose import left the project root (W007) ran with no
word about it: the file that executed was not the file a reader of the project
sees, and the one signal was a warning the run command left out. Warnings still
do not stop a program, and `--json` carries them in the same report.

Summary: Relative paths resolve against the directory of the `.md` file instead of the working directory, a route that calls a slow host no longer stalls the server, and an expression too deep to walk is a diagnostic instead of a crash.

An access grant must not change meaning depending on where the process was
started, and it did: `fs_read: ["data/**"]` and `read_file("data/ok.txt")` both
resolved against the working directory, so the same program started from a
parent directory, from a service manager or from a `--watch` run read a
different `data/` than the one next to it. Relative grants and relative paths
in `fs.read`, `fs.write`, `db.open` and `persist:` now resolve against the
directory of the `.md` file, which is what `imports:` already did. Absolute
paths are used exactly as written. A native build refuses a relative grant by
name: its runtime compares the paths as written and cannot anchor them, so it
asks for the absolute path instead of compiling a check that would mean
something else.

Nothing changes for a program that already used absolute paths.

A route that calls out no longer holds the server. `http_get` blocks, and the
per-request deadline was checked between interpreter steps, which never happens
inside a call: one slow host held the request's interpreter slot for the
client's own 30 s timeout, and a route that called back into the same server
never returned at all. The call now waits no longer than the request budget
(2 s by default), so the slot comes back and every other request is answered.

A long flat expression is refused before anything walks it. `1 + 1 + ...` a
hundred thousand terms long never nests, so the parser's nesting cap never saw
it, and 0.2.1's line about a flat expression "checking" was not true: `midad
check` overflowed its stack and exited 134. The tree depth is the number that is
bounded now, one level per operator, in the parser where the tree is still being
built, so the file is an `E0100` diagnostic and the tree that has to be dropped
on that path stays shallow. A chain inside the limit is unaffected.

## 0.2.1 - 2026-12-06

Summary: Four ways a program could reach past its `permissions:` block are closed, and a runaway recursion now stops at a limit the stack can hold instead of taking the server down.

Security fixes. Most of these are a way a program got something its
`permissions:` block did not name, and two are a program or one request taking
the process down; 0.2.0 is public and carries all of them, so this release
exists before any other work.

- `static:` is a filesystem read, so it needs an `fs_read` grant that covers the
  directory it serves, or `*` (E0305). `static: "/"` with only a `listen` grant
  served the whole machine and `midad check` said ok. **What to do:** add
  `fs_read: ["<the directory>/"]` to the program's frontmatter.
- A `db` grant is a file grant, decided on real paths like `fs_read`, and the
  connection refuses `ATTACH` and `DETACH`. Before this, one line of SQL created
  and wrote a database at any path the process could reach, and a symlink at the
  granted path was opened as its target.
- A native build enforces its grants at run time: a symlink standing at a
  granted path is refused, and so is a granted directory that is a symlink. A
  compiled binary used to follow both, while the interpreter refused them.
- A symlink at a granted path whose target does not exist yet is refused too,
  for `fs_write` as well as for reads: resolving the target failed, and the
  fallback then compared the link against itself.
- Recursion stops at a depth the stack can hold. The depth limit was 10,000
  against a stack that holds a few hundred debug frames, so it could never
  fire: a self-recursive program died with "has overflowed its stack" and exit
  134, and one request to a route that recursed took the whole server with it.
  The limit and the stack are one number now, the refusal names the limit and
  the flag that raises it, and a server sizes each worker's stack the same way,
  so a recursive handler answers with a diagnostic and the process keeps
  serving. Compiled handlers are not covered yet: their recursion runs on the C
  stack with no counter. A long flat expression no longer overflows the
  checker's stack either; it checks.
- docs/SCOREBOARD.md is recounted from the repository: 91 error codes (89
  asserted), 561 tests, and a total of 86/100 rather than the stale 84.

`midad-bench` is not published with this release or any later one; it stays a
development harness. See docs/RELEASING.md.

## 0.2.0 - 2026-12-06

Summary: A runaway program now stops on a time and step budget, `push`, `set_at` and `sort` change their first argument and answer nothing, and `null` is a value of its own again.

- `midad new` writes a project `midad check .` accepts again. `routes/health.md`
  holds handlers and mounts nothing, which the layout rule refused with E0403
  even though mounting from the entry is the only form that serves (a route
  block in an imported file is E0316). E0403 now fires only when a `routes/`
  file mounts no route *and* no route in the program names one of its handlers.
  `crates/midad-cli/tests/new_project.rs` runs `midad new` and then
  `midad check` through the real binary, which is the path that had drifted.
- `null` is a value of its own again, not an alias for the empty option.
  `type_of(null)` is `null`, `print(null)` is `null`, `is_null(null)` is true,
  `is_none(null)` is a runtime refusal, JSON `null` parses to it and round-trips
  as `null`. The empty option is `None` and only `None`. The C backend compiles
  the literal; Cranelift refuses it by name for now. Before this, `null` and
  `None` were the same value, `type_of` said `option`, and `is_null` was false
  for both, so `is_null` on a JSON null answered the opposite of its name.
- `midad ast` no longer panics when its output meets a closed pipe
  (`midad ast big.md | head`). The dump goes through the same lossy writer as
  the other commands instead of `println!`, which panics on EPIPE.
- `midad run` has a limit now. A program that does not serve stops after 120
  seconds or 10 billion steps, whichever comes first, and the refusal names the
  limit and the way past it: `R0001: time budget exhausted: this run stops
  after 120 second(s); pass --no-limit to let it run as long as it needs`.
  Before this, fuel was `u64::MAX` and there was no deadline, so a runaway
  `while` loop pinned a core until someone killed it, while an HTTP request on
  the same program was bounded. A program that serves (routes, or a granted
  `listen` address) is exempt, because it is meant to keep running, and a
  request keeps its own 50M-step and 2-second budget. Every bench and eval
  invocation passes `--no-limit`, so no published number changed meaning.
  Tests: `crates/midad-cli/tests/run_budget.rs`; `docs/LIMITS.md` says the same
  thing.
- `midad spec` describes the language the code has. `respond` printed two
  parameters where the runtime takes three, and the header printed "midad 0.1"
  while `midad --version` printed 0.2.0, because it was a literal. It now prints
  the binary version and names the frontmatter key separately as
  `language_version`, in both the JSON object and the text header. `put` and
  `del` are marked `"mutates": true`, which they are. Tests:
  `crates/midad-cli/tests/spec.rs`.

- **Breaking (0.2.0): the mutation rule.** `push`, `set_at`, `sort` and
  `remove_at` now always change their first argument and no longer answer a new
  container. `push(l, v)`, `set_at(l, i, v)` and `sort(l)` answer nothing, so
  using their result is a compile error with its own code, `E0260`;
  `remove_at(l, i)` answers the element it removed and shortens `l`.

      // 0.1.x
      xs = push(xs, 1);   // xs becomes a longer list
      push(xs, 1);        // silent no-op: the answer was discarded

      // 0.2.0
      push(xs, 1);        // xs is one longer
      xs = push(xs, 1);   // E0260: push answers nothing

  The old form made a bare `push(l, 1);` a silent no-op, which is the worst
  kind of failure to find. `midad spec --json` marks all four with
  `"mutates": true`. Every program in `eval/`, the examples, the benchmarks and
  the docs was migrated; a 0.1.x program with `xs = push(xs, v)` needs the
  assignment dropped and the statement kept. Both native backends implement it:
  the C backend grows the list in place and answers unit, Cranelift lowers the
  statement as the assignment it now means.

- The C backend compiles a typed local that takes a map value. `let s = 0;`
  is a C `long`, and `s = get(m, k)` assigned a boxed value into it without
  unboxing, so `cc` refused the whole program ("incompatible type for argument
  1 of 'mx_rel_v'"). A group-by over a map could not be compiled at all; it now
  unboxes into the local's declared type, and a typed `return` does the same.
  Two tests in `crates/midad-native/tests/c_backend.rs` compare the compiled
  output with the interpreter.
- The benchmark suite has a `db` workload: a group-by over 200,000 generated
  records with two aggregates and an ordered report, the CPU side of a query.
  Measured here, medians of three: interpreter 269 ms, Cranelift 22 ms, C
  backend 13 ms, Rust 14 ms, Go 10 ms, Node 37 ms. midad loses to Go on this
  shape and the table in BENCHMARKS.md says so.
- The benchmark suite can measure a server. `bench/workloads/routes.*` answers
  `GET /k/:id` in midad, Go and Node, and `bench/suite.py` starts each one,
  sends 2,000 requests over one keep-alive connection and times them, comparing
  the last response body the way it compares printed output. Measured here,
  medians of three: midad compiled handlers 118.3 ms, interpreter 123.5 ms, Go
  120.9 ms, Node 299.2 ms. Rust and the C backend are `n/a`: neither has an HTTP
  server to measure, and a hand-rolled socket would be a different workload.
- The benchmark suite has a Rust column. `bench/rust` is one binary with a
  workload per argument (loops, fib, strcat, splitjoin, lists, maps), built with
  `cargo build --release` and run by `bench/suite.py` next to Go and Node; a
  workload without a Rust implementation prints `n/a` rather than a number for
  different work. Every row still compares the printed output of all
  implementations, so a fast-but-wrong result fails the suite. Measured here,
  one run each: loops Rust 1 ms, C backend 8 ms, Go 6 ms, Cranelift 14 ms,
  interpreter 357 ms.
- The line a server prints when it falls back to the interpreter no longer
  begins with `--native-handlers:`, a prefix from when the flag was opt-in. It
  reads `midad: route handlers stay interpreted: ... run cc: No such file or
  directory`, which is what happened; the flag prefix is kept only when the
  caller asked for the flag and it could not be honoured.

- A program that serves compiles its route handlers by default. The
  `native-handlers` feature is now on by default, and `midad run --listen` uses
  it without being asked: the flag was opt-in while the backend was new, and a
  server that quietly ran the interpreter was the slow path nobody chose. A
  machine with no C compiler, or a handler the C backend refuses by name, falls
  back to the interpreter with one line on stderr instead of failing to serve;
  `--no-native-handlers` asks for the interpreter, and `--native-handlers` still
  fails loudly if it cannot be honoured. Test:
  `the_default_serving_path_compiles_the_handlers` in
  `crates/midad-cli/tests/native_handlers.rs`, which checks that the handlers
  library is mapped into the default server and that a request goes through it.

- The benchmark suite can be recorded, and CI runs it. `bench/suite.py` takes
  `--json PATH` (per workload and per implementation: median, fastest, slowest,
  and the spread between them), `--reps N` and `--only NAME`, and prints the
  spread next to Go and Node on every line. `.github/workflows/bench.yml` runs it
  nightly on a shared runner and keeps the record as an artifact with a summary;
  it does not gate on the numbers, because a shared runner cannot reproduce the
  one-vCPU session in `BENCHMARKS.md`. The eval harness now runs on every push:
  `eval/run.py --refs` for the reference solutions in both languages, and
  `eval/coverage_cranelift.py` for both backends, with the coverage table written
  into the run summary.

- One `http_get`, in `midad-net`, and no `curl` in a compiled program. The client
  (in-process, `ureq` with rustls) moved out of the interpreter into the same
  crate as the address rules, so the interpreter and a compiled binary now run the
  same request code: same 16 MiB body cap, same 30 s timeout, same refusal for a
  non-public address, same pin through the resolver. `midad-core` no longer
  depends on `ureq` itself, and `midad-rt` no longer shells out to `curl`, so a
  compiled program that calls `http_get` needs nothing installed on the host. It
  still does not follow a redirect, because a native build has no permission table
  to re-check a hop against. Cost, measured on one stripped static binary: a
  program that never calls `http_get` is 900,472 bytes, the same program with one
  call is 5,071,056 bytes, so the client is about 4.2 MB and only a program that
  fetches pays it.

- One copy of the address rules, in a new crate. `crates/midad-net` holds the
  decision about where `http_get` may connect: the private-address test, the URL
  split, the interpreter's `net` exception, and the pin for the address that was
  checked. The interpreter asks it with the program's grants, and the runtime
  inside a compiled binary asks it with no grant list at all, so the SSRF guard
  is the same code on both paths instead of two copies that had already drifted.
  A native `http_get` now also pins the checked address with `curl --resolve`, so
  a second DNS answer cannot swap it between the check and the connection.
  `midad-core::netguard` is a re-export, and `midad-net` has its own tests.

- The documentation now matches the code in the eight places where it did not,
  and a test keeps it that way. `README.md` says how a `native-handlers` build
  serves routes instead of calling HTTP interpreter-only, and lists `db` and `ai`
  with the other permissions; `docs/READINESS.md` records `db.*` on the C path,
  one interpreter for a `state:` program, and `MIDAD_REQUEST_LOG`; `docs/SECURITY.md`
  says the audit job runs but cannot fail the build; `EVAL.md` points at the two
  runs that were made; `docs/REVIEW.md` has the current `serve.rs` size and marks
  M1, M4 and M5 resolved. `crates/midad-cli/tests/docs_claims.rs` checks the
  permission list against `Permissions` in `ast.rs`, refuses the stale sentences
  by name, and fails on a relative link that goes nowhere. New: `CONTRIBUTING.md`,
  `docs/RELEASING.md`, and `docs/README.md` as the map of the 27 pages in `docs/`.

- A compiled binary's `http_get` checks the address before it fetches. The native
  runtime resolves the URL's host and refuses any non-public address (loopback,
  private, link-local, multicast, unique-local, v4-mapped equivalents) with the
  interpreter's wording, runs `curl` with `--noproxy '*'` so the proxy
  environment is ignored, and answers a named error instead of `None` when the
  machine has no `curl`. It is deliberately stricter than the interpreter: a
  native build carries no permission table, so it cannot tell a host the program
  named from one it did not, and it refuses every private address rather than
  granting one. The rules are written twice for now; one crate for both is the
  next step. Test: `a_compiled_binary_refuses_a_private_address` in
  `crates/midad-native/tests/four_paths.rs`.

- The server has a header read timeout and a connection ceiling. A request whose
  headers have not arrived within 10 s is closed (`header_read_timeout` on hyper's
  http1 builder, which also bounds an idle keep-alive connection), and a
  connection past `MIDAD_MAX_CONNECTIONS` (4096 by default) is answered
  `503 Service Unavailable` and closed immediately instead of being queued, so a
  client that opens sockets one byte at a time cannot hold a task and a file
  descriptor each. Both limits have an environment override so the tests can
  drive them in a second rather than ten. Tests:
  `a_half_sent_request_is_closed_by_the_header_timeout` and
  `past_the_connection_ceiling_the_next_one_gets_503` in
  `crates/midad-cli/tests/serve_limits.rs`. `tokio` gains the `io-util` feature
  for the 503 write.

- A single file read or write is capped at 16 MiB, the ceiling `http_get`
  already puts on a body. The cap is checked with `metadata().len()` before the
  read and again on what came back, so a file that grows mid-read is still
  refused, and going over it is a named runtime error
  ("`read_file` refused \"...\": N bytes is over the 16 MiB (16777216 byte)
  limit") rather than an allocation the OS has to kill. `write_file` and
  `fs.write` refuse contents over the same cap before touching the file, and
  `midad-rt`'s read and the C backend's `mx_read_file` carry the same message.
  Tests: `reading_a_file_over_the_cap_is_a_named_error`,
  `a_file_under_the_cap_still_reads` and `writing_more_than_the_cap_is_a_named_error`
  in `crates/midad-core/tests/limits_memory.rs`.

- An exact `fs_read`/`fs_write` grant is decided on canonical paths now, the way
  a directory grant already was. The runtime compared the target as text and
  returned early, so replacing a granted file with a symlink made `read_file`
  return what the link pointed at. The grant now names a slot: its parent
  resolved, its own name kept. A symlink standing at that name is refused, a
  grant under a symlinked directory still works, a granted file that does not
  exist yet can still be written, and a granted path that does not exist answers
  `None` on read rather than "denied". Tests:
  `a_symlink_at_the_granted_path_is_refused` and
  `an_exact_grant_writes_a_file_that_does_not_exist_yet` in
  `crates/midad-core/tests/fs_grants.rs`.

- The Cranelift backend builds eight more builtins: `starts_with`, `contains`,
  `trim`, `upper`, `lower`, `replace`, `substr` and `chars`, each a call into
  `midad-rt` that runs the same std method the interpreter runs. The measured
  count goes from 23 of 72 to 31. Byte-identical on every pinned vector in
  `string_helpers_agree_on_every_path`, including Unicode case mapping
  (`upper("ß")` is `SS`) and `substr` counted in characters rather than bytes.
  `eval/coverage_cranelift.py` takes `--backend c` now: the C backend builds 46
  of the 72 and refuses `starts_with`, `substr`, `upper` and `lower` by name,
  which is the next work item. Building the archive matters: `cargo build -p
  midad` does not rebuild `libmidad_rt.a`, so a new runtime symbol is an
  undefined reference until `cargo build -p midad-rt` runs too.

- The Cranelift backend's builtin coverage is a measurement now instead of a
  sentence. `eval/coverage_cranelift.py` walks every builtin `midad spec --json`
  reports, gives each three argument profiles and three call shapes, and asks
  the Cranelift backend to build a one-line program that calls it. Of 72
  builtins, 23 build, 39 are refused by name, 9 cannot be measured from a bare
  program (they need a `permissions:` grant or an `html:` template) and
  `time.now` would not type. `docs/NATIVE.md` carries the table with the names.
  `docs/LIMITS.md` no longer claims Cranelift refuses `state` blocks and `ai`
  intents: it builds both, and refuses `par`.

- `midad spec --json` describes the language from the tables the checker uses: the types, every builtin with the types it accepts and the one it returns (72 of them, from the checker match), the operators that differ from other languages (`/` is a float, `idiv` floors, `//` is a comment, `1 == 1.0` is a compile error), the canonical layout, and how many diagnostic codes exist. `midad spec` prints the same thing as text. `check::BUILTIN_NAMES` is the enumerable list and `crates/midad-core/tests/builtins.rs` reads the match out of the source, so a builtin added to one and not the other fails the suite instead of quietly missing from the spec. Tests: `crates/midad-cli/tests/spec.rs`.

- Every response midad renders now carries `content-security-policy: default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; object-src 'none'; base-uri 'self'; frame-ancestors 'none'` unless the route set its own policy, so a page built from templates and user data cannot run an inline script that came from either. A file served from the `static:` directory is exempt: it is the site's own document, and a policy midad wrote could break a page midad did not write. It still gets `nosniff`, and the internal marker that tells the two apart is removed before the response leaves. Tests in `crates/midad-cli/tests/serve_form.rs`, including a served HTML file with an inline script that keeps its own policy.

- `midad explain CODE` prints one diagnostic: the code, its severity, the message template and the fix the checker attaches. `midad explain` with no code prints the whole table (96 codes), and `--json` gives `{code, severity, message, fix}`. It reads `docs/DIAGNOSTICS.md`, embedded in the binary, so the table a model queries and the document a person reads are one table. The command does not panic when its reader goes away (`midad explain | head`). Tests: `crates/midad-cli/tests/explain.rs`.

- The canonical project layout is enforced where it changes what the program does: `E0402` a file that mounts a `route:` block but is not under `routes/` (and is not the entry), `E0403` a file under `routes/` that mounts no route, `E0404` two files declaring the same `module:`. Each carries the exact fix, naming the file to write or the file that already owns the name. A module at the project root is still a warning (`W007`), not a refusal: taste stays advice. The shape `midad new` writes passes the rules, which is a test. Tests: four cases in `crates/midad-core/tests/project.rs`.

- `midad build --json` and `midad run --json` print the same object `midad check --json` prints, so a caller reads one shape from every command. `phase` says how far the command got: `load`, `check`, `backend`, `execute` or `serving`. `build` adds `out` (the artifact written) and `backend` (`c`, `cranelift` or `bundle`); `run` adds `output`, the program's own `print` output, captured into the object rather than streaming past it, and `command_name` when a declared command ran. A failure with no place in a file (an unknown flag, a missing toolchain, a refused `--listen`) becomes a diagnostic with `code: null` and a `fix` where there is one, so json mode never writes free text to stderr. A program with routes keeps streaming, because its output belongs to the requests: the object is printed when the server starts, with `listen` and `workers`, and a later fatal error can only reach stderr. `--json` with `--watch` is refused, since watch streams a program. Text output and exit codes are unchanged. Tests: `crates/midad-cli/tests/cmd_json.rs`; the shape is documented in `docs/DIAGNOSTICS.md`.

- `midad check --json` prints the same diagnostics the text report prints, as one object with a stable shape: `code`, `severity`, `message`, `file`, `line`, `column`, `end_line`, `end_column`, `expected`, `actual`, `fix`, plus `ok`, `files` and a `summary`. A field that does not apply is `null`, never absent. `expected` and `actual` are filled where the checker knows both sides (`E0230` type mismatch, `E0121` unknown type, `E0300` permission: the granted list and the target the call needs) and are `null` elsewhere. Exit codes are unchanged. New `docs/DIAGNOSTICS.md` lists every code with the message template and the fix the checker attaches; `crates/midad-core/tests/codes.rs` fails if a code is emitted and not documented, or documented and no longer emitted. Tests: `crates/midad-cli/tests/check_json.rs`.

- `db.*` works in a C-backend build (`midad build --backend c`, `--native-handlers`): `db.open`, `db.close`, `db.query`, `db.exec`, `db.begin`, `db.commit`, `db.rollback`, with the interpreter's error text and its 10,000-row ceiling. The library is loaded at run time with `dlopen` (`libsqlite3.so.0`, `libsqlite3.so`, `libsqlite3.dylib`, `sqlite3.dll`), so nothing links a database and a machine without SQLite gets a refusal that names it; Linux builds now pass `-ldl`. Cranelift and `midad-rt` still refuse `db.*` by name. Differential test `db_matches_the_interpreter_in_a_c_binary` runs one program on both paths and compares the output line for line.
- A SQL `NULL` column is now the language's `null`, not an empty option: it prints `null`, `type_of` answers `null`, `is_null` is true, and `unwrap_or` treats it as present, which is what the interpreter always did. The C runtime had one tag for both, so it printed `None` and reported `option` for a SQL null; `MX_NULL` is a tag of its own now, and `type_of` of an empty option answers `option` there instead of `null`. `is_null` is covered by the C backend for the first time. The value-tag numbers are a wire protocol with the host (`native_routes.rs`), so a new tag goes at the end of the enum; inserting one in the middle made every compiled handler answer 500 until the `native_handlers` test caught it.
- A native build refuses a `db: ["*"]` grant, and a directory grant in `db`, for the same reason it refuses them for `fs_read` and `fs_write`: there is no permission table in a compiled program, so a grant that covers more than one exact file would compile into unbounded access.

- `db.begin(conn)`, `db.commit(conn)`, `db.rollback(conn)` (issue #8, item 2): a multi-step change lands together or not at all. Interpreter only; the native backends refuse `db.*` by name as before. Tests in `tests/db.rs`.
- Merged after review (#9, #10, #11): the VM now pushes the value of a short-circuiting `and`/`or` (the new differential case fails without the fix), `W002` no longer fires on an aliased import inside the project, and `request.int_field` reads an integer from JSON or a form. Added `tests/request_int.rs` and a README line for `int_field`.
- Native backends apply the interpreter's string (64 MiB) and list (4,194,304) caps on `+` and `push`, with the same error text, so doubling a string ends in a runtime error, not an OS kill (reproduced on the C backend: out of memory; on Cranelift: SIGKILL). C backend `replace` is capped too. Four-path tests `string-cap`, `list-cap`.
- `http_get` runs in-process (`ureq`, rustls) instead of shelling out to `curl`: no curl needed, no proxy variables, no `~/.curlrc`, address pinned through the resolver, manual redirects checked against `net`, 16 MiB cap. Release binary +2.2 MB (9.43 to 11.61 MB). New `tests/http_client.rs`. The native runtime still uses curl.
- Server: query string and form body limits (8 KiB query, 128/1,024 fields, 256-byte names, 4 KiB query values) and a 400 for a malformed `%` or non-UTF-8 escapes, which used to stay literal. `HEAD` now runs a GET route and sends no body. Tests in `serve_form.rs` and `serve::form_tests`.
- Map `keys()` order: the C backend already sorted (the LIMITS note was stale). Added the `keys-sorted` four-path test and corrected LIMITS.md and ROADMAP.md.
- `docs/ROADMAP.md` now records the owner's full technical review (Arabic, Dec 5): type system, one IR for every backend including a WebAssembly one, security architecture, the AI-native layer and its evaluation design, memory, concurrency, ecosystem, reference applications, Markdown identity, phases and open questions. The language server stays paused. It is a record, not a schedule.

- Every response now carries `x-content-type-options: nosniff` and `referrer-policy: no-referrer` unless the route set its own value for either (a header in `respond(status, body, headers)` wins). `MIDAD_REQUEST_LOG=1` turns on one stderr line per request, `midad: GET /path 200 3ms id=mid-...`, and an `x-request-id` response header: the caller's own id when it is short and made only of letters, digits, `-`, `_` and `.` (so a log line cannot be forged with a newline), otherwise a generated one. The query string is never logged. The log is off by default and read once at startup, because a write per request costs throughput on a small box. Measured on GET /big (release, same session, three interleaved rounds each, log off): 250.2 / 236.6 / 239.1 us/req before, 236.3 / 254.6 / 236.2 after, which is inside the noise of this box (about 8%), so no cost was measured for the two headers; the cost with the log on was not measured. Three server tests in `crates/midad-cli/tests/serve_form.rs`.

- `docs/ROADMAP.md` records what is planned and not built, each item next to what exists today: typed collections, records, `test` blocks, closures, payload-typed results, package versioning, structured diagnostics, an OS sandbox, whole-heap limits, an in-process HTTP client, a native permission table, server hardening, a single stdlib table for parity, and a repeatable AI evaluation. It is a list, not a schedule.

- Directory file grants: `fs_read: ["data/"]` and `fs_write: ["data/"]` (or `"data/**"`) allow everything under a directory, decided at run time on canonical paths, so `..` and symlinks that leave the directory are refused; a write to a new file is decided on its canonical parent. A computed path (`read_file(p)`) is now accepted by the checker under a directory grant, where before only `"*"` allowed it, so a program that needs a computed path no longer has to hand out the whole filesystem. Exact paths and `"*"` behave as before. The native backends refuse a directory grant by name, for the same reason they refuse `"*"`. Eight tests in `crates/midad-core/tests/fs_grants.rs` (inside, deep, `**`, `../`, a same-prefix sibling `data2/`, a symlink to a file and to a directory outside, a missing file under the grant, new-file writes inside and refused outside, checker on literals, old grants unchanged) and one native refusal test. Not covered: a swap-to-symlink race between the check and the open.

- CI gets two advisory jobs: the test suite on `macos-latest` (the release workflow ships macOS builds, the Linux job never ran on one) and `cargo audit`. Both are `continue-on-error` until a first run shows what they say; neither has run yet, so this entry makes no claim about their result.

- Three findings from an external read of `3a45e02`, each reproduced before it was fixed. (1) Nesting: 16,000 `(`, `[`, `{`, nested calls or unary minus aborted `midad check` with a stack overflow; expressions deeper than 256 levels and blocks deeper than 64 are now `E0100` / `E0102`. (2) Memory: forty `s = s + s` steps were killed by the OS (exit 137 under `ulimit -v`) because fuel and the deadline bound CPU, not memory; `+` on strings, `replace` and `push` now stop at 64 MiB and 4,194,304 elements with a runtime error. This is a per-operation cap, not a heap budget, and the native backends do not apply it. (3) `http_get`: a granted hostname that resolves to a loopback, private or link-local address (for example `169.254.169.254`) was reachable. The address is now checked, `"*"` never allows a private one, a program that needs a local service names it in `net` as an IP literal or `localhost`, and the checked address is pinned with `curl --resolve` so DNS cannot change between check and connect. curl also runs with `-q` so `~/.curlrc` is ignored (the native runtime gets `-q` but not the address check). If your program calls `http_get` on a local address through `"*"` or a hostname, add the literal address to `net`. Tests: `nesting.rs` on a 2 MiB stack, `limits_memory.rs`, `netguard.rs`; one existing test kept its meaning (a URL with no host answers `None`). `LIMITS.md`, `REVIEW.md` and `SECURITY.md` were corrected where they contradicted the code (one worker per core, not one mutex; error text no longer reaches the client; fuzz-lite and serve tests exist).

- The JSON writer in the C runtime remembers the last float it formatted and copies the text when the next one has the same bits, instead of calling the formatter again. A list of records that repeats a price (500 maps with `"price": 1.5`) formatted the same float 500 times. Measured the same session on GET /big, three interleaved rounds, one vCPU, before then after: 248.3 / 249.8 / 248.0 us/req to 232.6 / 234.2 / 236.0, about 6%. The box ran slower than in the earlier arena measurement (136 us then), so only the pair is comparable, not the absolute figures. Output is byte-identical in the interpreter and the native handler for a list with repeated, alternating, negative, large and 0.1+0.2 floats. Both test variants pass (41 suites each) and clippy -D warnings is clean in both. It gives nothing on data whose floats all differ.

- `lib/midad-web/session.md`: cookies and a signed session id, in the language. `cookie(req, name)` reads one value out of the `Cookie` header and keeps any `=` inside the value, `set_cookie(name, value, path, max_age, secure)` builds a `set-cookie` header with `HttpOnly` and `SameSite=Lax` always on, `sign(secret, sid)` answers `sid.<hmac>`, `verify(secret, value)` answers the id or none, and `fresh(created, max_age)` checks the age against `time.now()`. The signature is `crypto.hmac_sha256`, compared over the whole string rather than returning at the first difference, and a cookie that is malformed or signed with another secret answers none instead of failing the request. It is five tests in `crates/midad-core/tests/session.rs`, which reads the module file itself so a module that drifts from the test fails. What it does not do is written in the file: it does not encrypt, it does not rotate ids, and it does not keep the session on the server, so `examples/signin` keeps the id in SQLite for that.

- The request arena is on by default. A shared library with no `par` now allocates everything a handler makes from its per-thread bump arena and gives the whole call back at the end of it, instead of one `malloc` and one `free` per object; `MIDAD_ARENA=0` in the environment when the library is built keeps `malloc`, for measuring the two side by side. The gate was there because the arena was measured on the route that parses a large body, where it loses a little; it is worth far more on the route that builds a large answer. Measured the same session, three interleaved rounds, one vCPU, one keep-alive connection: GET /big (500 maps of five fields, a concat and a two-item list, 33,781 bytes of JSON) went from 186.0 / 188.3 / 186.0 us/req with `malloc` to 136.0 / 136.5 / 137.3 with the arena, about 27%, and in the four-way comparison in that session Go answers the same route in 84.9 / 85.5 / 86.7, Node in 182.3 / 211.6 / 224.5 and Rust (axum) in 325.3 / 325.4 / 328.2. The 300 KB POST route (parse 5000 objects, answer two fields) goes the other way by about 6%: 1388.6 / 1411.9 without, 1476.5 / 1495.6 with, which is still ahead of Rust (1599), Node (1644) and Go (3773) as measured before. Nothing is given back to the system inside a call, so peak memory is what one call allocates in total, and a thread keeps its blocks between calls. All 40 test suites pass in both variants (73 native tests, including the `par` ones, which keep `malloc`), clippy -D warnings clean in both.

- `crypto.pbkdf2_sha256(password, salt, iterations, length)` answers the derived key as lowercase hex, and `lib/midad-web/passwords.md` builds password storage and session ids on it. The derivation is in `sha256.rs` rather than in the language because a PBKDF2 block index is four big-endian bytes and the language has no byte string to put them in; the builtin pins iterations to 1..=5,000,000 and length to 1..=1024 bytes so one request cannot turn into unbounded work by accident. Verified against the published PBKDF2-HMAC-SHA256 vectors (1, 2 and 4,096 iterations, plus the 40-byte two-block case). The module stores one string, `pbkdf2-sha256$<iterations>$<salt hex>$<hash hex>`, with 16 random bytes of salt per hash, 600,000 iterations by default (the OWASP figure), a comparison that does not return at the first difference, and a stored value that is not in the format answering false rather than an error. Sessions are `random.hex(32)` with the creation time kept beside them, and `session_fresh` checks expiry with `time.now()`. `crates/midad-core/tests/passwords.rs` reads the module file itself, so a module that drifts from the test fails. What this does not do is in the module's own words: it does not stop an offline attack on a stolen database, and it does not rate limit or lock accounts.
- SQLite, behind a parameterized-only surface: `db.open(path)`, `db.query(conn, sql, params)`, `db.exec(conn, sql, params)` and `db.close(conn)`, with a new `db:` permission that names the files a program may open. There is no API that takes a query with values already in it: every element of `params` goes through `sqlite3_bind_*`, so a value cannot become SQL, and a list or a map in `params` is an error naming the position rather than a stringified value. A connection is a number in a table the runtime owns, because the language has no structs; a handle that was never opened, or was closed, is an error naming it. A result set past 10,000 rows is an error that names the cap instead of a truncated list. The library is reached through `libloading` at run time (the box cannot fetch crates and has no SQLite header), so a program that never calls `db.*` carries no database dependency, and a machine without the library gets a refusal that names it. Verified in `crates/midad-core/tests/db.rs`: a hostile value (`a'); drop table users; --`) round trips byte for byte, the table it was written into still exists, every parameter type comes back as its own type, a collection parameter is refused, a 20,000-row query hits the cap, an ungranted path is `E0300`, and an unknown handle is an error. The C backend does not carry these builtins yet and refuses them by name, which `docs/DATABASE.md` states rather than implying parity.
- Five builtins for accounts: `crypto.sha256(s)` and `crypto.hmac_sha256(key, msg)` (both answer lowercase hex), `hex.encode(s)`, `hex.decode(s)` (an option: `None` when the text is not hex, has an odd length, or decodes to bytes that are not valid UTF-8), and `random.hex(n)` (n bytes from the kernel's generator, hex encoded, capped at 1024). SHA-256 and HMAC-SHA-256 are written out in `crates/midad-core/src/sha256.rs` and in `c_runtime.h` rather than linked, so a compiled program carries no crypto dependency and the two paths are the same short algorithm; both are pinned to the published vectors (FIPS 180-4 including the 1,000,000-'a' digest, RFC 4231 including a key longer than the block) in unit tests, and `four_paths.rs` holds the interpreter and the C backend to those same literal bytes so two implementations agreeing on a wrong answer cannot pass. `random.hex` has no fallback: a program that cannot read `/dev/urandom` stops with `midad runtime error: random.hex cannot read /dev/urandom` instead of handing out a token that looks random. Cranelift does not carry these yet and refuses them by name, which is what the C backend does for anything it has not implemented. This is the piece `docs/READINESS.md` named as blocking for real accounts: sessions need tokens, and passwords need a hash.
- A route a compiled handler answers no longer has its body parsed twice. The server used to parse every body with `serde` before routing, and the compiled path then read the value through the FFI; now the route table records which routes a compiled handler answers (`Routes::from_program` takes whether a native backend is loaded, so an interpreted server is unchanged), and for those the body's bytes go to the runtime unparsed. If the compiled path declines, `handle_raw` parses the bytes itself before the interpreter sees the request, and a body that will not parse answers 400 exactly as before. Measured on the 300 KB POST route (5000 objects, 500 requests, three runs, one vCPU, one session): compiled 5.37 ms to 2.41 ms, and with Go and Node measured in that same session, midad compiled at 2.41 ms is now faster than Go's 3.84 ms (1.59x) and behind Node's 1.59 ms (1.52x); midad's own interpreter takes 4.68 ms on the route. Because the box was about 1.25x slower than the session before (Go read 3.06 ms there and 3.84 ms here), the like-for-like gain on the compiled path is about 2.8x. The parity suite covers it: its POST routes, including a body with floats, a null, a nested map and a form body, must answer byte for byte as the interpreter does, and they do. 459 tests (462 with native handlers) pass, clippy clean in both variants. One bug caught by that suite before anything shipped: the route table marked routes as compiled-served from the program alone, so an interpreted server also skipped the parse and a handler reading `req["body"]` saw none.
- A compiled handler's request body is parsed in the C runtime from the bytes that arrived, instead of being rebuilt value by value through the FFI. The server still parses the body itself to route the request, but the compiled path now takes the raw bytes (`RouteRequest::body_raw`, threaded from the server) and `mx_ffi_req_body_json` reads them in one pass into the values the interpreter would hold: an object is a map, an array is a list, a number with no fraction and no exponent is an int and anything else a float, escapes decode including surrogate pairs, `null` is none, and nesting past 64 or any text it does not accept returns -1 so the old value-by-value path still answers. Measured on a 300 KB POST body (5000 objects, five fields each, a handler that reads `body.items`), 500 requests, three runs, one vCPU: the compiled path went from 9.24 ms to 5.37 ms per request, but the box was about 1.5x faster in the second session (the interpreter read 5.51 then and 3.50 now), so the like-for-like gain is about 9%: the FFI walk was not the dominant cost, the server's own `serde` parse is, and it is paid by both paths. Against the same session: Go 3.06 ms, Node 1.22 ms, midad interpreted 3.50 ms. So this is not a win over either yet, and the next step is to stop parsing the body twice. All 459 tests (462 with native handlers) pass, the parity suite's POST routes hold the compiled answer to the interpreter's byte for byte, and clippy is clean in both variants. A use-after-free was found and fixed on the way: the runtime's autorelease pool owns the first reference to every value it makes, so releasing it here freed the body tree while the request still pointed at it (a hard abort without the arena, silent corruption with it, caught by AddressSanitizer).
- A request's objects come from one bump arena instead of one `malloc` and one `free` each. With `MIDAD_ARENA=1` in the environment when the library is built, the C backend emits `MX_ARENA` and a shared library allocates everything a handler makes from a per-thread arena of 256 KiB blocks: the allocation is a pointer add on a block the thread already holds, and the whole call's objects go back in one step at the end of the call. Each allocation carries its size in the sixteen bytes before it, because a buffer that grows has to copy its old bytes and the arena has no other way to know how many there are; `mx_free` range-checks, so arena memory is left for the reset and everything else is a real free. Off by default, and only for a shared library with no `par`: a `par` program allocates on other threads, and a program built into an executable has no call to reset at. The request maps the bridge keeps between calls and the request-string block cache are never the arena's, because a reset would take them away; a flag bypasses the arena for them and the arena is switched on inside the handler call itself. Measured, compiled handler, 500 items, 4000 requests, three interleaved server restarts, one vCPU, same session: a 4-key map route 149.3, 149.1, 149.0 us/req without the arena and 117.1, 117.0, 120.1 with it (about 21%), the full route (5 keys, `"item-" + str(i)`, a two-item list) 234.7, 234.1, 249.2 without and 174.2, 173.1, 174.6 with (about 26%). Peak memory is flat at 7.4 to 7.7 MB across eight rounds of 3000 requests, so nothing accumulates. Bodies are byte-identical to the interpreter's, and the parity suites run with the arena on: 459 tests, 462 with native handlers, clippy -D warnings clean in both. What it costs: inside a call nothing is given back to the system, so peak memory is what the call allocates in total rather than what it holds at once, and a thread's blocks are kept between calls but not freed when the thread exits.
- A literal map's slot table is the size its entries need. `map_slots` now picks 8 slots for up to 5 keys and 16 for up to 11, and `mx_map_tmpl` takes that capacity, so the runtime allocates and zeroes only the slots the literal uses; before, every literal map started at the 16 slots `mx_map_new` picks even when it held one key. Measured on the probe set, compiled handler, 5000 requests, three interleaved rounds, one vCPU, same session, against the run before this change: one-key maps 68.6 to 64.2 us/req, two-key 82.3 to 77.2, three-key 104.1 to 98.8, four-key 125.3 to 120.4, and the full route (five keys, a concat, a two-item list) 192.6 to 186.3. That is 4 to 6% on every literal map route, which says the cost was the allocation and the zeroing of the unused half, not the cache lines the entries land in: the four-key map gained no more than the one-key map. Bodies are byte-identical to the interpreter's. All 459 tests (462 with native handlers) pass, clippy clean in both.
- A map literal's slots are laid out at compile time. The keys of a literal are strings the compiler knows, so `map_slots` runs the runtime's own hash and probe (FNV-1a, linear probing, the 16 slots `mx_map_new` starts with) and emits the slot each entry goes to; `mx_map_tmpl` then fills those slots directly instead of hashing and probing every key at run time. Only for a literal whose keys are all distinct string literals and which fits before `mx_put` would have grown the map (11 entries); anything else still emits `mx_map_lit` and takes the put loop. The runtime's `mx_hash` and `map_slots` have to stay in step, which both say. The gain is smaller than the probe measurement suggested: on the 500-item probe set, compiled handler, 5000 requests, five interleaved rounds, one vCPU, a 4-key map route went from 109.5 to 105.7 us/req and the full route (5 keys, a concat, a two-item list) from 200.1 to 192.6, about 4%; the per-key cost I attributed to hashing is mostly the value copies and the JSON writer, not the hash. Bodies are byte-identical to the interpreter's. All 459 tests (462 with native handlers) pass, clippy clean in both.
- `str(i)` no longer goes through `snprintf`. `mx_fmt_long` writes the decimal digits itself, including the sign and the smallest long, which the two's complement trip (`-(v + 1)` then `+ 1`) handles without overflowing. The text is the same, which the parity suites and a byte comparison of a 500-map route hold. Measured on the probe set from the entry above, compiled handler, 5000 requests, five interleaved rounds, one vCPU: the route with `"item-" + str(i)` went from 175.6 to 163.0 us/req median (control 135.0), so the string-building cost per item fell from 1.32x the control to 1.21x; the route with that plus a two-item list went from 221.8 to 200.1 (1.48x the control, from 1.67x). Go measured 128 to 135 on the same routes in the same session, so midad is still about 1.5x behind Go there.
- Two allocation cuts in the C backend's runtime. A list and its items now share one allocation, the way a string and its characters already did (a list literal was a `MxList` plus an items buffer, so every `{... "tags": ["a", "b"] ...}` in a loop paid two allocations and two frees; the items are marked `inblk`, which the free path already understood and `mx_push` already handles by copying them out before it grows). And `s + str(x)` is now `mx_concat_of(s, x)`: the value is formatted into the room the result has after `s`, so the intermediate `str(x)` string is never built. Emitted only when the left side has no side effects, so the two C arguments can be evaluated in either order. The text is unchanged: on a route that builds 500 maps with `"item-" + str(i)`, a float, a bool and a two-item list, the compiled handler's body is byte-identical to the interpreter's (same md5). Measured on that route, one vCPU, 5000 requests, five interleaved rounds, compiled handler: 221.8 us/req median after, against a control route with the same maps but no list and no concat at 133.1, so the two costs together fell from 1.93x the control to 1.67x. Go answers the same route in 128 to 135 and Node in 101 to 142 in the same session, so midad is still about 1.6x behind Go here. All 459 tests (462 with native handlers) pass and clippy is clean in both variants.
- The C backend is six files instead of one 2,105-line file, with no change in what it emits. `c_backend.rs` (230 lines) keeps the value types (`Cty` and its helpers), the `Emitter` struct and the re-exports; the emitters are in `c_backend/expr.rs` (302: expression typing, `coerce`, `expr`, the call path), `c_backend/builtin.rs` (481: builtin result types and lowering, the `html` ops), `c_backend/stmt.rs` (370: blocks, scopes, returns, `par` workers), `c_backend/analyze.rs` (314: `par` ids, literal pooling, C name checks) and `c_backend/build.rs` (434: write the C, run `cc`, name the routes). The methods that moved to sibling modules are `pub(super)`; the public functions are re-exported, so `midad_native::c_backend::build_program_c` and the rest are where they were. All 459 tests (462 with native handlers) pass, clippy is clean in both variants, and the compiled-output parity suites are untouched. unshit 0.11.1: 7 oversized-file warnings before, 6 after.
- The parser is four files instead of one 1,527-line file, with no change in what it accepts. `parse.rs` (565 lines) keeps the entry points: frontmatter, fenced-block splitting, expression and signature parsing, and the `native:` and `ai:` block readers. The block parser moved to `parse/block.rs` (297 lines: the line walker and nested statement lists), with `parse/block/stmt.rs` (513: one line into a statement, including the one-line `if (cond) { body }` form) and `parse/block/decl.rs` (172: `function`, its signature, and `type` blocks). All 459 tests (462 with native handlers) pass, clippy is clean in both variants, and the parity suites are untouched. unshit 0.11.1: 99/100 with 8 oversized-file warnings before, 7 after; the parser is no longer on that list.
- A compiled handler's list or map answer is now written to JSON by the library in one call (`mx_ffi_json`), instead of the server reading it back value by value through the bridge. Profile of the 500-map route before: handler call 90 us, read-back and JSON 102 us, freeing the call's objects 27 us (of about 260 total). The library's writer produces keys in byte order, integers, booleans, escapes and nesting exactly as before and asks the server to format floats (the same `serde_json` code), so the text is the same. Anything it does not handle exactly (a non-ASCII string or key, nesting past 64, an option inside an option) returns -1 and the server reads the value the old way. The parity test gained a `/rich2` route (ASCII-only, so it takes the new writer: 40 maps with floats, escapes, control characters, booleans, nested maps and lists, an empty map and string); `/rich` (non-ASCII) keeps covering the fallback. Measured on the 500-map, 45 KB route, one vCPU, 3 runs of 4,000 requests, same session: compiled 254, 265, 270 us/req before, 202, 205, 212 after (about 21%), and the bodies are byte-identical (same md5) to the interpreter's. Compiled and interpreted are now level on this route (interpreted 205 to 237 in the same session); compiled does NOT beat it. Go and Node were not measured in this session. The handler call itself (building 500 maps in the library, 90 us) is the next cost.
- Two more allocation cuts on the bytecode path. `"lit" + x` and `"lit" + str(x)` build the result in one string of the right size (the literal used to be copied, then grown, and `str(n)` made a string of its own that was then thrown away; a number is now written straight into the result), and `push(xs, v)` on a list in a slot appends directly instead of going through the call dispatch and two temporary vectors. Errors and values are unchanged (a differential shape covers `str` of ints, negatives, floats, bools, lists, a string and the empty prefix, and a loop that keeps an alias to a list it keeps pushing to). Measured on the 500-map, 45 KB route, interpreted, 3 to 4 interleaved runs of 3,000 requests, one vCPU: 380 to 444 us/req before, 307 to 325 after (about 15 to 20%). Same session: Go 262 to 266, Node 325 to 336. Interpreted is now ahead of Node and about 1.2x behind Go on this route. The native handler on the same route is NOT improved: 427 to 457 before, 436 to 447 after, which is now slower than the interpreter here. Its cost is building the library's handle graph and walking it back, not the interpreter.
- A list or map literal made only of literals (`["a", "b"]`, `{"k": [1, 2]}`, nested) is built once when the block is compiled and each evaluation clones the `Arc`, instead of allocating the strings, the vector and the tree again. Collections are copied on write, so `push`/`put`/`del` on a variable that holds one still copy it first and the literal stays as written (four new differential shapes: repeated in-place calls on a constant list and map, a constant inside a loop, duplicate keys and empty literals). Measured on the 500-map, 45 KB route, interpreted, 3 interleaved runs of 3,000 requests, same session (one vCPU, a faster session than earlier ones, so compare only within this row): 386, 384, 377 us/req before, 307, 298, 301 after, about 22%. Go measured 167 and Node 207 to 215 in the same session, so interpreted is now about 1.8x behind Go and 1.4x behind Node, down from about 2.3x and 1.8x. Compiled handlers are unaffected.
- A program with no `state:` is answered by one interpreter per core instead of one for the whole server. Requests used to queue on a single interpreter lock however many cores the machine had. `midad run` now builds `available_parallelism` interpreters (at most 64; `MIDAD_WORKERS=N` overrides, `1` turns it off) when the program declares no state and does not use native handlers; a request takes the first free one. A program with `state:` keeps exactly one, so every request still sees the same state (`a_program_with_state_still_counts_every_request_exactly_once`: 8 clients, 160 increments, final count 160). Not measured for speed-up: this box has one vCPU, so the only thing measured is that the pool costs nothing (500-map route, interpreted, `MIDAD_WORKERS=1` 461 to 486 us/req, `MIDAD_WORKERS=4` 463 to 471). Native handlers still use one interpreter. Multi-core throughput against Go and Node is still unmeasured.
- Map keys are shared, not copied. `Value::Map` is now `BTreeMap<Key, Value>` where `Key` wraps an `Arc<str>` (it derefs and borrows as `str`, so `get(m, "k")` lookups are unchanged). A map literal in the bytecode path clones the key set's `Arc`s instead of allocating a `String` per key per map. Measured on the 500-map, 45 KB route, one vCPU, 3 interleaved runs of 3,000 requests: interpreted 549 to 561 before, 462 to 464 after (about 16%); compiled handlers 424 to 437 before, 423 to 441 after (no change, their maps are built inside the library). Go is at about 255 in the same kind of session, so interpreted is now about 1.8x behind. Full tests (457 default, 460 with native handlers) and clippy in both variants are clean.
- The native JSON write-out no longer copies each map key into a new `String` (it borrows the library's bytes unless they are not valid UTF-8). The 500-map route, compiled: 490 to 426 us/req, 13% (3 runs each, same session, interpreted 557 to 570 unchanged; Go 254 to 260 in the same session). Output is unchanged and held by the `/rich` parity route.
- The bytecode path covers list and map literals, `push`/`put`/`set_at`/`remove_at`/`sort`/`del` on a variable, `respond`, function parameters, and a `return` inside a function body. A function that built a list of maps used to fall back to the tree walker entirely (the compiler refused `push`, literals, parameters and a `return` after a `let`). The in-place calls keep the tree walker's rule: with a variable as the first argument the collection is taken out of its slot, changed in place when nothing else holds it, and stored back, so `let ys = push(xs, 2)` still changes `xs` the way it always did. Map literals compile only with string-literal keys; anything else still goes to the tree walker. `vm_disabled` now also turns off compiled function bodies, so the differential tests really compare two engines; `functions_with_collections_agree_between_paths` runs 12 function shapes (maps and lists built in loops, duplicate keys, a parameter list the caller must not see changed, aliasing through `push`, `put`/`del`, `set_at`/`remove_at`/`sort`, a `return` from inside a loop, `respond` with a built body, reading a request map, nested literals with escapes, an overflow error) on both and requires the same output or the same error. Measured on the 500-map route, interpreted, same session: 619 us/req before, 560 after, about 10%; compiled handlers 480 to 490 (unchanged). Go is at 250 to 260, so the gap is still about 2x. The remaining time is allocation (a `String` per literal, per key and per `str(i)`) and the call path, not instruction dispatch.
- A compiled handler's non-string answer is written to JSON text straight from the library's memory. The server used to copy the handler's maps and lists back into interpreter values (a `String` per key and per string, a tree node per entry) and then print them. `NativeRoutes::write_json` now walks the library's values and writes the text, with floats and strings going through serde_json and keys sorted, so the bytes are what the interpreter's answer is; `Response::body_json` carries the text to the server. A string body keeps its old handling. The parity test gained a `/rich` route (nested maps and lists, escapes, unicode, tiny and huge floats, an empty map and list, a large negative integer) that the interpreter and the compiled handler must answer identically. Measured on the 500-map, 45 KB route (one vCPU, 3 interleaved runs of 3,000 requests, a slower session than earlier ones, so compare only within this row): interpreted 619 us/req, compiled 480 to 488 (it was slower than interpreted before this), Go 250 to 255, Node 217 to 293. Compiled is now about 22% faster than interpreted there, and still about 1.9 times slower than Go.
- A response body is written to JSON text in one pass. `respond(200, value)` used to build a `serde_json::Value` copy of the whole answer (a clone of every string and key and a heap node per element) and then print it; it now writes the text straight from the value, byte for byte what the old path produced (`direct_json_text_equals_the_serde_tree_text` holds the two to each other over escapes, unicode, non-finite and extreme floats, options and nesting; `str(value)` uses it too). Measured on a route that builds 500 small maps and answers with the 45 KB list, interpreted: 800 us/req before, 487 after (3 runs of 3,000 requests, one vCPU); the same handler compiled went from about 900 to 550. Go answers the same work in 166 and Node in 140 to 217, so a response-heavy handler is still 2.3 to 3 times slower than Go: building the maps in the interpreter costs about 424 us of the 487 (the same route that answers only the list length), and a compiled handler pays to copy its maps back into the server. `BENCHMARKS.md` has the table.
- Native handlers read the request in place instead of through a request map. The server used to build a `req` map (method, path, params, query, headers, body) for every request and the bridge then copied it again into the library. When a route has a handler, no `before` block runs and a native backend is loaded, the server now passes borrowed slices straight to the library (`RouteBackend::call_request`), which fills five per-thread maps that are cleared and reused, copies strings into a per-request bump arena that is dropped at the end of the call, and reads the reply map back without a second JSON hop. Anything the fast path cannot answer (it returns `None`) falls through to the interpreter's own path unchanged. Measured, three interleaved runs of 50,000 keep-alive requests on one vCPU: native tiny handler 8.4 us/req before, 7.0 after; interpreted 8.0, Go 8.6 to 8.9, Node 10.0 to 14.1. The native server is now about 20% faster than Go and about 30% or more faster than Node on the tiny route; it is still slower than a bare hyper server (5.3) and a C blocking server (4.4), which is the HTTP stack, not the handler. The parity test now runs twelve requests, adding a prefix `*` route, a header-reading handler and a handler that `put`s into `req`, each required to match the interpreter byte for byte.
- `midad run --native-handlers app.md` answers routes that name a `handler:` from compiled code, in the existing server. The handlers are built into a shared library with the C backend, loaded with `libloading` (already in the dependency tree through Cranelift, so no new crate is downloaded), and called through a small C bridge that builds the request map and reads the response map; the server, the `before` blocks and the response rules are still the interpreter's own. It is behind the `native-handlers` cargo feature (`cargo install midad --features native-handlers`), off by default, Unix only, and needs `cc`. Without the feature the flag says so and exits. A runtime error in a handler (integer overflow, division by zero) comes back as a 500 with the message instead of ending the server, because the library's trap jumps back to the call that entered it. A request value the library cannot hold, a `Result` that succeeded in `ctx`, is answered by the interpreter. Permissions: the library is compiled from the program that passed the checker, so a literal path or host outside `permissions:` never compiles, and a computed target needs a `*` grant, which a native build cannot enforce and now refuses by name (the C backend accepted it before and compiled unbounded access; that is fixed for every C build, not only this one). A program with a `state:` block is refused by name, because the cells are set up in the `main` a library does not run. `respond(status, body, headers)` and `respond_html(status, body)` with a string body build on the C backend, which handlers need. `tests/native_handlers.rs` runs nine requests through a real server twice, interpreted and compiled, and requires identical bytes, plus the survival of the server after a trapped handler, the library being mapped into the process, the wildcard refusal and a granted and an ungranted read. Measured: a tiny handler gets no faster (8.4 us/req compiled, 8.0 interpreted, Go 8.9, Node 10.2, because the HTTP stack is the request), and a 20,000-iteration handler goes from 3,551 us to 62 us (Go 41, Node 156). `BENCHMARKS.md` has the table. Not run on a Mac: the library is built with `cc -shared` and named `.dylib` there, which is untested.
- A map's keys, values and occupancy bitmap come from one allocation, and a new map starts at 16 slots instead of 32. A map was three `malloc`s and three `free`s, which is most of what building a request costs a server: on 200,000 requests that each build a request map and call a route handler, 160 ms became 84 ms, with 113 ms from the single allocation and the rest from the smaller default and zeroing only the bitmap. `mx_map_grow` allocates the same way, so a map that outgrows 16 slots copies once and then behaves as before. No change to what a program computes.
- A route answered by a named handler compiles to a function a server can call. `midad build --native-all --backend c` used to refuse any file with a `route:`; it now exports `MxMap *mx_route_<handler>(MxMap *req)` for a route written as ```route:GET /links/:id show```, one map in and one map out, with the caller owning both maps and the runtime draining everything the call made before it returns. A route with an inline body, or a handler that is not `function h(req: map): map`, is refused by name. The binary still does not listen: this is the handler, not the server. `a_route_handler_is_callable_through_the_c_abi` builds the generated C with a driver that fills the request map the way the server does and holds the compiled handler to the interpreter's answer for the same request. Measured on 200,000 requests that each build the request and call the handler: 164 ms compiled against 304 ms interpreted, with Go at 80 ms and Node at 23 ms on the same work; `BENCHMARKS.md` has the table and says what dominates it.
- `get`, `has` and `keys` take a map that came out of another map or a list. `req["params"]` is a dynamic value, so `get(get(req, "params"), "id")` was refused by the C backend even though the interpreter indexes it when it holds a map; the three builtins now accept that shape and check it at run time the way the interpreter does. `respond(status, body)` builds on the C backend too, so a handler can answer.
- The C backend evaluates operands and call arguments left to right, as the interpreter does. C leaves that order to the compiler, and gcc goes right to left, so a program whose operands call something that reads or writes `state` computed a different value on the native path: `return cur + swap_state() + cur;` printed `startstartstart+` interpreted and `start+startstart` compiled, and `print(one() + two())` printed the two lines in the other order. An operand or an argument that contains a call is now pinned into a statement expression, the one place in C where the written order is the order that runs; `&&` and `||` keep C's own sequencing, because pinning them would evaluate the right side when the left one decides the answer. No measurable cost: `heavy` 678 ms before, 675 ms after, on medians of five alternating runs, and the rest of the workloads are unchanged. `four_paths.rs` has a row for it, so the three paths are held to the interpreter's order from now on.
- The C backend refuses `push(xs, x)` and `put(m, k, v)` as statements, with the fix in the message. Both answer a new container in the interpreter, so a bare statement throws that answer away and leaves the original unchanged; the C runtime grows the container in place, so the same statement changed what the interpreter does not. The refusal names the two meanings and says to assign the result. A program written this way was not portable before, it just did not say so.
- The C backend's runtime counts references and frees what it allocates. Every string, list, map and option payload carries a count; a new object starts with one reference, which belongs to the statement that made it, and a variable, list slot, map slot or state cell that keeps the object takes its own and gives it back when it is overwritten, when its scope ends or when its container is freed. A statement that allocates gives its temporaries back when it ends, a `return` retains its value across the release of the function's scopes, and a parameter is retained by the callee. A `split` piece is a view into its source, so the pieces share one block that keeps the source alive, and a list of pieces is moved out of that block before it grows, which also fixes a latent bug: pushing onto a split list used to `realloc` an interior pointer. A program that uses `par` compiles the counts atomic. Peak resident memory of the template workload was 16.7 MB at 100,000 renders, 32.0 MB at 200,000 and 62.6 MB at 400,000; it is 1.6 MB at all three now, with the runtime's counter at zero live objects on exit. Time did not regress: `s1` went 76.6 ms to 61.6 ms and the template row 66.3 ms to 58.5 ms, on medians of five alternating runs of the old and new runtime on one box, and the rows that do not allocate per iteration did not move. `BENCHMARKS.md` has both tables and `docs/LIMITS.md` states the model.
- `trim`, `contains` and `replace` build on the C backend, and `upper` and `lower` are refused by name. The five were emitted by the backend with no definition in the runtime header, so cc failed with an undefined function on a program the interpreter runs. `trim` strips the Unicode space characters a character at a time, `contains` matches a byte substring and `replace` replaces every non-overlapping hit, all three matching the interpreter byte for byte. `upper` and `lower` refuse instead of mapping ASCII only, because the interpreter maps the whole of Unicode and the C runtime carries no case tables.
- Two older divergences, found while measuring the above and not fixed by it. The C backend evaluates operands and call arguments right to left, where the interpreter and Cranelift go left to right, so `f(a()) + f(b())` prints in a different order and an expression that reads and writes `state` can compute a different value: `return cur + swap_state() + cur;` gives `startstartstart` interpreted and `start+startstart` compiled. A template's holes have the same ordering caveat, already written down in `docs/SPRINTS.md`. And `push(l, x)` as a statement inside a function on a `state` list leaves the list unchanged when interpreted and mutates it in place when compiled. Both are in the C backend and predate this change.

## 0.1.2 - 2026-12-04

Summary: Templates gained `if`/`else` and `for` loops, a form can post without JavaScript in front of it, and both native backends build commands and branching templates instead of refusing them.

- The C backend builds a program's `command:` blocks and dispatches them the way `midad run file.md <command>` does. A native binary used to refuse any program with a command; now `main(argc, argv)` matches `argv[1]` against the commands, binds `args` to the words after it as a list of strings, runs that command alone (`exec` does not run), and prints ``unknown command `name` `` to stderr with exit 2 for a name it does not have. `commands_dispatch_like_the_interpreter` compares the binary against the interpreter for a command with arguments, a command without, no command and an unknown name. The Cranelift backend builds them too: each command body compiles to a function taking `args`, the generated C main dispatches on `argv[1]` to it, and `midad_rt_args_from` turns the process arguments into the list of strings, so a command behaves the same on both native backends and interpreted.
- Cranelift renders a template into one growable buffer too, and it is now the fastest path on the render benchmark: 93 ms against 406 ms before, where Go takes 149 ms. Its runtime has no growable string (a block is a refcount, a length and bytes, with no capacity), so it gained a render buffer of its own (`midad_rt_buf_new`, `midad_rt_buf_put`, `midad_rt_buf_put_escaped`, `midad_rt_buf_done`), the emitter carries it through the template's blocks, and the finished render becomes one block. Every template goes out as its instruction list now, flat or not, so the flat plan path is gone from this backend as it is from the C backend. `BENCHMARKS.md` has the row.
- A render writes into one growable buffer instead of allocating per piece. The C backend's template path built a string per hole (escaping allocated) and copied the whole accumulated text on every append (`concat` copies both sides), so rendering a 50-row table 200,000 times took 302 ms against Go's 147 ms. The buffer is now pre-sized from the template's static text, literals are copied into it, holes are formatted or escaped straight into it, and the finished string takes the buffer's bytes, so a render allocates one string and nothing per piece: the same benchmark, rerun on a quiet box, is 131 ms against Go's 157 ms, where it was 302 ms against 147 ms. `BENCHMARKS.md` has the before and after, including the first run's 702 ms interpreter number, which was a concurrent build and not a regression. Cranelift still uses the old path (its runtime has no growable string), and the interpreter is unchanged on this row.
- A native build refuses a program with `persist:`. The interpreter loads the `state` block from that file and writes it back after every run; nothing in the native runtime does, so a native binary built from such a program ran, printed the right output and silently lost the state (two runs both started from zero and no file was written). It is refused by name on both backends now, with a message saying to run it interpreted or drop `persist:`. Caught while measuring the render benchmark, not by a test; there is one now.
- Cranelift renders a template that branches or loops. It emitted a template from the flat plan, so a native build refused one that branches or loops by name; it now emits the template's instruction list as blocks, with the output buffer as each block's parameter (the phi a jump target needs) and a loop that keeps its list, its index and the current item in locals the way the language's own `while` does. All three paths render the same bytes, checked by `four_paths.rs` with no refusal allowed, on a loop with a nested `if`/`else`, nested loops, a loop over numbers, a raw hole in a loop and a loop over an empty list. The one native limit is the element type: a native loop variable is a string, number or float, because the native subset has no dynamic values, so a loop over a list of lists is refused by name.
- A string literal written inside a template expression builds on the C backend. It registered a template's literal text but not the string literals in its holes and conditions, so `{{ "hi" }}` or `if x == "a"` failed the build with "string literal missing from the table". Caught by a template loop over a list literal; fixed by collecting those literals too.
- The C backend renders a template that branches or loops. A native build used to refuse such a template by name; it now emits the template's instruction list as C: one buffer per call, appended to as it goes, a real `if` for a jump, a `for` over the list's items for a loop with the loop variable assigned where the body starts (the back edge jumps there), and jump targets as C labels. The interpreter and the C backend render the same bytes, checked by `four_paths.rs` on a template with a loop, a nested `if`/`else` and a second call with an empty list. Cranelift still refuses one by name, which is a refusal, not a wrong answer.
- A native build binds a template's holes by name, and now says so when the map disagrees. The interpreter reads a hole's value from the map you pass, so `html("t", {"name": other})` renders `other`; a native build reads the variable named after the hole, so it would have rendered `name`. That is a silent wrong answer, so a native build refuses a map whose key does not name the variable of the same name. A map held in a variable, which the checker cannot read, gets the same refusal rather than a guess.
- The template compiler is one instruction list now (`Lit`, `Hole`, `JumpIfFalse`, `Jump`, and a loop pair `Iter`/`Next`) that the interpreter runs, instead of a renderer that walked the nodes plus a separate flat plan built by re-rendering with marker characters. Nothing changes for a program: every template renders the same bytes, the flat plan the native backends read is that list without control flow, and `docs/SPRINTS.md` records the shape the backends will emit.
- A `before` block's state reaches a route answered by a handler. What a `before` block declares is the request's state, but a handler only receives the request, so the two could not meet: the state is now copied into `req["ctx"]` after every `before` block runs, and `ctx` exists as an empty map even with no middleware. `lib/midad-web` gains `request.ctx(req, name)`, `ctx_text` and `ctx_id` to read it.
- An HTML form can post to a route. A non-empty body was always parsed as JSON, so `<form method="post">` (which sends `application/x-www-form-urlencoded`) answered 400 "invalid JSON body" and forms needed JavaScript in front of them. A urlencoded body is now parsed into the same `req["body"]` map JSON bodies produce, so `request.text(req, "title")` reads either, and a body of another type is refused with a message naming the two types the server reads. `lib/midad-web` gains `request.query(req, name)` for query-string values.
- `html:NAME` templates take `for name in list`: a line `for x in items` with its children indented under it, rendered once per element, with `if`/`else` nesting inside it and loops nesting inside elements, because indentation is the nesting. The variable is bound for the body only (a hole after the loop is an unknown name, E0241) and it is `any`, the same as `for x in xs` in the language. The iterable must be a list: a number is refused at render time with a message naming what it got. Like `if`, a loop is interpreter-only for now: the C and Cranelift backends render a template from a flat plan of text and hole positions, so a native build refuses a template that branches or loops rather than rendering something else.
- `html:NAME` templates take `if`/`else`: a line `if cond` with its children indented under it, and an optional sibling `else` at the same indentation. Only a boolean is a condition; anything else is refused with a message showing the shape to write (`if x > 1`, not `if x`). Both branches are type-checked, not only the one that runs. The interpreter renders it; a native build refuses a template that branches, because the plan the C and Cranelift backends render from is still a flat sequence and cannot express a branch yet.
- `midad run <file.md> --watch` re-runs the program when a `.md` file next to it (or `midad.toml`) changes. The program runs as a child process, so a program that exits or serves HTTP does not take the watcher with it, and a broken program keeps the watcher alive: the error is printed and the next edit re-runs it.
- `midad fmt` takes a directory now: `midad fmt .` formats every `.md` file under it (the entry file, its imports, vendored libraries), skips `.git`, `target` and `node_modules`, and prints how many of how many changed. `--check` reports each file that would change and exits 1; `--stdout` stays one file. Formatting one file is unchanged.
- A statement no longer ends at the end of its line: while a `(`, `[` or `{` is still open, the next line continues it. So a list, a map or an argument list can be written one item per line, and a trailing comma before the closing bracket is allowed. `let xs = [` … `];` used to be three parse errors; an unclosed bracket now says which bracket is open and what closes it (E0101) instead of "unexpected end of expression".
- `if (c) { a(); } else { b(); }` on one line runs the else branch. It used to run the then-branch and then fail on the `else`; `else if (…) { … }` chains work the same way. A one-line `while` is unchanged.
- `midad fmt` keeps a list, map or call written across lines where it was, indented one level deeper than the statement, and puts the closing bracket back at the statement's level. It used to pull every continuation line back to the left margin.
- `midad-web` `validate.check_int` accepted no JSON integer: it compared `type_of(x)` with `"number"`, a name `type_of` never returns (it says `"int"` or `"float"`). It now checks `"int"`, so a JSON `3` passes and `3.5` is rejected as not a whole number. `type_of` keeps naming the two kinds apart; `number` stays the annotation word for the integer type. Fixed in the library and in both example apps' copies.
- The `ffi_calls_libm` test named Linux shared objects only; it now picks `libSystem.B.dylib` on macOS, so the foreign-call path is tested there too. Not run on a Mac from here.

## 0.1.1 - 2026-12-04

Summary: `/` is real division with `idiv` for the floor, integer overflow is refused on every backend including Cranelift, and a compiled program reports a runtime error in the same one-line form and exit status as the interpreter.

### Breaking changes (read before upgrading from 0.1.0)

1. **`/` is real division.** `7 / 2` is now 3.5, not 3, on every path. Integer
   division is `idiv(a, b)`, which floors (`idiv(-7, 2)` is -4). `midad check`
   warns W008 at every `/` between two numbers. `x /= 2` on a `number` variable is
   now a type error. Details: "`/` is real division" below.
2. **Integer overflow is refused on the Cranelift backend.** It used to wrap
   silently (`9223372036854775807 + 1` printed a negative number). It now stops
   with `integer overflow`, like the interpreter and the C backend. A tight
   arithmetic loop is slower for it (a 300-million-iteration add, multiply and
   remainder loop went from 217 ms to 327 ms; `heavy` +4%, measured in
   BENCHMARKS.md).
3. **Runtime errors have one format.** Compiled programs (C and Cranelift) now
   print one line, `midad runtime error: <message>`, and exit with status 1. The C
   backend used `mdx: <message>` and status 70, and Cranelift could abort with a
   signal. The interpreter keeps its source-located `R0001` diagnostic and exit 1.
   Anything that matched the old text or the status 70 must change.
4. **Mixing a number and a float is a compile error (E0230)**, as it was, and now
   says how to convert: `float(a) == b`. Nothing changed in behaviour; it is
   listed so no one expects an implicit conversion.
5. **Exponent literals (`1e21`) are refused** with a clear message. They never
   parsed; only the message changed.

Also new: functions as arguments (`fn` parameters), `for x in xs`, and clearer
diagnostics for `?:`, `for x of`, `for (x in)`, `for i in 0..3`. Fixed: the four
execution paths disagreed on overflow, string order, float text, float negation,
`chars` and `unwrap_or` on an error in the C backend, and `int()` of a huge float
crashed Cranelift binaries.

### Fixed: the four execution paths disagreed

A differential pass over arithmetic and printing found these; each now has a
test that runs the same program on the interpreter, Cranelift and C and
requires the same answer, or a refusal on all three.

- Cranelift wrapped on integer overflow (`9223372036854775807 + 1` printed
  `-9223372036854775808`) where the interpreter and C refused. It now refuses on
  `+`, `-`, `*`, unary `-`, and the smallest number divided by -1.
- The C backend compared strings wrongly (`"a" < "b"` was false). It now
  compares in byte order, like the interpreter.
- The C backend printed floats with 17 digits (`1 / 3` as
  `0.33333333333333331`). It now prints the shortest text that reads back as the
  same number, like the interpreter. The same applies to `midad build --native FN`.
- The C backend returned 0 for the smallest number `%` -1; it refuses with
  `integer overflow`, like the interpreter.
- The bytecode VM could not negate a float: `-3.9` stopped with "operator cannot
  combine int and float" while both native backends printed it.

Cost, measured: the Cranelift overflow checks slow a tight add, multiply and
remainder loop by about 50% (217 ms to 327 ms, median of 7 interleaved runs of
300 million iterations, one box). Cranelift numbers in BENCHMARKS.md were taken
before the checks and are not re-measured.

### Fixed in the C backend (found by the list, map, option and result diff cases)

`chars(s)` generated a call to a function that did not exist, so any program using it failed at link time; it now splits by Unicode character like the interpreter. `unwrap_or(Err(..), d)` returned `0` or an empty value instead of `d` on a string, number or float default; it now returns `d`. Both are covered by `four_paths.rs`. Backends may still decline a program at build time as unsupported (for example Cranelift for map `len`); the new tests allow that refusal but fail on a build that errors any other way.

### One runtime-error scheme on every path

A refused operation now looks the same on the interpreter, the C backend and Cranelift: the message core is identical (`integer overflow`, `division by zero`, `` `int`: not an integer ``, `` `int`: out of range ``, ...), native binaries print one line `midad runtime error: <message>` and exit with status 1 (the C backend used `mdx: ...` and 70; Cranelift aborted with a signal on some traps). The interpreter keeps its source-located diagnostic (R0001) and exit 1. `int()` of an out-of-range float crashed Cranelift binaries with SIGILL; it now refuses. `four_paths.rs` asserts the status, the line shape and the message on all three.

### Mixing number and float

`1 == 1.0`, `1 + 1.0` and `1 < 1.0` stay compile errors (E0230) on every path: midad has no implicit number-to-float conversion, and a silent one would be a rule to learn. The error now says to convert one side, for example `float(a) == b`.

### Better diagnostics for constructs midad does not have

Exponent literals such as `1e21` now say exponent notation is not supported and to write the number out; before, the error was a vague "expected `)`".

`c ? a : b` now says midad has no `?:` and shows the `if` form. `for x of xs`,
`for (x in xs)`, `for i in 0..3` and `for x in 3` each name what to write. One
bad line no longer produces a second, unrelated error: a failed `let` does not
turn every later use into "unknown variable", a value that fails to type-check
still binds its name, and a bad statement in `exec` no longer also reports "no
entry point".

### Functions as arguments

A parameter typed `fn` takes the name of a function: `twice(double, 3)`. There
are no closures and no function values. Each distinct function passed gets one
ordinary, separately type-checked copy of the callee before checking, so all
four execution paths run plain code and agree. Permissions stay static. Not
supported: storing, returning, `let`-binding or computing a function name, and
captured variables. New codes E0341 to E0346 and warning W009 (a function with a
`fn` parameter that is never called is not checked). Example:
`examples/function_refs.md`. Nothing that ran before changes: `fn` was not a
valid type name.

### Breaking: `/` is real division, and `idiv(a, b)` is integer division

`7 / 2` used to print 3. It prints 3.5 now, on every path. Integer division is
`idiv(a, b)`, which floors rather than truncating: `idiv(-7, 2)` is -4 and
`idiv(7, -2)` is -4, the same answers Python gives. A zero denominator is still
`division by zero`, and the one pair that cannot be divided, `idiv` of the
smallest number by -1, is `integer overflow`.

What to do: a `/` that meant an integer quotient becomes `idiv(a, b)`. A `/`
that wanted a real quotient keeps `/`, and its result is a `float`. `midad check`
warns `W008` at every `/` with two number operands, because that is exactly
where the old meaning was. `x /= 2` means `x = x / 2`, so on a `number` variable
it is now a type error rather than a silent integer divide.

Two examples changed with it: `examples/links-app/lib/store.md` (base32 decode,
which wanted integers) and `examples/inventory/report.md` (tax in whole units).

This also fixes a command bug found on the way: `midad run` and `midad build`
refused to run whenever any diagnostic existed, warnings included, so the
snake_case lints could stop a program from running. Warnings are advice now, and
only errors stop a run or a build.

### Added: `for x in xs`

A list is now walked without an index:

    let total = 0;
    for n in nums {
      total = total + int(n);
    }

`x` is one element of the list, so it is a list element like `at(nums, i)` and
needs the same cast before arithmetic or comparison. The loop is spelled out at
parse time as a `while` over a hidden index with `at`, which is why `break` and
`continue` work in it, why it runs on the interpreter, the bytecode VM, the C
backend and Cranelift, and why the index is advanced at the top of the body:
`continue` cannot skip it and spin forever. The list expression is evaluated
once, not once per iteration.

Nothing that parsed before parses differently.

## 0.1.0 - 2026-12-04

Summary: The first release of the language, in which a `while` loop whose bound is not a literal runs the number of times it should instead of zero.

### Fixed: a `while` loop whose bound was not a literal ran zero times

A top-level loop like

    let n = 3;
    let i = 0;
    while (i < n) {
      i = i + 1;
    }
    print(str(i));      // printed 0

printed `0` and exited with status 0. No diagnostic, no error, just a wrong
answer. The compiled path (`crates/midad-core/src/vm.rs`) recorded the jump
slot before emitting the loop condition, so patching the jump overwrote the
condition's first instruction. The loop then tested a value that was never
pushed, the value stack was empty, and the executor's `unwrap_or(false)` read
that emptiness as "condition is false" and left the loop.

What was affected: any `while` in a block the bytecode compiler accepted whose
condition was not `variable <op> literal`. `while (i < 3)` worked because it
takes the fused compare, and `while (i < len(xs))` worked because a call made
the block fall back to the tree walker. Loops inside functions were unaffected
for the same reason: a `return` made the compiler decline the block. That is
why the benchmark suite, which loops inside functions over literal bounds, never
saw it.

What to do: nothing, if you are on this commit or later. If you are on an
earlier one, upgrade; do not paper over it by rewriting the bound as a literal.

Two changes: the jump slot is now taken after the condition is emitted, and the
compiled path refuses an empty value stack with an internal error instead of
inventing `false`, because an invented value is what made a compiler bug look
like an answer. Six tests in `crates/midad-core/tests/runtime.rs` pin the bound
shapes (literal, variable, `const`, call, float, `<=`, `!=`, decrementing,
nested, and the same loop inside a function), plus the sibling conditions that
share the code path (`if`, `&&`, `||`).

### `get(map, key)` on a missing key returns `None`

`get` returned a null value for a key that was not there. It now returns an
empty option, which is what `docs/LLM-BRIEF.md` documented and what the C
backend already did, so the interpreter was the odd one out.

Why it matters: the obvious way to read an optional field failed.

    unwrap_or(get(get(req, "headers"), "x-user"), "anonymous")

gave null instead of `"anonymous"`, and the next `+` on it failed with
`operator cannot combine string and null`.

What to do:

- Reading a key you know is there needs no change: `get` still returns the value
  itself, not `Some(value)`.
- Reading a key that may be absent: `unwrap_or(get(m, "k"), default)`,
  `is_none(get(m, "k"))`, or `if let Some(v) = ...`.
- `is_null(get(m, "k"))` no longer holds; `is_null` still exists for the
  runtime's internal missing-value cases.

`unwrap_or`'s own semantics are unchanged: it replaces an empty option, not a
null.

### `html("NAME", {"k": v})` binds a template's holes

A template used to render in the caller's scope, so it could only be used where
its data happened to be named the same. The second argument binds names for the
holes, and the checker binds the map's literal keys so a misspelled hole is
`E0241` at check time. Old calls without a map still work.

### `before` blocks: middleware and per-request state

A `before` block runs on every matched request, in the same scope its route then
runs in, so what it declares is the request's state and a `return respond(...)`
in it answers the request. A `before` block in an imported file is refused
(`E0319`); a `before` block with no routes is `E0255`.

### A route can mount a handler: `route:GET /items api.list`

A library could not offer a route, because routes belong to the file that serves
them. It still does not decide what is served, but it can supply the code: the
fence names a function, the body is empty, and the function takes one `map` and
returns a `map`. `E0257` if the signature is wrong, `E0256` if there is no such
function, `E0173` if a route has both a handler and a body. A `before` block
still runs first.

### Imports carry namespaces

An imported file's declarations are reached through its `module:` name
(`money.total(...)`, `store.count`, `html("view.page")`), or an `as` alias. A
bare name that two files declare is an error, not a silent choice.

### The name

First version with a name. Before this the language was called `mdx`; the
frontmatter key `mdx: "0.1"` is still accepted.
