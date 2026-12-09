#!/bin/sh
# Run the web client's tests against the framework's own demo app.
#
#   sh lib/midad-web/tests/run.sh
#   MIDAD=target/release/midad sh lib/midad-web/tests/run.sh
#
# The client needs something to talk to, so this starts the demo (`midad run .`
# from lib/midad-web, which listens on 127.0.0.1:8796), waits for it, runs
# tests.md against it, and stops it again. The program prints "failures: N" as
# its last line, so the only thing this script adds is the exit code: anything
# but zero failures is a failed build, and a runtime error in the program already
# exits non-zero and stops the script here.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
start=$(pwd)
cd "$here/.."

if [ -z "${MIDAD:-}" ]; then
  for candidate in ../../target/release/midad ../../target/debug/midad; do
    if [ -x "$candidate" ]; then
      MIDAD="$candidate"
      break
    fi
  done
fi
if [ -z "${MIDAD:-}" ]; then
  MIDAD=$(command -v midad || true)
fi
if [ -z "${MIDAD:-}" ]; then
  echo "error: no midad binary found; set MIDAD=/path/to/midad" >&2
  exit 1
fi

# A relative MIDAD was meant from where the caller stood, not from here.
case "$MIDAD" in
  /*) ;;
  *) if [ -e "$start/$MIDAD" ]; then MIDAD="$start/$MIDAD"; fi ;;
esac

log=$(mktemp "${TMPDIR:-/tmp}/midad-web-demo.XXXXXX")
"$MIDAD" run . >"$log" 2>&1 &
server=$!
trap 'kill "$server" 2>/dev/null || true; wait "$server" 2>/dev/null || true; rm -f "$log"' EXIT INT TERM

# Wait for the demo instead of sleeping a guessed time: a probe with curl where
# it exists, and a bounded sleep where it does not.
i=0
while [ "$i" -lt 50 ]; do
  if command -v curl >/dev/null 2>&1; then
    if curl -fsS -o /dev/null "http://127.0.0.1:8796/" 2>/dev/null; then
      break
    fi
  elif [ "$i" -ge 20 ]; then
    break
  fi
  i=$((i + 1))
  sleep 0.2
done

if ! kill -0 "$server" 2>/dev/null; then
  echo "error: the demo app did not start:" >&2
  cat "$log" >&2
  exit 1
fi

tests=$(cd "$here" && "$MIDAD" run tests.md)
printf '%s\n' "$tests"

case "$tests" in
  *"failures: 0") ;;
  *)
    echo "error: the web client has a failing case" >&2
    exit 1
    ;;
esac
