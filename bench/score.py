#!/usr/bin/env python3
"""Regenerate docs/SCOREBOARD.md: a 0-100 progress meter for midad.

Every area is scored against criteria written in this file. Where a fact can be
counted from the repository it is counted; where it cannot, the score is a
judgement and the evidence it rests on is printed next to it. A run appends one
entry to docs/scoreboard-history.json so movement is visible over time.

    python3 bench/score.py            # rescore, write the doc and the history
    python3 bench/score.py --dry-run  # print the table, write nothing

No network, no cargo, stdlib only. Speed numbers are read from
docs/BENCHMARKS.md; they are measured on a single-vCPU sandbox and are not
portable claims.
"""

import argparse
import datetime
import difflib
import json
import os
import re
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DOC = os.path.join(ROOT, "docs", "SCOREBOARD.md")
HISTORY = os.path.join(ROOT, "docs", "scoreboard-history.json")

WEIGHTS = {
    "Language features": 15,
    "Checker": 12,
    "Backends": 10,
    "Tests": 12,
    "Docs": 8,
    "LLM-writability": 10,
    "Speed": 13,
    "Safety": 10,
    "Distribution readiness": 10,
}

BANDS = {
    "Language features": "80 points for checklist coverage (each item verified by a "
        "search of the implementation), 20 points for one runnable example per "
        "capability. 0-25 a toy expression evaluator; 25-50 enough to write scripts; "
        "50-75 a usable scripting language with HTTP; 75-100 the checklist is covered "
        "and every capability has an example.",
    "Checker": "0-25 errors surface at runtime only; 25-50 a few checks with no codes; "
        "50-75 most mistakes caught before execution with stable codes; 75-100 every "
        "check has a code, a span and a test.",
    "Backends": "0-25 interpreter only; 25-50 plus one compiled backend; 50-75 both "
        "backends with parity tests; 75-100 parity enforced on every example and "
        "benchmarked per backend.",
    "Tests": "0-25 a handful of smoke tests; 25-50 unit coverage of the parser and "
        "runtime; 50-75 integration and backend parity; 75-100 plus fuzzers and "
        "regression tests per fixed bug.",
    "Docs": "0-25 a README; 25-50 spec and getting started; 50-75 limits, benchmarks "
        "and platform notes; 75-100 every document a newcomer or model needs, kept "
        "current with the code.",
    "LLM-writability": "0-25 no brief; 25-50 a brief exists but is untested; 50-75 an "
        "eval exists and is honest about its limits; 75-100 an independent writer "
        "reaches working programs unaided.",
    "Speed": "scored per workload per backend against the fastest of Go and Node on "
        "the same machine: 95 within 1.15x, 85 within 1.5x, 70 within 3x, 50 within 10x, "
        "25 beyond that. The compiled backend and the interpreter are scored "
        "separately and averaged, because they are two different products.",
    "Safety": "starts at 100, minus 5 per unwrap/expect in production source (max 20), "
        "minus one point per four unsafe blocks (max 30), plus 6 for each of four "
        "programs that must be refused cleanly (division by zero, integer overflow, "
        "int of a bad string, int of a huge float), measured by building and running "
        "them. 0-25 panics reachable from a program; 25-50 no panics but no fuzzing; "
        "50-75 no unwrap in production paths plus fuzzers; 75-100 clean refusals "
        "measured, plus a sandbox tested against escape.",
    "Distribution readiness": "0-25 runs from a source checkout only; 25-50 install "
        "docs and CI; 50-75 a release workflow and a versioned binary; 75-100 a "
        "package a stranger can install in one command.",
}


def rust_files():
    for base, _dirs, names in os.walk(os.path.join(ROOT, "crates")):
        for n in names:
            if n.endswith(".rs"):
                yield os.path.join(base, n)


def read(p):
    return open(p, encoding="utf-8", errors="replace").read()


def repo_is_shallow():
    """True when this clone has no history, so a date cannot be read off it."""
    try:
        r = subprocess.run(["git", "-C", ROOT, "rev-parse", "--is-shallow-repository"],
                           capture_output=True, text=True)
        return r.stdout.strip() == "true"
    except Exception:
        return False


def artifact_stamp(path):
    """When the artifact at `path` was last measured, as `" as of <sha> <date>"`.

    A number read out of a committed measurement is a claim about the moment it
    was measured, not about now. The page prints that moment next to the number,
    because a score with no date on it reads as a claim about today.
    """
    rel = os.path.relpath(path, ROOT)
    if repo_is_shallow():
        # A shallow clone cannot date a measurement, and `main` still refuses to
        # write a page here, so this only runs while checking: the numbers are
        # compared, the date is not reproduced, and the note on stderr says so.
        # Never a placeholder like "(no history)" in the place a date goes (#25).
        return ""
    try:
        import subprocess
        r = subprocess.run(["git", "-C", ROOT, "log", "-1", "--format=%h %cs", "--", rel],
                           capture_output=True, text=True)
        out = r.stdout.strip()
    except Exception:
        out = ""
    return (" as of " + out) if out else " (no commit yet)"


