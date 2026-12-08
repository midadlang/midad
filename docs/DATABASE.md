# The database layer: design

Status: SQLite is built in the interpreter (`db.open`, `db.query`, `db.exec`,
`db.close`, `db.begin`/`db.commit`/`db.rollback`, the `db:` grant, the row cap
and the injection tests). Everything else here is design: the C backend, PostgreSQL,
MySQL and the ODBC route. SQLite is first, then PostgreSQL and MySQL, then
others by feasibility. This note says what the surface is, what each
backend really costs, and what "secure" can and cannot mean, so the decisions are
made before the code instead of during it.

## 1. What it is for

`persist:` is one JSON document rewritten whole after every request
([SQLITE.md](SQLITE.md) explains where that stops working). A real project needs
several tables, a query that does not read everything, a write that cannot
interleave with another, and a schema that can change. That is this layer.

Non-goals: an ORM, a migration generator that reads your code, a query builder
with a fluent API, or a second SQL dialect. You write SQL. The layer carries it,
binds its parameters, and gives the rows back.

## 2. The surface

One shape, every backend:

    let conn = db.open("app.db");                     // or a DSN for a server
    let rows = db.query(conn, "select id, email from users where id = ?", [id]);
    let made = db.exec(conn, "insert into users (email) values (?)", [email]);
    let n = db.exec(conn, "update users set seen = ? where id = ?", [now, id]);

- `db.query(conn, sql, params)` answers a list of maps, one per row, keys as the
  columns are named. `db.exec(conn, sql, params)` answers the affected count.
- `params` is a list of strings, numbers, floats, booleans and null. Nothing else
  is accepted: a list or a map in `params` is an error naming the position, not a
  stringified value.
- A column that is SQL `NULL` comes back as the language's `null`: it prints
  `null`, `type_of` answers `null`, and `is_null` is true. That is not an empty
  option: an empty option (a key `get` did not find, a JSON null, a failed
  `hex.decode`) prints `None` and reports `option`. `db.close`, `db.begin`,
  `db.commit` and `db.rollback` answer `null` as well.
- `db.begin(conn)` opens a transaction (`begin immediate`) and `db.commit(conn)` /
  `db.rollback(conn)` end it. That is what is built: the transaction belongs to the
  connection, there is no separate handle, and a second `begin` or a `commit` with
  none open is SQLite's own error. A transaction still open when the connection
  closes is rolled back by SQLite. The `db.tx(conn)` handle form described
  originally is not built.
- A connection is a capability. The frontmatter grants it by name:

      permissions:
        db: ["app.db"]          # SQLite file
        db: ["postgres://…"]    # a server connection

  A program with no `db:` grant cannot open one, in the interpreter or in a
  compiled build, and the grant is checked before the call like `fs_read` is.

## 3. Parameterized only, and what that does and does not cover

There is no API that takes a query with values already in it. `db.query` takes
text and a list, and every driver binds the list through its own parameter
mechanism (`sqlite3_bind_*`, `PQexecParams`, `mysql_stmt_bind_param`). So a value
can never become SQL: that is the design, not a convention, and it is what makes
SQL injection through values impossible.

What that does **not** cover, and must not be papered over:

- **Identifiers cannot be bound.** A table name, a column name, an `ORDER BY`
  term and a `LIMIT` are not values in any SQL dialect. A program that builds
  them from user input is building SQL, and the layer will not stop it. The plan
  is a separate, checked API for the cases that need it (`db.sort(rows, "name")`
  over a column list the program declares), and the docs say plainly that string
  concatenation into `sql` is the one hole the layer leaves open.
- **Authorization is not the database's job.** Binding stops injection; it does
  not stop a program from letting one user read another user's row. That is
  application logic and every app has to get it right.
- **The database user's own permissions still apply.** The layer connects as the
  user the DSN names, with whatever rights that user has.

## 4. Backends, honestly

| Backend | License | How it would be reached | Feasibility |
| --- | --- | --- | --- |
| SQLite | Public domain | The amalgamation, compiled into the binary | First. No server, no network, no wire protocol, and it can be bundled with no license question |
| PostgreSQL | PostgreSQL License (permissive) | `libpq` through FFI, or the v3 protocol over a socket | Second. `libpq` can be linked; writing the protocol ourselves is a later option if a zero-dependency build matters |
| MySQL / MariaDB | `libmysqlclient` is **GPLv2**; `libmariadb` is **LGPL 2.1** | Prefer `libmariadb` | Third, and the license decides the route: linking the GPL client would make midad's binary GPL, which it is not. `libmariadb` avoids that, and it speaks the MySQL protocol |
| Oracle | OCI client libraries are **proprietary**, not redistributable | OCI through FFI, or ODBC | Last, and it can never be bundled: the user installs Oracle's client and grants it. Worth doing only when someone needs it, and the plan is ODBC first because one driver then covers more |
| SQL Server, others | ODBC driver per vendor | ODBC | Same route as Oracle: one generic driver, the vendor's driver installed by the user |
| MongoDB and other non-SQL stores | varies | not SQL | Out of scope for this layer: it is a SQL surface |

The honest summary: two backends can ship inside the binary (SQLite, and
PostgreSQL if `libpq` is static-linked), the rest depend on a client library the
user installs and whose license the user accepts. No promise of "all databases
bundled" is possible.

## 5. How it fits the backends of the language

