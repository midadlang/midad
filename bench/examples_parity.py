#!/usr/bin/env python3
"""Run every example through all three execution paths and compare.

The interpreter is the definition of the language. Each example is run under it
and under both native backends (Cranelift and C); the outputs must match
exactly. Server examples are built by every backend and started, but only long
enough to prove they come up, because they never exit on their own.

Writes bench/examples-parity.json: one row per example, with what each path
did. `--check` exits non-zero on any mismatch, which is what CI runs.

    python3 bench/examples_parity.py            # run, write the report
    python3 bench/examples_parity.py --check    # run, write, fail on mismatch
"""
import json, os, re, subprocess, sys, tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target", "release", "midad")
EX = os.path.join(ROOT, "examples")
OUT = os.path.join(ROOT, "bench", "examples-parity.json")
RUN_TIMEOUT = 10
SERVER_MARKERS = ("route:", "static:", "static_dir", "listening on")
# A file that must never execute: plain Markdown with no midad header. Its
# expected outcome is a refusal on every path, so it is counted separately
# rather than as a program that failed to build.
REFUSAL_MARKER = "E0001"


def run(cmd, timeout=RUN_TIMEOUT):
    try:
        # Relative paths, run from the repository root: an absolute path would
        # be written into examples-parity.json, which is committed, and would
        # publish whoever's build directory produced it.
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, cwd=ROOT)
        return p.returncode, p.stdout, (p.stderr or "").strip()
    except subprocess.TimeoutExpired as e:
        out = (e.stdout or b"").decode() if isinstance(e.stdout, bytes) else (e.stdout or "")
        return None, out, "timed out"


def programs():
    """Every example, as (report name, path from the repository root).

    A directory with a `midad.toml` is a multi-file project; its entry program
    is the thing to run, and it is named `dir/main.md` in the report so it
    cannot be confused with a single-file example of the same name.
    """
    out = []
    for name in sorted(os.listdir(EX)):
        full = os.path.join(EX, name)
        if name.endswith(".md"):
            out.append((name, os.path.join("examples", name)))
        elif os.path.isdir(full) and os.path.exists(os.path.join(full, "midad.toml")):
            entry = manifest_entry(os.path.join(full, "midad.toml"))
            if entry:
                out.append((name + "/" + entry, os.path.join("examples", name, entry)))
    return out


def manifest_entry(path):
    """The `entry` key under `[project]` in a midad.toml, or None."""
    in_project = False
    for line in open(path, encoding="utf-8"):
        l = line.strip()
        if l.startswith("["):
            in_project = l == "[project]"
            continue
        if in_project and l.startswith("entry"):
            v = l[len("entry"):].strip().lstrip("=").strip()
            return v.strip("\"'") or None
    return None


def documented_refusal(error, backend, interpreter_exit, server):
    """The backend a refusal tells the reader to use, or None.

    Fail-closed, because the alternative is a rule that reads "refused equals
    fine" and quietly excuses a real build failure. All four must hold: the
    program ran under the interpreter, so the source itself is not broken; it
    is not a server example; the message says which backend to use instead; and
    that backend is a different one from the one that refused. Anything else
    stays a miss.

    The full error text is what this reads, never the truncated copy stored in
    the report: a message can grow a prefix and push the backend name past the
    cut, which would silently turn a refusal into a miss.
    """
    if server or interpreter_exit != 0:
        return None
    named = re.search(r"--backend\s+([a-z]+)", error)
    if not named or named.group(1) == backend:
        return None
    return named.group(1)