def collect():
    f = {"prod_loc": 0, "test_loc": 0, "tests": 0, "unwrap": 0, "unsafe": 0,
         "fuzz_files": 0, "sandbox_tests": 0, "error_codes": set(),
         "unsafe_crates": {}, "unwrap_where": ""}
    f["crates"] = sorted(d for d in os.listdir(os.path.join(ROOT, "crates"))
                         if os.path.isdir(os.path.join(ROOT, "crates", d)))
    for p in rust_files():
        rel = os.path.relpath(p, ROOT).replace(os.sep, "/")
        text = read(p)
        lines = text.count("\n") + 1
        is_test = "/tests/" in rel or rel.endswith("_test.rs")
        f["tests"] += len(re.findall(r"#\[test\]", text))
        if is_test:
            f["test_loc"] += lines
        else:
            f["prod_loc"] += lines
            # A file can hold both: code and a #[cfg(test)] module at the end.
            # Panics and unsafe blocks inside that module are test code, and
            # counting them as production would penalise the source for the
            # safety of its own tests. Cut the module before counting.
            cut = text.find("\n#[cfg(test)]")
            prod_code = text if cut < 0 else text[:cut]
            f["unwrap"] += len(re.findall(r"\.unwrap\(\)|\.expect\(", prod_code))
            f["unsafe"] += len(re.findall(r"\bunsafe\s*\{", prod_code))
            if re.search(r"\bunsafe\s*\{", prod_code):
                f["unsafe_crates"][rel.split("/")[1]] = (
                    f["unsafe_crates"].get(rel.split("/")[1], 0)
                    + len(re.findall(r"\bunsafe\s*\{", prod_code)))
            m = re.search(r"\.unwrap\(\)|\.expect\(", prod_code)
            if m and not f["unwrap_where"]:
                f["unwrap_where"] = "%s:%d" % (rel, text[:m.start()].count("\n") + 1)
        if "fuzz" in os.path.basename(p):
            f["fuzz_files"] += 1
        if "sandbox" in os.path.basename(p):
            f["sandbox_tests"] += len(re.findall(r"#\[test\]", text))
        for m in re.findall(r"\bE0\d{3}\b", text):
            f["error_codes"].add(m)
    f["error_codes"] = sorted(f["error_codes"])
    if not f["unwrap_where"]:
        f["unwrap_where"] = "none"
    f["unsafe_where"] = ", ".join("%s %d" % (k, v) for k, v in
                                  sorted(f["unsafe_crates"].items(), key=lambda kv: -kv[1]))
    f["examples"] = len(example_programs())
    f["workloads"] = len([n for n in os.listdir(os.path.join(ROOT, "bench", "workloads"))
                          if n.endswith(".md")])
    return f


def example_programs():
    """Every runnable example, as its report name.

    A directory with a `midad.toml` is a multi-file project; its entry program
    is the example, named `dir/entry.md`. Counting only top-level `.md` files
    made the parity denominator smaller than the number of examples the parity
    run reports, so a project that passed on all three backends still read as
    "not every example".
    """
    ex_dir = os.path.join(ROOT, "examples")
    if not os.path.isdir(ex_dir):
        return []
    out = []
    for n in sorted(os.listdir(ex_dir)):
        full = os.path.join(ex_dir, n)
        if n.endswith(".md"):
            out.append(n)
        elif os.path.isdir(full) and os.path.exists(os.path.join(full, "midad.toml")):
            entry = None
            in_project = False
            for line in open(os.path.join(full, "midad.toml"), encoding="utf-8"):
                l = line.strip()
                if l.startswith("["):
                    in_project = l == "[project]"
                elif in_project and l.startswith("entry"):
                    entry = l[len("entry"):].strip().lstrip("=").strip().strip("\"'")
            if entry:
                out.append(n + "/" + entry)
    return out


def doc_stats():
    want = [
        ("README.md", "overview and quick start"),
        ("SPEC.md", "the language definition"),
        ("docs/getting-started.md", "first-run walkthrough"),
        ("docs/LIMITS.md", "what does not work"),
        ("BENCHMARKS.md", "measured performance"),
        ("docs/LLM-BRIEF.md", "prompt for a model writing midad"),
        ("docs/LLM-EVAL.md", "how well models write it"),
        ("docs/macos.md", "platform notes"),
        ("docs/vps-deploy.md", "deployment"),
        ("docs/tutorial.md", "one program built end to end"),
        ("docs/cookbook.md", "recipes for common tasks"),
        ("docs/architecture.md", "how the checker, interpreter and backends fit"),
    ]
    out, total = [], 0
    for path, why in want:
        p = os.path.join(ROOT, path)
        n = read(p).count("\n") + 1 if os.path.exists(p) else 0
        out.append((path, why, n))
        total += n
    return out, total


