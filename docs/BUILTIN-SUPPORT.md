# Builtin support by backend

Measured, not read off the source. For every builtin the interpreter dispatches
(`call_other` in `crates/midad-core/src/runtime.rs`) one minimal program was
written, run interpreted, built with `--native-all` (the C backend, with its
documented fallback to Cranelift), and built with `--native-all --backend
cranelift` (Cranelift, no fallback), then run.

## The count

This table is the only place in the tree that states how many builtins each
backend covers. Every other page links here instead of restating a number, and
`crates/midad-cli/tests/builtin_support_counts.rs` recounts the table and fails
if these rows disagree with it.

| measured | count |
| --- | ---: |
| builtins in the table | 89 |
| C builds | 68 |
| C refuses by name | 17 |
| C refuses, Cranelift builds (the documented fallback) | 4 |
| Cranelift builds | 58 |
| Cranelift refuses by name | 31 |
| cells that are a probe error rather than an answer | 0 |

How to read a cell:

- `ok`: the interpreter ran the program and printed what it was asked for.
- `yes`: the program built and ran.
- `no, refused`: the build refused the construct by name.
- `no in C, Cranelift yes`: the C backend refused the program by name and
  `--native-all` built it with Cranelift instead, which is the documented fallback.
- `probe refused by the checker`: not a verdict, an error in the probe. The
  language refused the probe program itself, so no backend was ever reached, and
  the cell carries the compiler message instead of a result. There are none in
  this table: every builtin has a minimal program the checker accepts, including
  `db.commit` and `db.rollback`, whose probe opens a database and begins a
  transaction first. A cell that carries a compiler message is a probe error, and
  the count above counts those cells; if one appears, the probe is wrong rather
  than the backend.

The check column is the permission that applies in the interpreter, from
`capability()` in `crates/midad-core/src/check.rs` and the run-time check at the
call site. `none` means no grant is needed in any backend.

