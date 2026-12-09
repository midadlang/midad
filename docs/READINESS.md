# Ready for a first real project?

The short answer, before the detail:

- **Ready today:** a JSON API or a server-rendered site over one JSON document,
  one writer, no per-user secrets.
- **Not ready:** anything with user accounts and passwords, or with a database
  that is more than one document.

The rest of this file says what works, what does not, and what each missing
piece would cost. Everything here was checked against the source, not recalled.
[LIMITS.md](LIMITS.md) is the long list of small limits; this file is the one
page about shipping a project.

## 1. What a real project gets today

Verified in the tree at the time of writing.

- **HTTP.** `route:METHOD /path handler` blocks; the request map carries
  `method`, `path`, `params`, `query`, `headers`, `body` and `raw`. `respond(status, body, headers)`
  sets extra response headers, `respond_html(status, body)` sends HTML, and a
  handler that fails answers 500 instead of taking the server down. Bodies over
  the limit get 413.
- **Routing cost.** Named route handlers are compiled to C and called through
  the request arena by default; `--no-native-handlers` runs them interpreted. On the 4-key route a compiled handler is faster than the Go
  server doing the same thing (117 us against 129 us per request) and on the full
  route it is 1.48x faster than Go, 1.83x faster than Node. Numbers and method in
  [../BENCHMARKS.md](../BENCHMARKS.md).
- **HTML.** `html:NAME` blocks: indentation is the nesting, `{{ expr }}` escapes,
  `{{! expr }}` does not, `if`/`else` and `for` work inside a template, and all
  backends render the same bytes.
- **Static files.** `static: "./dir"` serves a directory for every path no route
  matched.
- **Multi-file projects.** `imports:` plus `module:` names, `midad.toml` for the
  entry, permissions per file that never flow into an import.
- **Time.** `time.now()` (epoch milliseconds), `time.iso`, `time.date`,
  `time.parse`, `time.add_days`. UTC by default, and the two renderings take a
  fixed offset such as `"+02:00"`. `time.zone` and `time.parse_zone` read a
  named zone from the machine's IANA database and refuse a name it does not
  have; see [TIME.md](TIME.md).
- **JSON.** `json.parse`, `json.stringify`, `json.at`, `json_get`.
- **Persistence.** `persist:` names one file; the `state` block is loaded at
  startup and written back after every request with write-then-rename.
- **Integer safety.** Checked arithmetic in every backend; overflow is a clean
  error, never a wrong number.
- **Deployment.** One static binary: the musl target, 3.5 MB, which is smaller
  than the 11.4 MB linux x86_64 release binary because musl links statically and
  strips what the gnu build keeps. No runtime to install. Plain
  HTTP on the socket; put a proxy in front for TLS. [vps-deploy.md](vps-deploy.md)
  has the steps.
- **Concurrency.** `MIDAD_WORKERS` runs that many interpreter instances, each
  behind its own mutex. A request that finds every instance busy gets 503; a slow
  handler is moved to the blocking pool so the server keeps accepting.

## 2. What a site with a database and auth needs

