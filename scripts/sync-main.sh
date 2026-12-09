#!/usr/bin/env bash
# "main moved, resync": one command that puts the current branch back on top of
# origin/main, resolving the conflicts this repository always has.
#
# The rule since PR #139: a pull request does not touch the generated pages.
# docs/SCOREBOARD.md, docs/scoreboard-history.json and docs/READINESS-SCORE.md
# are written on main by a post-merge job, so a branch takes main's copy of all
# three and never runs the generators. CHANGELOG.md still conflicts whenever
# both sides added an entry under Unreleased, and the resolution is both sides.
#
#   ./scripts/sync-main.sh            # merge origin/main into the current branch
#   ./scripts/sync-main.sh --dry-run  # say whether it would do anything
#
# It does not run the test gates. Run them before you push, in the mode CI uses
# on a pull request, so the generated pages are checked the way CI checks them
# (not touched) instead of being compared against a generator a branch must not
# run:
#   MIDAD_GENERATED_CHECK=pr cargo test --workspace
#   cargo clippy --workspace --all-targets -- -D warnings
#   cargo clippy --release --workspace --all-targets -- -D warnings
#   python3 bench/examples_parity.py --check
#   cargo test -p midad --test docs_claims
set -euo pipefail

dry_run=0
for arg in "$@"; do
  case "$arg" in
    --dry-run) dry_run=1 ;;
    -h|--help) sed -n '2,22p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "sync-main: unknown argument: $arg" >&2; exit 2 ;;
  esac
done

root=$(git rev-parse --show-toplevel)
cd "$root"
branch=$(git rev-parse --abbrev-ref HEAD)
if [ "$branch" = "HEAD" ]; then
  echo "sync-main: detached HEAD; check out the branch you want to resync" >&2
  exit 1
fi
if [ "$branch" = "main" ]; then
  echo "sync-main: you are on main; check out the branch you want to resync" >&2
  exit 1
fi
if [ -n "$(git status --porcelain)" ]; then
  echo "sync-main: the tree is not clean; commit or stash first" >&2
  git status --short >&2
  exit 1
fi

# The pages a post-merge job owns on main.
PAGES="docs/SCOREBOARD.md docs/scoreboard-history.json docs/READINESS-SCORE.md"

# Fetch main without needing a key: the public URL works for a read.
if ! git fetch -q https://github.com/midadlang/midad.git main:refs/remotes/origin/main; then
  git fetch -q origin main || { echo "sync-main: could not fetch main" >&2; exit 1; }
fi
main=$(git rev-parse --short refs/remotes/origin/main)

if git merge-base --is-ancestor refs/remotes/origin/main HEAD; then
  echo "sync-main: $branch already contains origin/main ($main)"
  exit 0
fi
if [ "$dry_run" = 1 ]; then
  echo "sync-main: would merge origin/main ($main) into $branch"
  exit 1
fi

# A merge that stops on a conflict leaves MERGE_HEAD behind; any other failure
# is not ours to resolve.
if ! git merge --no-edit refs/remotes/origin/main; then
  if [ ! -e "$(git rev-parse --git-path MERGE_HEAD)" ]; then
    echo "sync-main: the merge failed without a conflict; stopping" >&2
    exit 1
  fi
fi

conflicted() { git diff --name-only --diff-filter=U; }

# Both sides of the changelog: each branch adds its entry under Unreleased, so
# the union is the correct resolution and neither entry is lost.
for log in CHANGELOG.md docs/CHANGELOG.md; do
if conflicted | grep -qx "$log"; then
  python3 - "$log" <<'PY'
import sys

path = sys.argv[1]
text = open(path, encoding="utf-8").read()
out, i = [], 0
while True:
    a = text.find("<<<<<<<", i)
    if a < 0:
        out.append(text[i:])
        break
    out.append(text[i:a])
    mid = text.find("=======", a)
    end = text.find(">>>>>>>", mid)
    nl = text.find("\n", end)
    ours = text[text.find("\n", a) + 1 : mid]
    theirs = text[mid + len("=======\n") : end]
    out.append(ours + theirs)
    i = nl + 1
open(path, "w", encoding="utf-8").write("".join(out))
PY
  git add "$log"
  echo "sync-main: $log kept both sides"
fi
done

# The generated pages are main's, conflict or not: a branch never carries its
# own copy of them.
git checkout refs/remotes/origin/main -- $PAGES 2>/dev/null || true
git add -- $PAGES 2>/dev/null || true

# Anything else is a real conflict between two changes and needs a person.
left=$(conflicted || true)
if [ -n "$left" ]; then
  echo "sync-main: these files conflict outside the known set; resolve them by hand:" >&2
  echo "$left" >&2
  exit 1
fi

# Nothing above is allowed to leave a marker behind; this is the gate that
# catches a conflicted file somebody did not know about.
if [ -x scripts/check-conflict-markers.sh ]; then
  scripts/check-conflict-markers.sh
fi

git add -A
if git diff --cached --quiet; then
  echo "sync-main: nothing to commit"
else
  git commit -q -m "Merge origin/main into $branch, taking main's copy of the generated pages"
  echo "sync-main: committed $(git rev-parse --short HEAD) on $branch"
fi

if [ -n "$(git status --porcelain)" ]; then
  echo "sync-main: the tree is still not clean:" >&2
  git status --short >&2
  exit 1
fi
echo "sync-main: $branch is on top of $main"