def main():
    check = "--check" in sys.argv
    if not os.path.exists(BIN):
        print("no target/release/midad; build it first", file=sys.stderr)
        return 2
    tmp = tempfile.mkdtemp(prefix="midad-parity-")
    rows, bad = [], []
    for name, path in programs():
        src = open(os.path.join(ROOT, path), encoding="utf-8").read()
        server = any(m in src for m in SERVER_MARKERS)
        rc, out, err = run([BIN, "run", path], timeout=3 if server else RUN_TIMEOUT)
        refusal = (not server) and rc not in (0, None) and REFUSAL_MARKER in err
        kind = "server" if server else "refusal" if refusal else "program"
        row = {"example": name, "kind": kind}
        row["interpreter"] = {"exit": rc, "stdout": out[:400], "stderr": err[:200]}
        if not server:
            row["interpreter"]["output"] = out
        ok = True       # every backend built it and agreed
        agree = True    # the ones that built it agreed with the interpreter
        for backend in ("cranelift", "c"):
            exe = os.path.join(tmp, name.replace("/", "-") + "." + backend)
            b = subprocess.run([BIN, "build", "--native-all", "--backend", backend, path, "-o", exe],
                               capture_output=True, text=True, cwd=ROOT)
            if b.returncode != 0 or not os.path.exists(exe):
                full = (b.stderr or b.stdout).strip()
                row[backend] = {"built": False, "error": full[:200]}
                # A backend that refuses this program by name, and says which
                # backend to use instead, is not a failure to build: it is the
                # documented answer for a program that backend cannot carry.
                # The row still does not match all three paths, and the report
                # names it, so the count on the landing page stays measured.
                named = documented_refusal(full, backend, rc, server)
                if named:
                    row.setdefault("refused_by", {})[backend] = named
                if refusal and os.path.exists(exe):
                    ok = agree = False   # a refused file must leave no binary
                ok = False
                continue
            rc2, out2, err2 = run([exe], timeout=3 if server else RUN_TIMEOUT)
            row[backend] = {"built": True, "exit": rc2, "stdout": out2[:400], "stderr": err2[:200]}
            if server:
                # it must come up; the interpreter is expected to hang here too
                if rc2 not in (None, 0):
                    ok = agree = False
            elif out2 != out or rc2 != rc:
                ok = agree = False
        if refusal:
            # The expected outcome is that nothing runs anywhere: the
            # interpreter refuses it and neither backend produces a binary.
            row["match"] = rc not in (0, None) and not any(
                row.get(b, {}).get("built") for b in ("cranelift", "c"))
            row["agree"] = True
        else:
            row["match"] = ok      # built by every backend and agreed
        row["agree"] = agree       # the backends that built it agreed
        if not agree:
            bad.append(name)
        rows.append(row)
    covered = [r["example"] for r in rows if r["match"] and r["kind"] == "program"]
    buildable = [r["example"] for r in rows if r["kind"] == "program"]
    servers = [r["example"] for r in rows if r["kind"] == "server"]
    refusals = [r["example"] for r in rows if r["kind"] == "refusal"]
    refused_one = {r["example"]: r["refused_by"] for r in rows if r.get("refused_by")}
    report = {"examples": len(rows), "buildable": len(buildable), "covered": len(covered),
              "servers_interpreter_only": servers, "refusals_expected": refusals,
              "refused_by_one_backend": refused_one,
              "mismatched": bad, "rows": rows}
    open(OUT, "w", encoding="utf-8").write(json.dumps(report, indent=2) + "\n")
    print("%d of %d buildable examples agree on the interpreter and both native backends"
          % (len(covered), len(buildable)))
    if refused_one:
        print("  %d refused by one backend by name, built and agreed on the others: %s"
              % (len(refused_one), ", ".join(
                  "%s (%s)" % (k, ", ".join("%s -> %s" % (b, n) for b, n in sorted(v.items())))
                  for k, v in sorted(refused_one.items()))))
    print("  excluded: %d server examples are interpreter-only by design (%s); "
          "%d refusal example must not run anywhere (%s)"
          % (len(servers), ", ".join(servers) or "none",
             len(refusals), ", ".join(refusals) or "none"))
    for r in rows:
        if r["kind"] == "refusal":
            verdict = "refused on every path, as it must be" if r["match"] else "MISMATCH"
        elif r["kind"] == "server":
            verdict = "interpreter only by design"
        elif r["match"]:
            verdict = "agree on all three paths"
        elif r["agree"]:
            verdict = "not built by every backend"
        else:
            verdict = "MISMATCH"
        print("  %-18s %-8s %s" % (r["example"], r["kind"], verdict))
    if bad:
        print("mismatched: " + ", ".join(bad), file=sys.stderr)
        return 1 if check else 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