| Need | Today | Gap |
| --- | --- | --- |
| Random tokens (sessions, CSRF, reset links) | Built: `random.hex(n)` from the kernel, 32 bytes for a session id | Done |
| Password hashing (argon2, bcrypt, pbkdf2) | Built: `crypto.pbkdf2_sha256` (published vectors) with `lib/midad-web/passwords.md` on top: salted, iteration count stored with the hash, 600,000 by default | Done, and rate limiting is still the app's job |
| Sessions and cookies | Built, and demonstrated: `lib/midad-web/session.md` reads one cookie out of the `Cookie` header (`cookie`), writes one (`set_cookie`, `HttpOnly` and `max_age` included), signs the session id with `crypto.hmac_sha256` (`sign`, `verify`) and checks expiry (`fresh`), and `examples/signin` is the whole route end to end: sign-up, sign-in, `GET /me` and a signed-out `303` to the form | Done |
| A database | SQLite works in the interpreter and in a C-backend build (`midad build --backend c`, `--native-handlers`): `db.open`/`db.query`/`db.exec`/`db.close` and `db.begin`/`db.commit`/`db.rollback`, parameters bound and never interpolated, a `db:` grant, a 10,000-row cap, the injection tests in `crates/midad-core/tests/db.rs` and a differential test that runs one program on both paths and compares the output line for line. A Cranelift build answers `db.open`, `db.exec`, `db.close`, `db.begin`, `db.commit` and `db.rollback` through the runtime archive, with the interpreter's error text, and `db.query` refuses by name because a typed program has no dynamic value for a row. No migrations, no server backends yet ([DATABASE.md](DATABASE.md)) | Large, and now started |
| Concurrent writers | A program with a `state:` block is served by exactly one interpreter, so two requests never write at once; a program without one keeps nothing between requests and gets one interpreter per core. Two server processes on the same SQLite file are still the app's problem | Follows the database |
| Records | No structs, records or enums; a map with string keys is the only record. Lists are untyped, so `at(list, i)` needs `int()`/`str()` before it is arithmetic | Friction, not a wall |
| Templates | No partials, includes or layout inheritance: every page is one full template. No whitespace control | Friction |
| Request logs and request ids | Built: `MIDAD_REQUEST_LOG=1` writes one stderr line per request (method, path without the query, status, milliseconds, id) and the response carries `x-request-id`. Off by default | Done |
| Metrics and health | Health is a route you write; there is no metrics surface | Small |
| Photo upload | Built: a multipart part reaches the route as a handle and `upload(part, path)` writes it under the program's `fs_write` grant, the same check `fs.write` gets; `examples/signin` takes a photo and serves it back, and `crates/midad-cli/tests/serve_multipart.rs` holds a non-UTF-8 payload to a byte-for-byte round trip | Done for one file per request, with the 1 MiB body cap as the real ceiling and no streaming |
| Email (signup verification, password reset) | `http_post` calls a provider's HTTP API, so a reset email can be sent from the app. SMTP is not built, and there is no queue or retry around the call | Small |
| Schema changes | No migrations; the JSON shape is whatever the program wrote | Follows the database |
| Tests | No test framework in the language: `midad check`, `midad fmt` and running the program. The parity suites are Rust-side, inside this repo | Friction |
| TLS | Not in the server; terminate at a proxy | None, by design |

## 3. Two project shapes

**Ready today.** A single-tenant JSON API or server-rendered site whose state
fits one JSON document, with one writer and no user passwords: an internal tool,
a dashboard over a file, a form collector, a small public site with a database
of one table. Accounts on SQLite are now a shape you can copy rather than a
plan: `examples/signin` is one folder, it runs with `midad run .` from inside
it, and its README-length header is the curl sequence that proves each route.

**Not ready.** Multi-user accounts with passwords, anything that queries across
several collections, anything with two writers at once, and anything that has to
send email to a user. That is most "real first projects", which is why the answer
to "when" is not "now".

## 4. What it would take

Estimates, not measurements. Each one assumes the existing discipline: the
feature lands in the interpreter and the C backend together with a parity test,
`midad check` and `clippy -D warnings` clean, and the docs updated in the same
sprint. The unit of work is the same one `time.*` and `json.*` used.

| Work | Estimate | Why |
| --- | --- | --- |
| `random.bytes(n)` | half a day | The one piece of that row that is not built: `random.hex(n)` answers hex of `n` bytes, and nothing needs the raw bytes yet |
| Request logging and request ids | 1 day | One middleware point in the server, one env var for the format |
| SQLite | 1-3 weeks | Either buffer support in `native:` FFI plus a connection pool that is safe across workers, or a dedicated builtin API. Transactions, WAL, migrations, and a decision the owner has to make first ([SQLITE.md](SQLITE.md)) |

Built since this list was written: `http_post`, `crypto.sha256`,
`crypto.hmac_sha256`, `crypto.pbkdf2_sha256`, `hex.encode`, `hex.decode` and
`random.hex`, and the two
pieces above them — cookie and session helpers (`lib/midad-web/session.md`) and
password hashing (`lib/midad-web/passwords.md`) — so the account route is
documented in the framework rather than planned here.

So: the two rows that were blocking for accounts are built, and SQLite answers
queries in the interpreter. What is left before a real first project is the
route that signs someone in, cookies read back, and the database available to a
compiled handler: days, not weeks. The server backends (PostgreSQL, MySQL, ODBC)
are still weeks and still start with a decision.

The uncertainty is real and it is mostly in two places: every builtin is written
twice and checked against a parity suite, so a builtin that looks like half a day
is often a day and a half; and SQLite is a design question before it is an
implementation question, so its upper bound is soft. The lower bounds assume
nothing unexpected in the C runtime, which has been the source of every hard bug
in this project so far (the reference-counting double free, the arena reset in
the wrong function).
