#!/usr/bin/env python3
"""Check that every `run:` script in .github/workflows parses as shell.

A workflow is the one part of this repository nothing type-checks. A `run:`
block that is missing a `fi`, an unmatched quote or a stray `done` is not
caught by `cargo test`, `clippy` or the docs tests: the workflow file is not
Rust and not a program. It is caught by GitHub at the moment the job starts,
which is the worst time to learn, because a broken job reports as a failure on
a commit that is otherwise fine, and a `workflow_dispatch` job that never
starts looks the same as one that was never triggered.

So every script is extracted and handed to `bash -n`, which parses without
running: no network, no build, no side effect. The check is in the `test` job
of `ci.yml`, first, because it costs a fraction of a second and should fail
before the build spends ten minutes on a commit whose workflow cannot run.

  ./scripts/check-workflow-shell.py        # exit 1 and list the scripts that do not parse

The parser below reads the small part of YAML a workflow's `run:` key uses:
the key, an inline scalar, or a `|`/`>` block whose lines are indented deeper
than the key. GitHub Actions expressions (`${{ ... }}`) are replaced with a
placeholder first, because they are not shell and `bash -n` would reject the
`${` they start with.
"""

import re
import subprocess
import sys
import tempfile
from pathlib import Path

RUN_KEY = re.compile(r"^(?P<indent>[ ]*)(?:-[ ]+)?run:[ ]*(?P<rest>.*)$")
EXPRESSION = re.compile(r"\$\{\{.*?\}\}", re.DOTALL)
BLOCK_INDICATORS = {"|", "|-", "|+", ">", ">-", ">+"}


def dedent(lines):
    widths = [len(line) - len(line.lstrip()) for line in lines if line.strip()]
    cut = min(widths) if widths else 0
    return [line[cut:] if line.strip() else "" for line in lines]


def scripts_in(path):
    """Yield (line_number, script_text) for each `run:` in one workflow file."""
    lines = path.read_text().splitlines()
    i = 0
    while i < len(lines):
        match = RUN_KEY.match(lines[i])
        if not match:
            i += 1
            continue
        key_indent = len(match.group("indent"))
        rest = match.group("rest").strip()
        start = i + 1
        i += 1
        if rest in BLOCK_INDICATORS:
            body = []
            while i < len(lines):
                line = lines[i]
                if line.strip() and len(line) - len(line.lstrip()) <= key_indent:
                    break
                body.append(line)
                i += 1
            body = dedent(body)
            if rest.startswith(">"):
                text = " ".join(part.strip() for part in body if part.strip())
            else:
                text = "\n".join(body)
            yield start, text
            continue
        if rest:
            if len(rest) > 1 and rest[0] == rest[-1] and rest[0] in "'\"":
                rest = rest[1:-1]
            yield start, rest


def main():
    root = Path(__file__).resolve().parent.parent
    workflows = sorted((root / ".github" / "workflows").glob("*.yml")) + sorted(
        (root / ".github" / "workflows").glob("*.yaml")
    )
    if not workflows:
        print("check-workflow-shell: no workflows found", file=sys.stderr)
        return 1

    checked = 0
    failures = []
    for path in workflows:
        for line_number, text in scripts_in(path):
            checked += 1
            script = EXPRESSION.sub("EXPRESSION", text)
            with tempfile.NamedTemporaryFile("w", suffix=".sh", delete=False) as handle:
                handle.write(script + "\n")
                temp = handle.name
            result = subprocess.run(["bash", "-n", temp], capture_output=True, text=True)
            Path(temp).unlink()
            if result.returncode != 0:
                detail = result.stderr.replace(temp, f"{path.relative_to(root)}:{line_number}")
                failures.append(detail.strip())

    if failures:
        print(
            f"check-workflow-shell: {len(failures)} of {checked} run: scripts do not parse",
            file=sys.stderr,
        )
        for failure in failures:
            print(failure, file=sys.stderr)
        return 1

    print(f"check-workflow-shell: {checked} run: scripts parse")
    return 0


if __name__ == "__main__":
    sys.exit(main())