def speed_numbers():
    """Pick the BENCHMARKS.md table that compares the native backend with the
    interpreter, and return {workload: {column: ms}} from it."""
    p = os.path.join(ROOT, "BENCHMARKS.md")
    if not os.path.exists(p):
        return {}
    tables, cur, header = [], [], None
    for line in read(p).splitlines():
        line = line.strip()
        if not line.startswith("|"):
            if cur:
                tables.append(cur)
            cur, header = [], None
            continue
        cells = [c.strip().strip("*`") for c in line.strip("|").split("|")]
        if set("".join(cells)) <= set("-: "):
            continue
        if header is None:
            header = [c.lower() for c in cells]
            continue
        if len(cells) != len(header):
            continue
        rec = {}
        for name, cell in zip(header, cells):
            m = re.match(r"^([\d.]+)\s*(ms|s)$", cell)
            if m:
                rec[name] = float(m.group(1)) * (1000 if m.group(2) == "s" else 1)
        if rec:
            rec["_row"] = cells[0]
            cur.append(rec)
    if cur:
        tables.append(cur)
    best = []
    for t in tables:
        if t and "native" in t[0] and "interpreter" in t[0]:
            if len(t) > len(best):
                best = t
    return {r["_row"]: {k: v for k, v in r.items() if k != "_row"} for r in best}


def probe_binary():
    """The `midad` the refusal probes run, wherever cargo put it.

    The score must not depend on which directory a build landed in: the same
    tree scored 70 in one checkout and 94 in another because this looked only
    at `target/release`. `CARGO_TARGET_DIR` is honoured first, then the two
    profile directories inside the tree.
    """
    candidates = []
    target_dir = os.environ.get("CARGO_TARGET_DIR")
    if target_dir:
        candidates.append(os.path.join(target_dir, "release", "midad"))
        candidates.append(os.path.join(target_dir, "debug", "midad"))
    candidates.append(os.path.join(ROOT, "target", "release", "midad"))
    candidates.append(os.path.join(ROOT, "target", "debug", "midad"))
    for candidate in candidates:
        if os.path.exists(candidate):
            return candidate
    return None


def safety_probes():
    """Build four small programs with the default backend and run them.

    Each one must refuse bad arithmetic with a message and a non-zero exit. A
    crash, a silent wrong number, or a program that prints and continues is a
    failure. This is a live check, not a count of source lines.
    """
    binary = probe_binary()
    cases = [
        ("division by zero", "let a = 10;\nlet b = 0;\nprint(a / b);\n", "division by zero"),
        ("integer overflow", "let m = 9223372036854775807;\nprint(m + 1);\n", "integer overflow"),
        ("int of a bad string", 'print(int("abc"));\n', "not an integer"),
        ("int of a huge float", "print(int(9007199254740993.0 * 100000.0));\n", "out of range"),
    ]
    if binary is None:
        return None, ["probes not run: no midad binary in this checkout or in "
                      "CARGO_TARGET_DIR; build one with `cargo build --release`"]
    tmp = tempfile.mkdtemp(prefix="midad-probe-")
    passed, notes = 0, []
    for name, body, want in cases:
        path = os.path.join(tmp, name.replace(" ", "_") + ".md")
        open(path, "w", encoding="utf-8").write(
            '---\nmidad: "0.1"\nmodule: probe\n---\n\n```exec\n' + body + "```\n")
        out = os.path.join(tmp, "probe")
        build = subprocess.run([binary, "build", path, "--native-all", "-o", out],
                               capture_output=True, text=True)
        if not os.path.exists(out):
            notes.append("%s: build failed (%s)" % (name, (build.stderr or build.stdout).strip()[:80]))
            continue
        run = subprocess.run([out], capture_output=True, text=True)
        said = run.stderr + run.stdout
        if run.returncode != 0 and want in said and not run.stdout.strip():
            passed += 1
        else:
            notes.append("%s: exit %d, output %r" % (name, run.returncode, said.strip()[:80]))
    return passed, notes


def band(value, points):
    score = 0
    for limit, s in points:
        if value >= limit:
            score = s
    return score


