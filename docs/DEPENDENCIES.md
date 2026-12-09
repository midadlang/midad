# Dependencies without a registry

midad has no registry and no package manager. `imports:` joins the files of one
program, and a dependency is a directory of `.md` files copied into the project
with `midad vendor`. That copy is a real dependency the moment someone else has
to build the project, so it is recorded: `midad vendor` writes `midad.lock` at
the project root with the source, the version and the sha256 of every file, and
`midad check` refuses a copy that no longer matches it.

What this page does not describe is a registry. There is no package name, no
version resolution, no publishing and no transitive graph: you vendor the
directories you import, one at a time, and the lockfile says what you got.

## What a dependency is

- A directory of `.md` files. Vendoring is flat: the files at the top of the
  directory are copied, and nothing below it. A library whose files import each
  other by relative path keeps those paths.
- Or a git repository at a ref: a URL source is cloned at the version you name,
  and the commit it resolved to is recorded.
- It is copied into the project, conventionally under `vendor/` or `lib/`, and
  the entry file imports it by path.

## Vendoring

```console
$ midad vendor ~/src/midad-web --into lib/web --version v0.7.0
4 files vendored into lib/web from ~/src/midad-web
lib/web recorded in midad.lock at version v0.7.0
```

Without `--into` the copy goes to `lib/<name of the source>`. The command does
three things:

1. Copies the `.md` files.
2. Writes `lib/web/.vendor`, the copy's own fingerprint: the source and one FNV
   hash per file. A copy that nothing records is still checked against this, as
   the `W003` warning `midad check` has always printed.
3. Records the copy in `midad.lock`, the project's record, which is stricter.

A copy that does not land inside a project (no `midad.toml` at or above it) has
no lockfile to be part of. `midad vendor` says so rather than inventing one:
the copy keeps `.vendor`, and running the command from a project records it.

## `midad.lock`

```text
# midad.lock: written by `midad vendor`; commit it, and do not edit it by hand.
# One block per vendored dependency: where it came from, which version, and the
# sha256 of every file copied. `midad check` refuses a copy that does not match.

[[dependency]]
into lib/web
source ~/src/midad-web
version v0.7.0
commit 9f2c1ab3d1e0c1f4b7a2e8d6c5b4a39281716051
hash sha256:5c1e...
file layout.md sha256:3f0a...
file view.md sha256:9c11...
```

| Line | What it is |
| --- | --- |
| `into` | Where the copy lives, relative to the project root. A path outside the project is refused: a copy that does not travel with the project is not a dependency. |
| `source` | Where it came from: a directory path as you typed it, or a URL. |
| `version` | What the copy claims to be. `--version` if you gave one; otherwise `git describe --tags --always --dirty` when the source is a git work tree; otherwise the commit when the source is a URL; otherwise the word `unversioned`. |
| `commit` | Present when the source is a git repository. A tag can move; a commit cannot, so this is the line that proves what you have. |
| `hash` | The sha256 of the file list below it: one `<hash>  <name>` line per file, in order. The lockfile therefore checks itself: an edited file hash without the matching `hash` line is caught. |
| `file` | One per file copied: its name and the sha256 of its bytes. |

The format is one fact per line, sorted, because this file is read in a diff as
much as by `midad check`. It is not TOML or YAML: it is written by one command
and read by another, and a parser that cannot be surprised by a document is
worth more here than a format that can hold one.

## What `midad check` refuses

`midad check` reads `midad.lock` and compares it with the copy. Each of these is
an error, and the command exits 1:

- a file whose bytes do not match its `file` line, naming the file and both
  hashes;
- a file the lockfile lists that is missing from the copy;
- a `.md` file in the copy that the lockfile does not list;
- a directory the lockfile records that is not there;
- a lockfile whose `hash` line disagrees with its own `file` lines, which means
  someone edited it by hand.

The refusal is `E0405`. It is a project-level error with no place in a file, so
it is reported with the copy's path, the code and the command that repairs it,
and in `check --json` it appears in `diagnostics` with `"code": "E0405"`,
`"file"` naming the copy, a `null` position, and `"fix"` carrying the command. It
counts toward `summary.errors` and toward `ok: false`. `midad explain E0405`
prints the row.

## `midad vendor --update`

```console
$ midad vendor --update lib/web            # one dependency
$ midad vendor --update                    # every dependency in midad.lock
$ midad vendor --update lib/web --version v0.8.0
```

`--update` re-reads a dependency from its recorded source at its recorded
version, and writes the lockfile with what it found:

- A file the source changed is copied and its hash rewritten; a file the source
  no longer has is deleted from the copy, because the directory is the
  dependency, not a pile of files.
- A file someone edited in the copy is put back the way the source has it, and
  the command says which file, so the edit does not vanish silently.
- The lockfile is rewritten only when something changed. With nothing to do the
  command says the dependency is up to date and leaves the file alone.
- `--version` moves the dependency to a different version, and that is the only
  way the version changes: `--update` never renames a version on its own.

### When the remote content changed under the same version

This is the case a lockfile exists for, so it is the case to be loud about. A
tag can be moved, a branch can be rewritten, and a directory you vendor from can
be edited without its version changing. `--update` takes the new bytes, because
that is what an update is, and warns:

```console
$ midad vendor --update lib/web
lib/web: 1 changed, 0 added, 0 removed (source https://example.test/web, version v1.0.0)
  changed  lib/web/view.md  sha256:3f0a... -> sha256:9c11...
midad.lock updated
warning: lib/web changed under the same version v1.0.0: the version no longer names one content. Pass `--version <new>` to record a different one
```

The evidence stays in the lockfile: for a git source the `commit` line changes
even though `version` did not, so the next person to read the diff sees exactly
what moved. Nothing is silently re-pointed and nothing is silently accepted: the
hash and the commit are both on the record.

## Sources and versions

A source is a URL when it starts with `http://`, `https://`, `ssh://`,
`git://`, `file://`, or `git@`. A URL is fetched with `git`: `midad vendor`
clones the ref named by `--version` into a temporary directory, copies the `.md`
files, records `git rev-parse HEAD`, and deletes the clone. Without `--version`
the default branch is used and the version recorded is the commit.

Anything else is a directory on this machine, used as it is. A relative path in
the lockfile is resolved from the project root first, so `--update` works from
any directory in the project.

`git` is a dependency of a URL source, not of midad: a project that vendors only
from directories never runs it, and a machine without git refuses a URL source
with the message git printed.

## What is deliberately not here

- **No registry, and no publishing.** There is nowhere to publish to and no
  name to claim. That is a product decision, not an oversight.
- **No resolution.** Nothing picks a version for you, orders dependencies, or
  handles a transitive graph. If a library needs another library, you vendor
  that one too and record it too.
- **No semver ranges.** A version is a string you assert and the lockfile
  records; `--version` is how it changes.
- **No signature.** The hashes catch drift and a changed copy. They do not
  defend against someone who can write both the files and the lockfile; see
  [SECURITY.md](SECURITY.md) for what the runtime does and does not promise.

## Where it lives

`crates/midad-cli/src/lockfile.rs` is the format, `crates/midad-cli/src/vendor.rs`
is `vendor`, `--update` and the check's audit, and
`crates/midad-cli/tests/vendor_lock.rs` runs all of it through the binary,
including a git source whose tag moves under the same version.
