#!/usr/bin/env bash
# Fail if a tracked file carries a merge conflict marker.
#
# This exists because a conflicted JSON file was once committed with its markers
# intact: the merge resolved the files everyone remembered, a generator's output
# was silenced, `git add -A` took everything, and the page shipped broken while
# looking fine. The markers are cheap to detect and nothing in this repository
# legitimately contains them.
#
#   ./scripts/check-conflict-markers.sh          # exit 1 and list the hits
#
# `<<<<<<<` and `>>>>>>>` are always a conflict. A bare `=======` at column zero
# is flagged only in a file that also has one of the other two, because a line of
# equals signs is a legal Markdown setext heading and docs/ is full of them.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

fail=0

# git grep only looks at tracked files, which is what ships.
while IFS= read -r hit; do
  [ -n "$hit" ] || continue
  echo "conflict marker: $hit" >&2
  fail=1
done < <(git grep -n -I -E '^(<<<<<<<|>>>>>>>)' -- . || true)

# The separator line, only where it cannot be a setext heading.
while IFS= read -r file; do
  [ -n "$file" ] || continue
  if git grep -q -I -E '^(<<<<<<<|>>>>>>>)' -- "$file"; then
    git grep -n -I -E '^=======$' -- "$file" >&2 || true
    fail=1
  fi
done < <(git grep -l -I -E '^(<<<<<<<|>>>>>>>)' -- . || true)

if [ "$fail" = 1 ]; then
  echo "check-conflict-markers: resolve the files above and commit again" >&2
  exit 1
fi
echo "check-conflict-markers: no markers in the tracked tree"