def area_scores(f, docs, doc_lines, speeds):
    a = {}

    def has(pattern, where="crates/midad-core/src"):
        base = os.path.join(ROOT, where)
        for b, _d, names in os.walk(base):
            for n in names:
                if n.endswith(".rs") and re.search(pattern, read(os.path.join(b, n))):
                    return True
        return False

    features = [
        ("variables and assignment", r"Let \{|Set \{"),
        ("arithmetic and comparison", r"BinOp"),
        ("lists", r"List"),
        ("maps", r"Map"),
        ("options and results", r"Option|Result"),
        ("loops and conditionals", r"For|While|If"),
        ("functions with parameters", r"FnDecl|Function"),
        ("option destructuring (if let)", r"IfLet"),
        ("parallel loops", r"Par \{"),
        ("HTTP routes", r"RouteBlock|routes"),
        ("static file serving", r"static_root", "crates/midad-cli/src"),
        ("html template block", r"html"),
        ("json encode and decode", r"json"),
        ("file read and write", r"read_file|write_file"),
    ]
    # A capability is proved by a test or an example that exercises it, not by a
    # name appearing in the implementation. Found-but-unproved counts half.
    proof_corpus = []
    for p in rust_files():
        rel = os.path.relpath(p, ROOT).replace(os.sep, "/")
        if "/tests/" in rel or rel.endswith("_test.rs"):
            proof_corpus.append(read(p))
    ex_dir = os.path.join(ROOT, "examples")
    if os.path.isdir(ex_dir):
        for n in sorted(os.listdir(ex_dir)):
            if n.endswith(".md"):
                proof_corpus.append(read(os.path.join(ex_dir, n)))
    proof_corpus = "\n".join(proof_corpus)
    proof = {
        "variables and assignment": r"\blet\s+[a-z_]",
        "arithmetic and comparison": r"[+\-*/<>]",
        "lists": r"\[[^\]]",
        "maps": r"\{\s*\"?[a-z_]+\"?\s*:",
        "options and results": r"\b(some|none|ok|err)\(", 
        "loops and conditionals": r"\b(while|for|if)\b",
        "functions with parameters": r"\bfunction\s+[a-z_]",
        "option destructuring (if let)": r"if\s+let",
        "parallel loops": r"\bpar\b",
        "HTTP routes": r"route:[A-Z]+", 
        "static file serving": r"static:\s*\"",
        "html template block": r"html\(", 
        "json encode and decode": r"json",
        "file read and write": r"read_file|write_file",
    }
    got, missing, unproved = [], [], []
    for item in features:
        name, pat = item[0], item[1]
        where = item[2] if len(item) > 2 else "crates/midad-core/src"
        if not has(pat, where):
            missing.append(name)
            continue
        if re.search(proof.get(name, pat), proof_corpus):
            got.append(name)
        else:
            unproved.append(name)
    a["Language features"] = (
        min(100, round(80 * (len(got) + 0.5 * len(unproved)) / len(features))
            + min(20, f["examples"])),
        ["%d/%d capabilities found and exercised by a test or an example: %s"
         % (len(got), len(features), ", ".join(got)),
         "found in the implementation but not exercised by any test or example "
         "(half credit): " + (", ".join(unproved) if unproved else "none"),
         "missing entirely: " + (", ".join(missing) if missing else "nothing on the checklist"),
         "the last 20 points are one runnable example per capability (%d examples today)"
         % f["examples"]],
    )

    codes = f["error_codes"]
    # Only real test files: the string appearing in the source that emits the
    # code proves the code exists, which the code count already says.
    test_corpus = "\n".join(
        read(p) for p in rust_files()
        if "/tests/" in os.path.relpath(p, ROOT).replace(os.sep, "/")
        or os.path.basename(p).endswith("_test.rs"))
    tested_codes = [c for c in codes if c in test_corpus]
    analyze_tests = 0
    for p in rust_files():
        # The analyzer's own tests, summed: a backend module can share the file
        # name, and assigning per file let the one with no tests win.
        if os.path.basename(p) == "analyze.rs" and os.sep + "tests" + os.sep in p:
            analyze_tests += len(re.findall(r"#\[test\]", read(p)))
    # Each code is worth 4 points only if a test names it; an emitted code with
    # no test is evidence of the code, not of the check working.
    c = round(40 * len(tested_codes) / len(codes)) if codes else 0
    c += min(30, analyze_tests)
    c += 15 if has(r"line|col|span", "crates/midad-core/src") else 0
    c += 15 if has(r"json", "crates/midad-cli/src") else 0
    a["Checker"] = (
        min(100, c),
        ["%d error codes, %d of them asserted by a test: %s"
         % (len(codes), len(tested_codes), ", ".join(tested_codes) if tested_codes else "none"),
         "codes with no test: " + (", ".join(c for c in codes if c not in tested_codes) or "none"),
         "%d tests in analyze.rs" % analyze_tests,
         "checks run before execution; docs/LIMITS.md records what is not checked"],
    )

    be = []
    if has(r"fn exec|interp", "crates/midad-rt/src"):
        be.append("interpreter")
    if os.path.exists(os.path.join(ROOT, "crates/midad-native/tests/c_backend.rs")):
        be.append("C")
    if has(r"cranelift", "crates/midad-native/src"):
        be.append("cranelift")
    parity = os.path.exists(os.path.join(ROOT, "crates/midad-native/tests/native.rs"))
    parity_txt = ""
    for cand in ("crates/midad-native/tests/native.rs",
                 "crates/midad-native/tests/c_backend.rs"):
        pth = os.path.join(ROOT, cand)
        if os.path.exists(pth):
            parity_txt += read(pth)
    ex_dir = os.path.join(ROOT, "examples")
    ex_names = example_programs()
    # Coverage comes from the last run of bench/examples_parity.py, which builds
    # and runs every example on every backend and compares the output. A test
    # file mentioning an example is not evidence that it works.
    covered, parity_report = [], None
    servers, refusals, refused_one = [], [], {}
    rp = os.path.join(ROOT, "bench", "examples-parity.json")
    if os.path.exists(rp):
        parity_report = json.load(open(rp, encoding="utf-8"))
        rows = parity_report.get("rows", [])
        covered = [r["example"] for r in rows
                   if r.get("match") and r.get("kind", "program") == "program"]
        # The denominator is the examples that *can* run natively. Server
        # examples are interpreter-only by design and the refusal example must
        # not run at all, so counting them as misses would understate parity;
        # excluding them silently would overstate it. Both are named below.
        servers = [r["example"] for r in rows if r.get("kind") == "server"]
        refusals = [r["example"] for r in rows if r.get("kind") == "refusal"]
        # A program a backend refuses by name, telling the reader which backend
        # to use, cannot run on every backend by design either: Cranelift has no
        # call path for a linked symbol yet. It is named below like the servers
        # rather than counted as a miss.
        refused_one = parity_report.get("refused_by_one_backend", {}) or {}
    buildable = len(ex_names) - len(servers) - len(refusals) - len(refused_one)
    every_example = buildable > 0 and len(covered) == buildable
    score = 25 * len(be) + (25 if parity else 0)
    if parity and not every_example:
        # Both backends exist and have parity unit tests, which is the 50-75
        # band. Above that the parity has to be shown on the examples; with no
        # example building natively it cannot be.
        score = min(score, 60 if not covered else 85)
    a["Backends"] = (
        min(100, score),
        ["backends: " + ", ".join(be),
         "cross-backend parity tests: " + ("yes" if parity else "no"),
         "examples built and run on every backend with matching output: %d of %d buildable (%s)"
         % (len(covered), buildable,
            "bench/examples_parity.py" + artifact_stamp(rp) if parity_report
            else "no parity report committed"),
         "excluded from that denominator: %d server example(s), interpreter-only by design (%s); "
         "%d refusal example, must not run anywhere (%s); "
         "%d refused by one backend by name (%s)"
         % (len(servers), ", ".join(servers) or "none",
            len(refusals), ", ".join(refusals) or "none",
            len(refused_one), ", ".join("%s: %s" % (k, "/".join(v))
                                       for k, v in sorted(refused_one.items())) or "none"),
         # Visible on the page, because a denominator that shrinks without a
         # sentence saying why makes every other number here worth less.
         "by-design refusals, not parity misses: %d. The rule is narrow: the program runs "
         "under the interpreter, and the backend that cannot build it refuses by name and says "
         "which backend to use instead. Any other failure to build stays a miss." % len(refused_one),
         ("capped at 60: no example builds on a native backend yet"
          if parity and not covered else
          "capped at 85 because parity is not enforced on every example")
         if parity and not every_example else
         "full marks need parity enforced on every example and each backend benchmarked"],
    )

    t = band(f["tests"], [(1, 10), (20, 25), (60, 45), (120, 65), (200, 80), (300, 90)])
    if f["fuzz_files"]:
        t += 6
    if f["prod_loc"] and f["test_loc"] > f["prod_loc"] * 0.5:
        t += 4
    a["Tests"] = (
        min(100, t),
        ["%d tests, %d test lines against %d production lines"
         % (f["tests"], f["test_loc"], f["prod_loc"]),
         "%d fuzz/structured-mutation test files, %d sandbox tests"
         % (f["fuzz_files"], f["sandbox_tests"]),
         "counts read from the source tree; run `cargo test --workspace` for pass/fail"],
    )

    present = [p for p, _w, n in docs if n > 0]
    a["Docs"] = (
        min(100, min(70, 7 * len(present)) + min(30, doc_lines // 120)),
        ["%d/%d expected documents present, %d lines total"
         % (len(present), len(docs), doc_lines),
         "present: " + ", ".join(present)],
    )

    llm_files = ["bench/llm_eval.py", "docs/LLM-BRIEF.md", "docs/LLM-EVAL.md"]
    have = [p for p in llm_files if os.path.exists(os.path.join(ROOT, p))]
    ev = os.path.join(ROOT, "eval")
    eval_runs = len([n for n in os.listdir(ev) if n.endswith(".md")]) if os.path.isdir(ev) else 0
    a["LLM-writability"] = (
        min(55, 20 * len(have) + min(20, 5 * eval_runs)),
        ["artifacts: %s, %d eval write-ups"
         % (", ".join(have) if have else "none", eval_runs),
         "capped at 55: the eval was written and graded by the same author, so it "
         "cannot show what an unfamiliar model would do (docs/LLM-EVAL.md)"],
    )

    if speeds:
        per = {}
        for workload, rec in speeds.items():
            others = [v for k, v in rec.items() if k in ("go", "node", "c")]
            if not others or not min(others):
                continue
            best = min(others)
            for col in ("native", "interpreter"):
                if col in rec:
                    per[(workload, col)] = rec[col] / best
        if per:
            pts = [95 if r <= 1.15 else 85 if r <= 1.5 else 70 if r <= 3
                   else 50 if r <= 10 else 25 for r in per.values()]
            worst = max(per, key=per.get)
            med = {}
            for col in ("native", "interpreter"):
                vals = sorted(v for (w, c), v in per.items() if c == col)
                if vals:
                    med[col] = vals[len(vals) // 2]
            a["Speed"] = (
                round(sum(pts) / len(pts)),
                ["native backend: median %.2fx the fastest of Go/Node over %d workloads; "
                 "interpreter: median %.2fx (BENCHMARKS.md%s)"
                 % (med.get("native", 0), len([1 for (_w, c) in per if c == "native"]),
                    med.get("interpreter", 0),
                    artifact_stamp(os.path.join(ROOT, "BENCHMARKS.md"))),
                 "worst case: %s on the %s backend at %.0fx; the two worst are %s"
                 % (worst[0], worst[1], per[worst],
                    ", ".join("%s %s %.0fx" % (w, c, per[(w, c)])
                              for (w, c) in sorted(per, key=per.get, reverse=True)[:2])),
                 "measured on a single-vCPU sandbox, min of several interleaved runs; "
                 "a shape, not a portable claim (BENCHMARKS.md)"],
            )
    if "Speed" not in a:
        a["Speed"] = (None, ["no parsed measurement in BENCHMARKS.md; the area is left "
                             "out of the total rather than guessed"])

    probes, probe_notes = safety_probes()
    s = 100
    s -= min(20, 5 * f["unwrap"])
    s -= min(30, f["unsafe"] // 4)
    s += 6 * probes if probes else 0
    basis = ["%d unwrap/expect in production source (%s), %d unsafe blocks (%s)"
             % (f["unwrap"], f["unwrap_where"], f["unsafe"], f["unsafe_where"]),
             "%d fuzz test files, %d sandbox tests"
             % (f["fuzz_files"], f["sandbox_tests"]),
             "counted from code outside `#[cfg(test)]` modules, so a test that "
             "expects a value does not count against the source"]
    if probes is None:
        basis.append(probe_notes[0] if probe_notes else "probes not run")
    else:
        basis.append("live probes: %d of 4 bad-arithmetic programs refused cleanly "
                     "with the default backend (division by zero, integer overflow, "
                     "int of a bad string, int of a huge float)" % probes)
        for n in probe_notes:
            basis.append("probe failure: " + n)
    a["Safety"] = (max(0, min(100, s)), basis)

    dist = []
    if os.path.exists(os.path.join(ROOT, "docs", "getting-started.md")):
        dist.append("install walkthrough")
    wf = os.path.join(ROOT, ".github", "workflows")
    if os.path.isdir(wf):
        texts = {n: read(os.path.join(wf, n)) for n in os.listdir(wf) if n.endswith(".yml")}
        if any("cargo test" in t for t in texts.values()):
            dist.append("CI that runs the suite")
        if any("upload-artifact" in t or "gh-release" in t for t in texts.values()):
            dist.append("release build workflow")
    if os.path.exists(os.path.join(ROOT, "docs", "vps-deploy.md")):
        dist.append("deploy notes")
    # Presence of a workflow is not a distribution channel. A stranger cannot
    # install anything until something is published, so the presence points cap
    # below the 75+ band until a real install path exists.
    published = []
    cargo = read(os.path.join(ROOT, "Cargo.toml"))
    if re.search(r"^publish\s*=\s*true", cargo, re.M):
        published.append("publishable crate")
    if re.search(r"crates\.io|cargo install", read(os.path.join(ROOT, "README.md"))):
        published.append("install command in the README")
    score = 25 * len(dist)
    if not published:
        score = min(score, 60)
    a["Distribution readiness"] = (
        min(100, score),
        ["present: " + ", ".join(dist),
         "published install path: " + (", ".join(published) if published else "none"),
         "not done: no crates.io package, no published release binary, no installer, "
         "repository is private",
         "capped at 60 while nothing is published: a stranger cannot install it in "
         "one command, which is what the 75-100 band describes"],
    )
    return a


def total(areas):
    num = den = 0
    for name, (score, _basis) in areas.items():
        if score is None:
            continue
        num += score * WEIGHTS[name]
        den += WEIGHTS[name]
    return round(num / den) if den else 0


# Two things in the document are meant to change on every run: the line that
# records when and from which commit it was generated, and the movement note
# next to the total. A check compares everything else, so a stale count is
# caught but a fresh regeneration is not a false failure.
VOLATILE = [
    (re.compile(r"^Generated .* from the repository(?: at [0-9a-f]+)?\.$", re.M),
     "Generated <when> from the repository at <commit>."),
    (re.compile(r"^## (\d+)/100.*$", re.M), r"## \1/100"),
]


# What a stamp looks like in a committed page: " as of 4e210e0 2026-12-06".
STAMP = re.compile(r" as of [0-9a-f]{7,40} \d{4}-\d{2}-\d{2}| \(no commit yet\)")


def normalize(text):
    for pattern, replacement in VOLATILE:
        text = pattern.sub(replacement, text)
    if repo_is_shallow():
        # The committed page carries dates this clone cannot reproduce. The
        # numbers are what the check is for; the dates are compared on a clone
        # that has the history to know them (#25).
        text = STAMP.sub("", text)
    return text


def check(text, history):
    """Fail when the committed files are not what this run would write."""
    if repo_is_shallow():
        print("note: this clone has no history, so the dated stamps are not reproduced. "
              "The numbers are still compared; run `git fetch --unshallow` to check the "
              "dates too.", file=sys.stderr)
    if "probes not run" in text:
        print("cannot check: the four refusal probes did not run, so the Safety "
              "score in this checkout is not the one on the page. Build a binary "
              "with `cargo build --release` first.")
        return 2
    ok = True
    committed = ""
    if os.path.exists(DOC):
        committed = open(DOC, encoding="utf-8").read()
    want, have = normalize(text), normalize(committed)
    if want != have:
        ok = False
        print("docs/SCOREBOARD.md is stale: run `python3 bench/score.py` and commit it.")
        for line in difflib.unified_diff(have.splitlines(), want.splitlines(),
                                         "committed", "regenerated", lineterm="", n=2):
            print(line)
    written = json.dumps(history, indent=1) + "\n"
    stored = ""
    if os.path.exists(HISTORY):
        stored = open(HISTORY, encoding="utf-8").read()
    if written != stored:
        ok = False
        print("docs/scoreboard-history.json is not the bytes the generator writes: "
              "a rerun would change it.")
    return 0 if ok else 1


def dedupe(history):
    """Drop a row that repeats the one before it.

    A row exists to show movement. Two rows with the same total and the same
    areas say nothing a single row does not, and they make the page claim the
    score was taken more often than it moved. A row carrying a note is kept: the
    note is the reason it was written.
    """
    out = []
    for h in history:
        if (out and out[-1]["total"] == h["total"]
                and out[-1].get("areas") == h.get("areas") and not h.get("note")):
            continue
        out.append(h)
    return out


def comparison_row(history, score_moved):
    """The row the page's arrows and delta measure against.

    The page shows one row per movement. When this run appends a row, that row
    is the last one on the page, so the row it must be compared with is the one
    it replaces, `history[-1]`. When it appends nothing, the last row on the
    page is `history[-1]` and the comparison row is the one before it.
    """
    if score_moved:
        return history[-1] if history else None
    if len(history) > 1:
        return history[-2]
    return history[-1] if history else None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--note", default="")
    args = ap.parse_args()

    # A page written here would carry a stamp in the place a date goes, and the
    # run could not check what it wrote. Refuse before anything is rendered or
    # written: a shallow clone is a checkout that cannot know when a number was
    # measured, and guessing is the one thing this file exists to avoid.
    # A page written here would carry a stamp in the place a date goes, so
    # writing is refused: a shallow clone cannot know when a number was
    # measured, and guessing is the one thing this file exists to avoid. A
    # check is not refused, because it compares the numbers against the
    # committed page and normalizes the stamps away (#25).
    if repo_is_shallow() and not args.check:
        print("cannot write the scoreboard: this clone has no history, so the dated "
              "stamps cannot be reproduced. Run `git fetch --unshallow` first.",
              file=sys.stderr)
        return 2

    f = collect()
    docs, doc_lines = doc_stats()
    areas = area_scores(f, docs, doc_lines, speed_numbers())
    now = datetime.datetime.now().astimezone()
    total_now = total(areas)

    raw_history = json.load(open(HISTORY, encoding="utf-8")) if os.path.exists(HISTORY) else []
    history = dedupe(raw_history)
    # The page is a function of the history: the last row is the measurement this
    # page was written for, and the row before it is what the arrows compare
    # against. A run appends a row only when the score moved, so a rerun with
    # nothing changed leaves both files byte-identical instead of filling the
    # table with rows that say the same thing.
    areas_now = {k: v[0] for k, v in areas.items()}
    row_now = {"date": now.strftime("%Y-%m-%d %H:%M"), "total": total_now, "areas": areas_now}
    if args.note:
        row_now["note"] = args.note
    history_moved = len(history) != len(raw_history)
    for attempt in range(3):
        # Whether this run appends a row decides which row the page's arrows
        # compare against, so it is computed before anything is rendered. A run
        # that appends makes its own row the last one on the page, and the row
        # the arrows must measure against is then the one it replaces, not the
        # one before that. Getting this wrong wrote a page that failed its own
        # check on the next pass, which is the defect this loop closes.
        score_moved = (not history or history[-1]["total"] != total_now
                       or history[-1].get("areas") != areas_now)
        prev = comparison_row(history, score_moved)
        delta = None if prev is None else total_now - prev["total"]

        def arrow(name):
            if prev is None or prev.get("areas", {}).get(name) is None or areas[name][0] is None:
                return ""
            d = areas[name][0] - prev["areas"][name]
            return " (=)" if d == 0 else " (%+d)" % d

        head = ""
        try:
            import subprocess
            head = subprocess.run(["git", "-C", ROOT, "rev-parse", "--short", "HEAD"],
                                  capture_output=True, text=True).stdout.strip()
        except Exception:
            pass

        out = ["# midad scoreboard\n",
               "Generated by `bench/score.py`. Do not edit by hand: run "
               "`python3 bench/score.py` and commit the result.\n",
               "Generated %s from the repository%s.\n"
               % (now.strftime("%Y-%m-%d %H:%M %Z"), (" at " + head) if head else "")]
        line = "## %d/100" % total_now
        if delta is not None:
            line += "  (%+d since %s)" % (delta, prev["date"]) if delta else "  (unchanged since %s)" % prev["date"]
        out.append(line + "\n")
        out.append("Each area is scored 0-100 against the criteria below. The total is a "
                   "weighted mean over the areas that have a measurement; an unmeasured "
                   "area is left out and the rest are renormalised, so a missing number "
                   "never reads as progress.\n")
        out.append("| area | score | weight | basis |")
        out.append("| --- | ---: | ---: | --- |")
        for name, (score, basis) in areas.items():
            out.append("| %s%s | %s | %d%% | %s |"
                       % (name, arrow(name), "unmeasured" if score is None else score,
                          WEIGHTS[name], basis[0]))
        out.append("")
        for name, (score, basis) in areas.items():
            out.append("### %s: %s/100\n" % (name, "unmeasured" if score is None else score))
            out.append("**Bands.** " + BANDS[name] + "\n")
            for b in basis:
                out.append("- " + b)
            out.append("")
        out.append("## History\n")
        out.append("| date | total | " + " | ".join(WEIGHTS) + " |")
        out.append("| --- | ---: | " + " | ".join("---:" for _ in WEIGHTS) + " |")
        rows = history if args.check or not score_moved else history + [row_now]
        for h in rows:
            cells = []
            for k in WEIGHTS:
                v = h.get("areas", {}).get(k)
                cells.append("-" if v is None else str(v))
            out.append("| %s | %s | %s |" % (h["date"], h["total"], " | ".join(cells)))
        out.append("")
        noted = [h for h in rows if h.get("note")]
        if noted:
            out.append("What moved, and why:\n")
            for h in noted:
                out.append("- %s: %s" % (h["date"], h["note"]))
            out.append("")
        out.append("## Caveats\n")
        out.append("- Speed is measured on one vCPU in a sandbox, min of several interleaved "
                   "runs. Absolute milliseconds are not portable; only the ratio to another "
                   "language on the same machine is meaningful.")
        out.append("- Test counts and error codes are read from the source tree, not from a "
                   "run. Run `cargo test --workspace` for the current pass/fail state.")
        out.append("- The LLM-writability area is capped at 55 while the evaluation is "
                   "written by the same person who wrote the language.")
        out.append("")
        text = "\n".join(out) + "\n"
        if args.dry_run:
            print(text)
            return 0
        if args.check:
            return check(text, history)
        # The page also carries a provenance stamp and the counts it measures, so
        # "did the score move" is not enough to decide whether it needs writing: if
        # the bytes on disk already say what this run would write, leave them alone.
        on_disk = open(DOC, encoding="utf-8").read() if os.path.exists(DOC) else ""
        if not score_moved and not history_moved and on_disk == text:
            print("nothing to write: the page already says this (%d/100)" % total_now)
            return 0
        open(DOC, "w", encoding="utf-8").write(text)
        if score_moved:
            history.append(row_now)
        with open(HISTORY, "w", encoding="utf-8") as f:
            json.dump(history, f, indent=1)
            f.write("\n")
        print("wrote docs/SCOREBOARD.md and docs/scoreboard-history.json: %d/100%s"
              % (total_now, "" if score_moved else " (no new history row: the score did not move)"))
        # The page must be what the next run would write, byte for byte. One
        # pass is enough now that the arrows compare against the right row, but
        # a second pass is cheap and a stale page that passes silently is not.
        rc = check(text, history)
        if rc == 0:
            return 0
        if rc != 1:
            # 2 is "the page could not be checked", not "the page is fine".
            # The page is on disk, but nothing has confirmed it reproduces.
            return rc
        print("pass %d left the page stale; rewriting against the row it just "
              "appended" % (attempt + 1), file=sys.stderr)
    print("the scoreboard did not converge in three passes; the page is stale. "
          "This is a bug in bench/score.py, not in the tree.", file=sys.stderr)
    return 1

if __name__ == "__main__":
    sys.exit(main())