| builtin | interpreter | Cranelift | C | check |
| --- | --- | --- | --- | --- |
| `ends_with` | ok | yes | yes | none |
| `Err` | ok | yes | yes | none |
| `lines` | ok | yes | yes | none |
| `Ok` | ok | yes | yes | none |
| `Some` | ok | yes | yes | none |
| `abs` | ok | yes | yes | none |
| `at` | ok | yes | yes | none |
| `at_or` | ok | yes | yes | none |
| `ceil` | ok | yes | yes | none |
| `chars` | ok | yes | yes | none |
| `contains` | ok | yes | yes | none |
| `crypto.hmac_sha256` | ok | yes | yes | none |
| `crypto.pbkdf2_sha256` | ok | no, refused | no, refused | none |
| `crypto.sha256` | ok | yes | yes | none |
| `db.begin` | ok | yes | yes | none |
| `db.close` | ok | yes | yes | none |
| `db.commit` | ok | yes | yes | none |
| `db.exec` | ok | yes | yes | none |
| `db.open` | ok | yes | yes | `db` plus the run-time path check |
| `db.query` | ok | no, refused | yes | none |
| `db.rollback` | ok | yes | yes | none |
| `del` | ok | yes | yes | C copies on every call, so `m = del(m, ...)` stays quadratic there (see [SPEC.md](SPEC.md)) |
| `env.get` | ok | no, refused | no, refused | `env` |
| `eval_source` | ok | no, refused | no, refused | `eval` |
| `float` | ok | no, refused | yes | none |
| `float.fixed` | ok | yes | yes | none |
| `float.parse` | ok | no, refused | yes | none |
| `float_or` | ok | no, refused | yes | none |
| `floor` | ok | yes | yes | none |
| `fs.read` | ok | no, refused | no, refused | `fs_read`, run-time path check |
| `fs.write` | ok | no, refused | no, refused | `fs_write`, run-time path check |
| `get` | ok | yes | yes | none |
| `has` | ok | yes | yes | none |
| `hex.decode` | ok | no, refused | yes | none |
| `hex.encode` | ok | no, refused | yes | none |
| `html` | ok | yes | yes | none |
| `http_get` | ok | yes | no in C, Cranelift yes | `net` |
| `http_post` | ok | yes | no in C, Cranelift yes | `net` |
| `idiv` | ok | yes | yes | none |
| `int` | ok | yes | yes | none |
| `int.parse` | ok | no, refused | yes | none |
| `int_or` | ok | no, refused | yes | none |
| `is_err` | ok | yes | yes | none |
| `is_none` | ok | yes | yes | none |
| `is_null` | ok | no, refused | yes | none |
| `is_ok` | ok | yes | yes | none |
| `is_some` | ok | yes | yes | none |
| `join` | ok | yes | yes | none |
| `json.at` | ok | no, refused | no, refused | none |
| `json.parse` | ok | no, refused | no, refused | none |
| `json.stringify` | ok | yes | yes | none |
| `json_get` | ok | yes | yes | none |
| `keys` | ok | yes | yes | none |
| `len` | ok | yes | yes | none |
| `lower` | ok | yes | no in C, Cranelift yes | none |
| `max` | ok | yes | yes | none |
| `min` | ok | yes | yes | none |
| `print` | ok | yes | yes | none |
| `push` | ok | yes | yes | none |
| `put` | ok | yes | yes | C copies on every call, so `m = put(m, ...)` stays quadratic there (see [SPEC.md](SPEC.md)) |
| `random.hex` | ok | no, refused | yes | none |
| `read_file` | ok | yes | yes | `fs_read`, run-time path check |
| `remove_at` | ok | no, refused | yes | none |
| `replace` | ok | yes | yes | none |
| `respond` | ok | no, refused | yes | none |
| `respond_html` | ok | no, refused | yes | none |
| `round` | ok | yes | yes | none |
| `set_at` | ok | yes | yes | none |
| `sort` | ok | no, refused | no, refused | none |
| `sort_by` | ok | no, refused | no, refused | none |
| `split` | ok | yes | yes | none |
| `starts_with` | ok | yes | yes | none |
| `str` | ok | yes | yes | none |
| `substr` | ok | yes | yes | none |
| `time.add_days` | ok | no, refused | no, refused | none |
| `time.date` | ok | no, refused | no, refused | none |
| `time.iso` | ok | no, refused | no, refused | none |
| `time.now` | ok | no, refused | no, refused | none |
| `time.parse` | ok | no, refused | no, refused | none |
| `time.parse_zone` | ok | no, refused | no, refused | none |
| `time.zone` | ok | no, refused | no, refused | none |
| `trim` | ok | yes | yes | none |
| `type_of` | ok | no, refused | yes | none |
| `unwrap_or` | ok | yes | yes | none |
| `upload` | ok | no, refused | no, refused | `fs_write`, run-time path check; the part handle is live only inside the request that carried it |
| `upper` | ok | yes | no in C, Cranelift yes | none |
| `url_decode` | ok | yes | yes | none |
| `url_encode` | ok | yes | yes | none |
| `write_file` | ok | yes | yes | `fs_write`, run-time path check |

## Limits of this table

- `yes` means the probe built and ran with the arguments it used, not that every
  overload or value type is covered.
- `http_get` in a native build enforces the `net` grant when the program is built,
  not when it runs, and that is measured, not assumed. A program with no `net` grant
  is refused by the checker before any backend runs: `E0300: http_get on
  "https://example.com/" is not permitted: missing net permission`, the same for
  `--native-all` and for `--native-all --backend cranelift`, so no binary is made
  and no request goes out. A computed URL needs `net: ["*"]`, and a native build
  refuses `net: ["*"]` by name: `a native build cannot enforce net: ["*"]: grant
  exact paths or hosts, or run the program interpreted`. So a native program can
  only carry a literal URL that was checked against the grant when it was built,
  and there is no run-time table because there is nothing left to check. The
  interpreter with `net: ["*"]` makes the request.
- The C backend has no run-time `db` grant check of its own: `mx_db_open` in
  `c_runtime.h` opens the path it is given. What covers it is refusal: a native
  build refuses a directory grant for `db` by name, and the static checker refuses
  a literal outside the grant. Directory grants for `fs_write` are refused the same
  way by both native backends.
- The native columns say whether the program builds, not which grant it enforces at
  run time. Only the check column names the interpreter permission.
