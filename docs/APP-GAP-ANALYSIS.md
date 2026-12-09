# A Facebook-shaped app on midad: the gap analysis

The question this page answers is one sentence long: **could someone build a
real multi-user web app in midad today, and if not, what exactly is missing?**

The target is deliberately ordinary rather than Facebook itself: an app with
sign-up and sign-in, sessions, posts, a feed of other people's posts, an image
upload, and a database behind it, serving several users at once from one server.
Every row below was checked against the tree, not remembered: the builtin
coverage comes from the measured table in [BUILTIN-SUPPORT.md](BUILTIN-SUPPORT.md),
which is the only page that states those counts, and the caps come from
[LIMITS.md](LIMITS.md) and [READINESS.md](READINESS.md).

The size column is a working estimate in days for one person who knows this
tree, and it is an estimate, not a measurement. The last column says whether the
freeze that runs until 1.0 covers the work.

## The rows

| Capability | What exists today, and where it is written down | What is missing, precisely | Size | Freeze |
| --- | --- | --- | ---: | --- |
| Sign-up | `crypto.pbkdf2_sha256` with published vectors, salted, iteration count stored in the hash string (`pbkdf2-sha256$<iterations>$<salt>$<hash>`); the format and the code are in [../lib/midad-web/passwords.md](../lib/midad-web/passwords.md). [../examples/signin](../examples/signin) is the whole flow in one file | Nothing for a single server. No email verification, no password reset, no account lockout: each needs a way to send mail or a rate limit, both listed below | 0 | none |
| Sign-in and the signed-in state | The route, the `/me` page and the `303` to `/signin` for a signed-out request are in [../examples/signin](../examples/signin); the cookie the program sets itself is `lib/midad-web/session.md`, which reads the `Cookie` header, signs `sid.signature` with `crypto.hmac_sha256`, checks its age, and writes `HttpOnly; SameSite=Lax` plus `Secure` when asked | A signed cookie cannot be revoked before it expires, so "sign out everywhere" and "ban this account now" do not exist. There is no server-side session table, no session list per user, and no CSRF token: `SameSite=Lax` is the only cross-site defence | 2-3 | blocks |
| Posts and a feed | `db.open` / `db.exec` / `db.query` / `db.begin` / `db.commit` / `db.rollback` over SQLite, parameters bound and never interpolated, a `db:` grant decided on real paths, a 10,000-row cap on one query ([DATABASE.md](DATABASE.md), [LIMITS.md](LIMITS.md)) | SQLite only: PostgreSQL and MySQL are designed in `DATABASE.md` and not built. No prepared-statement cache, no per-connection timeout, no caller-set row cap, no `db.tx` callback. Identifiers still cannot be bound, so a column name built from input is still a name built from input | 0 | none |
| A database on the fast path | `db.*` runs in the interpreter, in a C-backend build, and in a Cranelift build for `db.open`, `db.exec`, `db.close`, `db.begin`, `db.commit` and `db.rollback`; [BUILTIN-SUPPORT.md](BUILTIN-SUPPORT.md) measures the seven, with `db.query` still `no, refused` on Cranelift | `db.query` is the hole: it answers a list of maps typed per column, and the typed path has no dynamic value for it, so a program that reads rows back still runs interpreted or on the C backend. A program that only writes, or checks its writes by change count, runs compiled. Typed collections are what closes it | 3-5 | blocks |
| Schema changes | Nothing. The schema is whatever the program's first statement created | No migrations, no version table, no down path. A deployed app that adds a column has to say so by hand in SQL, and there is no record of which statements have already run | 3-5 | blocks |
| Image upload | `upload(part, path)` writes a multipart file part under the `fs_write` grant; the part is a handle that dies with its request ([LIMITS.md](LIMITS.md) §Uploads, shipped in 0.4.0) | Both compiled backends refuse `upload` by name, so uploads are interpreter-only. A body over 1 MiB is a 413 before the route runs and there is no streaming, which is a profile picture and not a photo album. Nothing resizes, re-encodes, strips EXIF or makes a thumbnail: there is no image codec in the runtime and no FFI route to one today | 4-6 for compiled uploads, 5-7 more for image work | blocks |
| Serving more than one user at a time | The HTTP server runs one interpreter instance per core, each behind its own mutex, and answers 503 when every instance is busy; a `state:` block or native handlers collapse it to one instance ([LIMITS.md](LIMITS.md) §Concurrency) | `par` is the only parallel construct: no threads, no channels, no atomics, no locks, no `async`. A program with shared state runs on one instance, so a feed app with a `state:` cache is single-threaded. No speedup has been measured on more than one core | 10+ | blocks |
| Sending mail | `http_post(url, body, content_type)` reaches a provider's HTTP API (0.4.0) | No SMTP, no queue, no retry, no bounce handling: a failed verification mail is a failed sign-up, and the route holds the request while the provider answers | 2-3 | blocks |
| Abuse control | Nothing in the tree | No rate limit, no per-IP or per-account counter, no captcha hook, no request-size or login-attempt policy beyond the body caps in `LIMITS.md`. `READINESS.md` already says rate limiting is the app's job | 1-2 | blocks |
| Search | SQL `like` through `db.query` | No full-text index in the surface, and whether the bundled SQLite carries FTS5 is not stated anywhere in the tree, so it would have to be measured before it could be claimed | 1-2 | blocks |
| Background work | Nothing | No queue, no scheduler, no worker process. Anything slow happens inside a request | 5-8 | blocks |
| Libraries and packages | Vendoring: copy the files in and import them, as [cookbook.md](cookbook.md) shows and [../lib/midad-web](../lib/midad-web) itself is built | No package manager and no registry, by decision rather than oversight: [LIMITS.md](LIMITS.md) opens with "imports exist, a package manager does not". A real app means copying a framework into the repo and owning it | by decision | none |
| Deploying it | [vps-deploy.md](vps-deploy.md): one binary, a proxy in front, a directory grant for the database and the uploads | A native build cannot serve HTTP, so the process on the VPS is the interpreter. No metrics surface and no tracing: `READINESS.md` says health is a route you write | 2-3 | blocks |
| Memory under load | The C runtime counts references and frees what it made, and the Cranelift backend frees a loop body since 0.2.5 ([MEMORY.md](MEMORY.md)) | A native server keeps the memory its largest request took: a per-call arena is reset, not freed, so one 70 MB request leaves the process 70 MB heavier for as long as it runs | — | none |

## The honest paragraph

A Facebook-shaped app cannot be built on midad today, and the reason is not one
missing piece. The parts a small single-server app needs are there and they are
proven end to end: hashed passwords, a signed session cookie, SQLite with bound
parameters, routes in one Markdown file, and an upload that lands on disk. What
is missing is everything a multi-user service needs around them: sessions that
can be revoked, schema changes that can be applied to a running database, mail
that survives a provider outage, a rate limit, search, background work, and a
server that uses more than one core for a program that keeps state. On top of
that, the two capabilities a photo-sharing app leans on hardest, uploads and
reading rows back out of the database, are the two the compiled backends still
refuse, so the honest version of the speed claim does not reach this kind of app
yet.

The shortest path that makes one real app possible, in order: one app in one
file that does sign-up, sign-in, a post, a feed and a profile picture, running
interpreted, so the gaps are found by building rather than by reading; then
`db.query` on Cranelift, which needs typed collections; then migrations; then
uploads on the compiled backends. Nothing on this page is a
plan, a promise or a date. It is the distance between where the tree is and one
concrete target, measured against the tree.