The interpreter binds the fifteen `sqlite3_*` functions it needs through
`libloading`. A compiled program gets the same fifteen, loaded at run time with
`dlopen` from the system's SQLite (`libsqlite3.so.0`, `libsqlite3.so`,
`libsqlite3.dylib`, `sqlite3.dll`). Nothing links a database library, so a
program that never opens one is still a single static binary, and a machine
without the library gets a refusal that names it instead of a link error. The C
runtime's half is `mx_db_open`, `mx_db_close`, `mx_db_exec`, `mx_db_query`,
`mx_db_begin`, `mx_db_commit` and `mx_db_rollback` in
`crates/midad-native/src/c_runtime.h`, with the interpreter's error text and the
same 10,000-row ceiling.

Which backend answers `db.*` today:

| backend | `db.*` |
| --- | --- |
| interpreter | yes |
| C (`--backend c`, `--native-handlers`) | yes, one build flag `-ldl` on Linux |
| Cranelift and `midad-rt` (a Cranelift binary) | `db.open`, `db.exec`, `db.close`, `db.begin`, `db.commit`, `db.rollback`; `db.query` refuses by name |

`db.query` is the one call the typed path does not answer. It returns a list of
maps whose values are typed per column and per row, and the interpreter and the
C backend carry a value that keeps its tag; a Cranelift program is typed, so
there is nowhere to put a column whose type is only known at run time. It
refuses by name rather than answer something the interpreter would not have
answered, and typed collections are what makes the answer representable. A
program that needs to read rows back runs interpreted or on the C backend.

A transaction on the Cranelift path is the interpreter's transaction: `begin
immediate`, `commit`, `rollback`, SQLite's own errors under the call's own name,
and a transaction still open when the connection closes is rolled back by
SQLite. The two paths agree byte for byte, checked by
`a_transaction_agrees_on_every_path` in
`crates/midad-native/tests/four_paths.rs`; since a typed program cannot read the
rows back, that test checks the transaction with `db.exec`'s change count (the
row that was rolled back is gone, the one that was committed is there).

A parameter list written out at the call binds each value as its own type, so
`db.exec(conn, "insert into t (n, s) values (?, ?)", [7, "x"])` works on the
Cranelift path as it does on the others. A list held in a variable is one
element type, because a native list is, so a variable holding a number and a
string in one list is refused by name there.

## 6. Bounded memory

- `db.query` stops at 10,000 rows and refuses with an error that names the cap
  and says to add a `limit` or aggregate in SQL. Not built: the caller-set cap
  (`db.query(conn, sql, params, limit)`), streaming, a prepared-statement cache
  and a per-connection timeout.
- Parameters are copied into the driver's own buffers and released when the
  statement ends.
- Prepared statements are cached per connection, bounded by a count, because an
  unbounded statement cache is a leak with a nicer name.
- Every connection carries a timeout, and a query that exceeds it is cancelled
  through the driver's own cancel path, not by abandoning a thread.

## 7. Tests and fuzzing

- **Parity.** Every query shape runs against a real database and the answer is
  compared to the same query through the driver on the interpreter and through
  the C ABI, the way `four_paths.rs` compares the language.
- **Fuzzing.** What can be fuzzed is what midad writes: the parameter encoder,
  the row decoder (a column that arrives as text, blob, null, a number that does
  not fit an i64), the SQLite value round trip, and the ODBC layer if it is built.
  A client library's own wire protocol is not ours to fuzz, and the note says so
  instead of implying coverage we do not have.
- **Injection tests.** A table of hostile values (quotes, semicolons, comment
  markers, a NUL byte, invalid UTF-8, a 1 MB string) bound as parameters must
  round trip unchanged and must not change the statement's meaning.

## 8. Benchmarks

Same rules as everywhere else in this repo: one session, interleaved, medians,
the box's speed stated, and the same query set for midad, Go (`database/sql`) and
Node (`better-sqlite3` for SQLite, `pg` for PostgreSQL). What is comparable and
what is not: midad's compiled path pays a FFI boundary per query, Go and Node pay
their own driver boundary, and the row decoder is ours, so a difference in row
shaping is a difference in our code, not in SQLite.

## 9. What "secure" means here, and what it cannot

Covered by design: values can never become SQL; a connection is a named
capability checked before the call; identifiers that must be dynamic go through a
declared list; result sets are bounded; a connection has a timeout.

Not covered, and no claim is made: application authorization, secrets in a config
file or environment, TLS to a server (that is the driver's and the deployment's
job), the database's own access control, or the absence of bugs in SQLite, `libpq`
or any client library. "No vulnerabilities" is not a claim this project makes
about itself or its dependencies, and the security track in
[SECURITY.md](SECURITY.md) records what is verified and what is not.

## 10. Order of work

1. SQLite: open, parameterized query and exec, transactions, the capability
   grant, the C ABI, parity and injection tests. Built for the interpreter, the
   C backend and the Cranelift/`midad-rt` path, which answers every call except
   `db.query` (refused by name; see section 5).
2. Sessions and password hashing on top of the crypto builtins, so the demo can
   become an app with accounts.
3. PostgreSQL through `libpq`, same surface, same tests.
4. ODBC, which brings SQL Server and Oracle within reach when someone needs them.
5. MySQL through `libmariadb`, if the license route is acceptable to the owner.

## 11. How the driver reaches SQLite without a build dependency

Checked on the build box: `libsqlite3.so.0` is present, the development header is
not, and fetching a new crate is not possible here (crates.io answers 403 from
this sandbox). So the plan is not a bundled `rusqlite`: it is a small
hand-written binding to the roughly fifteen `sqlite3_*` functions this layer
needs, opened at run time through `libloading`, which midad already depends on for
`native:` FFI. That keeps the build free of a database dependency, lets a program
that does not use a database stay one static binary, and makes the failure mode
honest: no library present means `db.open` refuses by name instead of failing to
link. A bundled amalgamation is still the better answer for a distribution that
must not depend on the host at all, and it becomes possible as soon as the source
can be vendored into the repo.
