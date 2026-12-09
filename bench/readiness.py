#!/usr/bin/env python3
"""Regenerate docs/READINESS-SCORE.md: one 0-100 number for launch readiness.

Six dimensions, fixed weights that add to 100. Every dimension is a short list
of checks, each worth a fixed number of points, and each check prints the value
it measured and the file that value came from. The score is the sum; nothing is
rounded to a round figure.

    python3 bench/readiness.py            # rescore and write the document
    python3 bench/readiness.py --dry-run  # print the table, write nothing
    python3 bench/readiness.py --check    # fail if the document is stale
    python3 bench/readiness.py --online   # refresh docs/readiness-external.json

What comes from the tree is counted here: files, tests, pages, workflow steps,
diagnostic codes, install paths. What can only be counted outside the tree -
stars, downloads, dependents - is read from docs/readiness-external.json, which
records the URL each number came from and the moment it was read. Nothing else
is a judgement call, and where a fact cannot be counted the check says so and
earns nothing.

No cargo, no build, no network unless --online is passed. Stdlib only.
"""

import argparse
import datetime
import json
import os
import re
import sys
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DOC = os.path.join(ROOT, "docs", "READINESS-SCORE.md")
EXTERNAL = os.path.join(ROOT, "docs", "readiness-external.json")

WEIGHTS = [
    ("install", "Install and run", 15),
    ("docs", "Documentation", 15),
    ("tests", "Tests and CI", 15),
    ("surface", "The language surface", 20),
    ("tooling", "Tooling", 15),
    ("ecosystem", "Ecosystem", 20),
]

BANDS = {
    "install": (
        "0-25 nothing downloadable: a source build is the only way in. 25-50 one "
        "platform has a binary, or the documented commands are stale. 50-75 every "
        "platform the release claims has a binary and a checksum, the commands on "
        "the install page are the ones the binary takes, and at least one path is "
        "exercised by a workflow. 75-100 every documented path is exercised end to "
        "end on the platform it names, so a path cannot rot without a red run."
    ),
    "docs": (
        "0-25 a README. 25-50 a tutorial and a reference that is written by hand. "
        "50-75 every page is validated at build time, every example is executed, "
        "and the reference is generated from the compiler. 75-100 that, plus every "
        "capability documented, every gap named on the published limits page, and "
        "the claims that can be tested are tests."
    ),
    "tests": (
        "0-25 a handful of smoke tests. 25-50 unit tests over the parser and the "
        "runtime. 50-75 integration and cross-backend parity tests, run on every "
        "push. 75-100 that, plus a second operating system that gates, a coverage "
        "number, and fuzzing."
    ),
    "surface": (
        "0-25 an expression evaluator. 25-50 scripts: values, control flow, "
        "functions. 50-75 programs that serve: modules, routes, templates, files, "
        "typed errors, checked arithmetic. 75-100 that, plus the constructs a "
        "mainstream language is expected to have: records, generics, closures, a "
        "package manager, a debugger. Each item on the checklist is worth the same; "
        "an item that exists but only on some backends is worth half."
    ),
    "tooling": (
        "0-25 a compiler with messages. 25-50 stable diagnostic codes and a "
        "formatter. 50-75 that, plus an editor integration that diagnoses and a "
        "playground a stranger can try in a browser. 75-100 all four, published, "
        "and tested."
    ),
    "ecosystem": (
        "0-25 nothing outside the project uses it. 25-50 a few outside users and "
        "one third-party library. 50-75 libraries written by other people and "
        "programs in the wild that depend on it. 75-100 a package registry with "
        "dependents, contributors who are not the author, and a project someone "
        "else ships."
    ),
}

def next_steps():
    """What would move each dimension, said against the tree it was measured in.

    Two of these name a gap that can close: the library pages and the playground.
    Once they are published, saying they are missing is the exact stale sentence
    this page exists to catch, so the words follow the same measurement the rows
    do instead of being written once and left to rot.
    """
    pages = web_library_pages()
    lib_docs = [name for name, _site, _linked in pages]
    lib_on_site = [name for name, _site, linked in pages if linked]
    lib_missing = [name for name, _site, linked in pages if not linked]
    has_playground = any("playground" in os.path.basename(p) for p in content_pages())
    if not lib_on_site:
        docs_next = (
            "Publish the framework library: `lib/midad-web` has eight pages on requests, "
            "responses, sessions, validation, passwords and views, and none of them is "
            "reachable from the site, which is the two points sitting at zero. The rest is "
            "smaller: name structured diagnostics and time zones on the published limits "
            "page, where neither appears today."
        )
    elif lib_missing:
        docs_next = (
            f"The library is on the site: {len(lib_on_site)} of its {len(lib_docs)} pages "
            f"are reachable from it, and {', '.join(lib_missing)} is not. That row earns "
            "its share now instead of nothing. What is left on this dimension is small: "
            "name structured diagnostics and time zones on the published limits page, "
            "where neither appears today."
        )
    else:
        docs_next = (
            f"The library is on the site: all {len(lib_docs)} pages of `lib/midad-web` are "
            "reachable from it, so the two points that were sitting at zero are back. What "
            "is left is small: name structured diagnostics and time zones on the published "
            "limits page, where neither appears today."
        )

    lsp_part = (
        "The language server diagnoses and does nothing else: completion, hover, code "
        "actions and formatting are the two points still on that row, and a VS Code "
        "client that starts it is what makes it visible in the editor most people use."
        if exists("crates/midad-lsp/src/main.rs") else
        "A language server is the largest single gap on this page: 4 points, and "
        "nothing partial about it."
    )
    playground_part = (
        "The playground is published and earns its two points"
        if has_playground else
        "The playground exists as an open pull request and earns nothing until it is on the site"
    )
    tooling_next = (
        f"{lsp_part} {playground_part}; the editor grammar earns half until it is "
        "published to the marketplace."
    )

    return {
        "install": (
            "Run each path on a clean machine in a workflow: download the published "
            "archive and unpack it, `cargo install midad`, `brew install "
            "midadlang/tap/midad`, and `sh install.sh` from a fresh clone. Each path that "
            "gets a job is worth another point on the install-paths row, and downloading and "
            "unpacking the published archive in that job is what turns the prebuilt "
            "archive from half a point into one."
        ),
        "docs": docs_next,
        "tests": (
            "Add a coverage measurement (`cargo llvm-cov` or `tarpaulin`) so the share of "
            "the code the suite reaches is a number instead of a guess: that is the two "
            "points sitting at zero. Fuzzing is three structured-mutation test files, and "
            "a coverage-guided fuzzer would earn the other point."
        ),
        "surface": (
            "The ten absent items are the roadmap's own list. Records, generics and "
            "closures are worth the most because each one unblocks programs the "
            "language cannot express today; a package manager with a lockfile is what "
            "turns `vendor` into something a stranger can depend on."
        ),
        "tooling": tooling_next,
        "ecosystem": (
            "This dimension moves when someone who is not us writes a program in "
            "midad. The measurable first steps are the ones already in reach: publish "
            "the editor extension, and put the language in front of a community that "
            "can try it without installing anything, which the playground page now "
            "makes possible."
        ),
    }


# ---------------------------------------------------------------------------
# reading the tree
# ---------------------------------------------------------------------------


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def exists(rel):
    return os.path.exists(os.path.join(ROOT, rel))


def grep(rel, needle):
    if not exists(rel):
        return False
    return needle in read(rel)


def count_matches(pattern, text, flags=0):
    return len(re.findall(pattern, text, flags))


def content_pages():
    out = []
    base = os.path.join(ROOT, "website", "content")
    for dirpath, _dirnames, filenames in os.walk(base):
        for name in filenames:
            if name.endswith(".md"):
                out.append(os.path.join(dirpath, name))
    return sorted(out)


def web_library_pages():
    """Each `lib/midad-web` document, the site page that carries it, and whether
    the site links that page.

    The first version of this check counted a library document as published when
    the string `midad-web/<name>` appeared anywhere in `website/content`. That
    asked prose to name a filename: the README's page is `web/index.md`, it never
    names its own source, and the row scored it missing while it was published at
    `/docs/web/`. What makes a page reachable is that the site has the page and
    links it from the navigation every page carries, so that is what this reads:
    `website/content/web/`, against the `NAV` list in `website/build.py`.
    """
    lib_dir = os.path.join(ROOT, "lib", "midad-web")
    lib_docs = [name for name in sorted(os.listdir(lib_dir)) if name.endswith(".md")]
    nav_paths = set(re.findall(r'\("(web/[a-z0-9-]+\.md)"', read("website/build.py")))
    out = []
    for name in lib_docs:
        site = "web/index.md" if name == "README.md" else f"web/{name}"
        out.append((name, site, site in nav_paths
                    and os.path.exists(os.path.join(ROOT, "website", "content", site))))
    return out


def external():
    if not exists(os.path.relpath(EXTERNAL, ROOT)):
        sys.exit("docs/readiness-external.json is missing; run with --online")
    with open(EXTERNAL, encoding="utf-8") as f:
        return json.load(f)


# ---------------------------------------------------------------------------
# the checks
# ---------------------------------------------------------------------------


class Check:
    def __init__(self, label, worth, measured, source, earned):
        self.label = label
        self.worth = float(worth)
        self.measured = measured
        self.source = source
        self.earned = round(float(earned), 2)


def install_checks(ext):
    release = read(".github/workflows/release.yml")
    targets = re.findall(r"- os: (\S+)\n\s+target: (\S+)\n\s+asset: (\S+)", release)
    assets = {a["name"] for a in ext["release"]["assets"]}
    complete = 0
    for _os, _target, asset in targets:
        if f"{asset}.tar.gz" in assets and f"{asset}.tar.gz.sha256" in assets:
            complete += 1
    first = Check(
        "release assets complete",
        4,
        f"{complete} of {len(targets)} targets carry both the archive and its checksum "
        f"on {ext['release']['latest']}",
        "`.github/workflows/release.yml` matrix, `docs/readiness-external.json`",
        round(4 * complete / max(len(targets), 1), 2),
    )

    smoke = ("prove the binary runs before it is published" in release
             and "new demo" in release and "check demo/main.md" in release)
    second = Check(
        "binary proven before it is published",
        4,
        (f"a release step runs `--version`, `midad new` and `midad check` on each of "
         f"the {len(targets)} targets before the upload") if smoke else "no such step",
        "`.github/workflows/release.yml`",
        4 if smoke else 0,
    )

    page = read("website/content/getting-started/install.md")
    paths = [
        ("Prebuilt archives", "half: the release job runs the binary it just built, not the "
                              "published archive, so nothing proves the archive unpacks to a "
                              "binary that runs", 0.5),
        ("With cargo", "none: no workflow runs `cargo install midad`", 0.0),
        ("With Homebrew", "none: no workflow runs `brew install`", 0.0),
        ("From a checkout", "half: CI runs `cargo build --release` on Linux and macOS, which "
                            "is what `install.sh` does, but the script itself is never run", 0.5),
    ]
    present = [p for p in paths if f"## {p[0]}" in page]
    verified = sum(p[2] for p in present)
    third = Check(
        "install paths a workflow exercises",
        4,
        f"{verified:g} of {len(present)} paths: " + "; ".join(
            f"{name}, {state}" for name, state, _score in present
        ),
        "`website/content/getting-started/install.md`, `.github/workflows/`",
        round(4 * verified / max(len(present), 1), 2),
    )

    version_gate = "{{version}}" in page
    usage_test = False
    for name in os.listdir(os.path.join(ROOT, "crates", "midad-cli", "tests")):
        text = read(os.path.join("crates", "midad-cli", "tests", name))
        if "no arguments" in text or "with no args" in text or "bare" in text:
            usage_test = True
    fourth = Check(
        "install page matches the binary",
        3,
        ("the page's version comes from `{{version}}`, which the site build refuses to "
         "render unless the binary agrees" if version_gate else "the page hardcodes a version")
        + ("; a test runs the binary with no arguments and checks the usage exit code"
           if usage_test else "; no test runs the binary with no arguments"),
        "`website/content/getting-started/install.md`, `website/build.py`, "
        "`crates/midad-cli/tests/`",
        (1.5 if version_gate else 0) + (1.5 if usage_test else 0),
    )
    return [first, second, third, fourth]


def docs_checks(ext):
    build = read("website/build.py")
    pages_yml = read(".github/workflows/pages.yml")

    validates = "expected exactly one <h1>" in build and "build.py --check" in pages_yml
    structural = Check(
        "page validation",
        3,
        ("every page is checked for one H1, a description, a canonical URL, a table "
         "header, a language on every code block and a link target that exists, and the "
         "site workflow builds twice and compares the bytes" if validates
         else "no page validation found"),
        "`website/build.py`, `.github/workflows/pages.yml`",
        3 if validates else 0,
    )

    examples = 0
    for path in content_pages():
        with open(path, encoding="utf-8") as f:
            examples += sum(1 for line in f if line.startswith("````midad"))
    runs = "def example_run" in build and "output does not match the page" in build
    executed = Check(
        "examples executed",
        3,
        (f"{examples} examples across the site's pages, each run at build time with its "
         "output compared against the text printed next to it") if runs else
        f"{examples} examples, no runner found",
        "`website/content/`, `website/build.py`",
        3 if runs and examples else 0,
    )

    spec_pages = sum(1 for name in (
        "reference/types.md", "reference/builtins.md", "reference/operators.md",
        "reference/layout.md", "reference/diagnostics.md") if name in build)
    codes = len(compiler_codes())
    reference = Check(
        "reference generated from the compiler",
        3,
        f"{spec_pages} reference pages from `midad spec` and `midad explain`, one page "
        f"per diagnostic code ({codes} codes), and the CLI page from the binary's own "
        "usage text",
        "`website/build.py` (`build_generated`), `midad spec --json`, `midad explain --json`",
        3 if spec_pages == 5 and "self.midad.usage()" in build else 0,
    )

    surface_items, absent_items = surface_checklist()
    documented = 0
    for name, _kind, anchor, _partial in surface_items:
        if anchor and exists(anchor):
            documented += 1
    limits = read("docs/LIMITS.md")
    named = 0
    unnamed = []
    stale = []
    for name, _kind, anchor, _partial in absent_items:
        if anchor.lower() not in tree_text().lower():
            stale.append(name)
        if anchor.lower() in limits.lower():
            named += 1
        else:
            unnamed.append(name)
    total = len(surface_items) + len(absent_items)
    coverage = Check(
        "surface and gaps covered",
        2,
        f"{documented} of {len(surface_items)} capabilities have a page; {named} of "
        f"{len(absent_items)} gaps are named in docs/LIMITS.md"
        + (f" (not named there: {', '.join(unnamed)})" if unnamed else "")
        + (f"; the checklist is stale for {', '.join(stale)}" if stale else ""),
        "`website/content/`, `docs/LIMITS.md`",
        round(2 * (documented + named) / max(total, 1), 2),
    )

    claim_tests = count_matches(r"#\[test\]", read("crates/midad-cli/tests/docs_claims.rs"))
    held = [name for name in ("scoreboard_sync.rs", "diagnostics_sync.rs",
                              "builtin_support_counts.rs", "docs_claims.rs")
            if exists(os.path.join("crates", "midad-cli", "tests", name))]
    claims = Check(
        "claims tested",
        2,
        f"{claim_tests} claim tests in `docs_claims.rs` (permissions, sentences, links), and "
        f"{len(held)} test files that hold a document to the thing that generates it",
        "`crates/midad-cli/tests/`",
        2 if claim_tests >= 3 and len(held) >= 4 else 0,
    )
    pages = web_library_pages()
    on_site = [name for name, _site, linked in pages if linked]
    missing = [name for name, _site, linked in pages if not linked]
    library = Check(
        "shipped library documented",
        2,
        f"`lib/midad-web` holds {len(pages)} pages ({', '.join(n for n, _s, _l in pages)}); "
        + (f"{len(on_site)} of them have a page on the site, linked from its navigation"
           + (f" ({', '.join(missing)} does not)" if missing else "")
           if on_site else
           "none of them has a page on the site, so sessions, validation, passwords "
           "and views are documented only for someone who has the repository or has "
           "vendored the library"),
        "`lib/midad-web/`, `website/content/web/`, `website/build.py` (`NAV`)",
        round(2 * len(on_site) / max(len(pages), 1), 2),
    )
    return [structural, executed, reference, coverage, claims, library]


def tests_checks(ext):
    test_files = []
    for dirpath, _dirnames, filenames in os.walk(os.path.join(ROOT, "crates")):
        if os.path.basename(dirpath) == "tests":
            for name in filenames:
                if name.endswith(".rs"):
                    test_files.append(os.path.join(dirpath, name))
    tests = count_matches(r"#\[test\]", tree_text())
    test_lines = 0
    for path in test_files:
        with open(path, encoding="utf-8") as f:
            test_lines += sum(1 for _ in f)
    prod_lines = 0
    for dirpath, _dirnames, filenames in os.walk(os.path.join(ROOT, "crates")):
        if os.path.basename(dirpath) == "tests":
            continue
        for name in filenames:
            if name.endswith(".rs"):
                with open(os.path.join(dirpath, name), encoding="utf-8") as f:
                    prod_lines += sum(1 for _ in f)
    ratio = test_lines / max(prod_lines, 1)
    size = Check(
        "suite size",
        4,
        f"{tests} tests in {len(test_files)} integration files; {test_lines} test lines "
        f"against {prod_lines} lines of Rust outside `tests/` ({ratio:.2f} lines per line)",
        "`crates/*/tests/`, `crates/*/src/`",
        4 if tests >= 500 and ratio >= 0.4 else (2 if tests >= 250 else 0),
    )

    gates = [
        ("clippy, warnings as errors", "cargo clippy --workspace --all-targets -- -D warnings"),
        ("the whole test suite", "cargo test --workspace"),
        ("native-handler parity", "--features native-handlers"),
        ("framework copies identical", "bench/framework_copies.py"),
        ("example parity across backends", "bench/examples_parity.py --check"),
        ("the permission corpus", "security/permissions/run.sh"),
        ("the site build and its determinism", "website/build.py --check"),
        ("every prerendered page is visible", "check_visible.mjs"),
        ("the eval reference solutions", "eval/run.py --refs"),
        ("the committed site page is the export of site.md", "git diff --exit-code -- site/index.html"),
    ]
    workflows = "".join(read(os.path.join(".github", "workflows", name))
                        for name in sorted(os.listdir(os.path.join(ROOT, ".github", "workflows"))))
    present = [name for name, needle in gates if needle in workflows]
    gating = Check(
        "gates on every push",
        4,
        f"{len(present)} of {len(gates)}: " + ", ".join(present),
        "`.github/workflows/ci.yml`, `.github/workflows/pages.yml`",
        round(4 * len(present) / len(gates), 2),
    )

    macos = read(".github/workflows/ci.yml")
    macos_block = ""
    if "\n  test-macos:" in macos:
        macos_block = re.split(r"\n  [A-Za-z]", macos.split("\n  test-macos:", 1)[1], 1)[0]
    blocking = bool(macos_block) and "continue-on-error: true" not in macos_block
    second_os = Check(
        "a second operating system",
        3,
        ("the macOS job runs clippy and the whole suite with no `continue-on-error`, "
         "so a macOS-only failure fails the run" if blocking else
         "the macOS job runs but carries `continue-on-error: true`, so a macOS-only "
         "failure is reported and does not fail the run"),
        "`.github/workflows/ci.yml` (`test-macos`)",
        3 if blocking else 1.5,
    )

    coverage_tools = ("llvm-cov", "tarpaulin", "grcov", "codecov")
    measured = any(tool in workflows or tool in read("Cargo.toml") for tool in coverage_tools)
    coverage = Check(
        "coverage",
        2,
        "no coverage tool is configured" if not measured else "a coverage tool is configured",
        "`.github/workflows/`, `Cargo.toml`",
        2 if measured else 0,
    )

    fuzz_files = [name for name in os.listdir(os.path.join(ROOT, "crates", "midad-core", "tests"))
                  if name.startswith("fuzz")]
    # A cargo-fuzz target is `fuzz/fuzz_targets/*.rs` driven by libfuzzer-sys, not
    # any directory named `fuzz`: the harness in `fuzz/` here builds its own cases
    # and is not coverage-guided, so counting the directory would earn a point for
    # something the repository does not have.
    fuzz_targets = []
    targets_dir = os.path.join(ROOT, "fuzz", "fuzz_targets")
    if os.path.isdir(targets_dir):
        fuzz_targets = [name for name in os.listdir(targets_dir) if name.endswith(".rs")]
    cargo_fuzz = bool(fuzz_targets) or "cargo-fuzz" in workflows
    fuzzing = Check(
        "fuzzing",
        2,
        f"{len(fuzz_files)} structured-mutation test files ({', '.join(sorted(fuzz_files))}); "
        + ("a cargo-fuzz target exists" if cargo_fuzz
           else "no coverage-guided fuzzer (the harness in `fuzz/` builds its own cases)"),
        "`crates/midad-core/tests/`, `fuzz/`",
        2 if cargo_fuzz else (1 if fuzz_files else 0),
    )
    return [size, gating, second_os, coverage, fuzzing]


def compiler_codes():
    """Every diagnostic code the compiler source defines, and nothing else.

    Counting them out of the whole tree would also count the codes quoted in
    prose, which is how a page would end up with 92 codes for a compiler that
    has 91.
    """
    codes = set()
    for dirpath, _dirnames, filenames in os.walk(os.path.join(ROOT, "crates")):
        if os.sep + "src" not in dirpath + os.sep:
            continue
        for name in filenames:
            if name.endswith(".rs"):
                with open(os.path.join(dirpath, name), encoding="utf-8", errors="replace") as f:
                    codes |= set(re.findall(r'E[0-9]{4}', f.read()))
    return codes


def surface_checklist():
    """The checklist, anchored to the tree.

    A capability counts as present when the page or file that exercises it is
    there; an item that exists only on some backends is marked partial. An
    absent item is anchored to the sentence in the tree that says it is missing,
    so if the language gains it and the sentence is updated, the check stops
    matching and the score has to be argued again rather than drifting.
    """
    present = [
        ("variables, assignment and mutation", "page", "website/content/handbook/mutation.md", 1.0),
        ("checked integer arithmetic, where overflow is an error and not a wrong number", "page",
         "website/content/handbook/types.md", 1.0),
        ("strings and interpolation", "page", "website/content/handbook/types.md", 1.0),
        ("lists", "page", "website/content/learn/05-lists-and-maps.md", 1.0),
        ("maps", "page", "website/content/learn/05-lists-and-maps.md", 1.0),
        ("`option` and `result`, with `if let`", "page", "website/content/handbook/errors.md", 1.0),
        ("loops, including a parallel for", "page", "website/content/handbook/control-flow.md", 1.0),
        ("functions with parameters and recursion", "page", "website/content/handbook/functions.md", 1.0),
        ("modules and imports across files", "page", "website/content/handbook/modules.md", 1.0),
        ("HTTP routes and a server", "page", "website/content/handbook/routes.md", 1.0),
        ("HTML templates with `if` and `for`", "page", "website/content/handbook/templates.md", 1.0),
        ("JSON parse and stringify", "page", "website/content/handbook/types.md", 1.0),
        ("files, with directory grants", "page", "website/content/learn/07-files-and-grants.md", 1.0),
        ("SQLite: parameterised queries and transactions", "page",
         "website/content/handbook/database.md", 0.5),
        ("native libraries through FFI", "page", "website/content/handbook/native.md", 1.0),
        ("permissions declared in the frontmatter and checked", "page",
         "website/content/handbook/permissions.md", 1.0),
        ("time builtins", "page", "website/content/handbook/types.md", 1.0),
        ("project scaffolding and a layout the compiler enforces", "page",
         "website/content/handbook/layout.md", 1.0),
    ]
    absent = [
        ("user-defined records or structs", "doc", "No structs, records, enums or classes", 0),
        ("enums or sum types", "doc", "No structs, records, enums or classes", 0),
        ("generics or typed collections", "doc", "No generics, no closures, no function values", 0),
        ("closures and function values", "doc", "No generics, no closures, no function values", 0),
        ("a package manager with a lockfile and a registry", "doc",
         "Imports exist, a package manager does not", 0),
        ("`test` blocks and a test runner", "doc", "No tests framework and no debugger", 0),
        ("a debugger", "doc", "No tests framework and no debugger", 0),
        ("decimals for money", "doc", "No decimal", 0),
        ("time zones and local time", "doc", "UTC only, no local time zones", 0),
        ("structured diagnostics in JSON for editors", "doc", "Structured diagnostics", 0),
    ]
    return present, absent


def surface_checks(ext):
    present, absent = surface_checklist()
    total = len(present) + len(absent)
    per = 20.0 / total
    earned = 0.0
    undocumented = []
    stale = []
    for name, _kind, anchor, partial in present:
        if not exists(anchor):
            undocumented.append(name)
            continue
        earned += per * partial
    for name, _kind, anchor, _partial in absent:
        if anchor.lower() not in tree_text().lower():
            stale.append(name)
    partial_items = [name for name, _k, _a, p in present if p < 1.0]
    credit = earned / per
    measured = (
        f"{credit:g} of {total} checklist items"
        + (f"; {len(partial_items)} of them {'counts' if len(partial_items) == 1 else 'count'} "
           f"half because {'it works' if len(partial_items) == 1 else 'they work'} on some "
           f"backends only ({'; '.join(partial_items)})" if partial_items else "")
        + ". "
        f"{len(absent)} items are absent: {', '.join(name for name, _k, _a, _p in absent)}"
    )
    if undocumented:
        measured += f". No page found for: {', '.join(undocumented)}"
    if stale:
        measured += f". The tree no longer says this is missing for: {', '.join(stale)}"
    return [Check(
        "the checklist, item by item",
        20,
        measured,
        "`website/content/` for what exists, `docs/LIMITS.md` and `docs/ROADMAP.md` for what does not",
        round(earned, 2),
    )]


def tooling_checks(ext):
    codes = sorted(compiler_codes())
    tests_text = ""
    for dirpath, _dirnames, filenames in os.walk(os.path.join(ROOT, "crates")):
        if os.path.basename(dirpath) != "tests":
            continue
        for name in filenames:
            if name.endswith(".rs"):
                with open(os.path.join(dirpath, name), encoding="utf-8", errors="replace") as f:
                    tests_text += f.read()
    asserted = sum(1 for code in codes if code in tests_text)
    json_form = "structured diagnostics" in read("docs/ROADMAP.md").lower() and "not built" in read("docs/ROADMAP.md").lower()
    diagnostics = Check(
        "diagnostics",
        4,
        f"{len(codes)} codes, {asserted} of them named by a test, one page per code; "
        + ("no JSON form (`docs/ROADMAP.md` says it is not built)" if json_form else "a JSON form exists"),
        "`crates/midad-core/`, `crates/midad-cli/tests/error_codes.rs`, `midad explain --json`",
        3.5 if json_form else 4,
    )
    fmt_page = exists("website/content/cli/fmt.md")
    fmt_test = exists("crates/midad-cli/tests/fmt_dir.rs")
    formatter = Check(
        "formatter",
        3,
        f"`midad fmt` and `midad fmt --check`; page {('yes' if fmt_page else 'no')}, "
        f"directory test {('yes' if fmt_test else 'no')}",
        "`website/content/cli/fmt.md`, `crates/midad-cli/tests/fmt_dir.rs`",
        3 if fmt_page and fmt_test else (1.5 if fmt_page or fmt_test else 0),
    )
    # The server is in the tree when its crate is, and it does more than diagnose
    # when it advertises completion. Partial credit for the part that exists is
    # the same rule the editor grammar and the formatter rows already use.
    lsp_source = read("crates/midad-lsp/src/main.rs") if exists("crates/midad-lsp/src/main.rs") else ""
    lsp_absent = not lsp_source
    lsp_complete = "completionProvider" in lsp_source
    lsp = Check(
        "language server",
        4,
        ("none: no `crates/midad-lsp`, and `docs/LIMITS.md` says nothing in an editor "
         "diagnoses, completes or hovers"
         if lsp_absent else
         "`crates/midad-lsp` publishes the checker's diagnostics over stdio on `didOpen`, "
         "`didChange` and `didClose`; no completion, hover, code actions or formatting, "
         "and no editor client shipped for it"
         if not lsp_complete else
         "`crates/midad-lsp` diagnoses, completes and hovers"),
        "`crates/midad-lsp/`, `docs/EDITORS.md`",
        0 if lsp_absent else (4 if lsp_complete else 2),
    )
    playground = Check(
        "playground",
        2,
        ("not on the site: no playground page in `website/content/`, and the WebAssembly "
         "playground is an open pull request against main"
         if not any("playground" in os.path.basename(p) for p in content_pages())
         else "a playground page is published"),
        ("`website/content/playground.md`"
         if any("playground" in os.path.basename(p) for p in content_pages())
         else "`website/content/`, pull request 12"),
        0 if not any("playground" in os.path.basename(p) for p in content_pages()) else 2,
    )
    grammar = exists("editors/vscode/syntaxes/midad.tmLanguage.json")
    published = "No marketplace publication" not in read("editors/vscode/README.md")
    editor = Check(
        "editor grammar",
        2,
        ("a TextMate grammar and a language configuration in `editors/vscode/`, installed by "
         "copying the folder; "
         + ("published to the marketplace" if published else "not published to the marketplace")),
        "`editors/vscode/`",
        2 if grammar and published else (1 if grammar else 0),
    )
    return [diagnostics, formatter, lsp, playground, editor]


def ecosystem_checks(ext):
    libs = [name for name in os.listdir(os.path.join(ROOT, "lib"))
            if os.path.isdir(os.path.join(ROOT, "lib", name))] if exists("lib") else []
    third_party_libs = [name for name in libs if name != "midad-web"]
    libraries = Check(
        "third-party libraries",
        4,
        f"{len(third_party_libs)} third-party libraries in `lib/`; the one library there "
        f"(`{', '.join(libs)}`) is written in midad by this project",
        "`lib/`",
        4 if third_party_libs else 0,
    )
    own = set(ext["crates"].keys())
    reverse = sorted({name for crate in ext["crates"].values()
                      for name in crate.get("reverse_dep_crates", []) if name not in own})
    dependents = Check(
        "dependents",
        4,
        f"{len(reverse)} third-party reverse dependencies across {len(own)} published "
        "crates" + (f" ({', '.join(reverse)})" if reverse else
                    "; the only dependents are midad's own crates"),
        "crates.io reverse-dependency API, `docs/readiness-external.json`",
        4 if len(reverse) >= 3 else (2 if reverse else 0),
    )
    gh = ext["github"]
    outside = gh["contributors_outside_owner"]
    users = Check(
        "people outside the project",
        4,
        f"{gh['stars']} stars, {gh['forks']} forks, {gh['watchers']} watchers, "
        f"{outside} contributors who are not the owner",
        "GitHub API, `docs/readiness-external.json`",
        4 if outside >= 3 else (2 if outside else 0),
    )
    channels = {
        "crates.io": any(c["downloads"] > 0 for c in ext["crates"].values()),
        "a Homebrew tap": exists("packaging/homebrew/midad.rb"),
        "an editor marketplace": "No marketplace publication" not in read("editors/vscode/README.md"),
        "npm": ext.get("npm", {}).get("published", False),
    }
    present = [name for name, ok in channels.items() if ok]
    distribution = Check(
        "install channels",
        4,
        f"{len(present)} of {len(channels)}: " + ", ".join(present),
        "`packaging/homebrew/`, `editors/vscode/`, `docs/readiness-external.json`",
        round(4 * len(present) / len(channels), 2),
    )
    downloads = sum(c["downloads"] for c in ext["crates"].values())
    usage = Check(
        "downloads",
        4,
        f"{downloads} downloads across the four published crates since the first release; "
        "they cannot be separated from the project's own release runs",
        "crates.io API, `docs/readiness-external.json`",
        4 if downloads >= 10000 else (2 if downloads >= 1000 else 0),
    )
    return [libraries, dependents, users, distribution, usage]


# ---------------------------------------------------------------------------
# the document
# ---------------------------------------------------------------------------


def tree_text():
    """Every .rs and .md file in the repository, read once."""
    if getattr(tree_text, "_cache", None) is None:
        parts = []
        for base in ("crates", "website/content", "docs", "editors"):
            for dirpath, _dirnames, filenames in os.walk(os.path.join(ROOT, base)):
                for name in sorted(filenames):
                    if name.endswith((".rs", ".md")):
                        with open(os.path.join(dirpath, name), encoding="utf-8", errors="replace") as f:
                            parts.append(f.read())
        tree_text._cache = "\n".join(parts)
    return tree_text._cache


def score():
    ext = external()
    results = []
    for key, title, weight in WEIGHTS:
        checks = {
            "install": install_checks,
            "docs": docs_checks,
            "tests": tests_checks,
            "surface": surface_checks,
            "tooling": tooling_checks,
            "ecosystem": ecosystem_checks,
        }[key](ext)
        worth = sum(c.worth for c in checks)
        earned = sum(c.earned for c in checks)
        # A dimension whose checks do not add up to its weight would make the
        # total a different number from the sum of its parts, so it is an error
        # and not something to round away.
        if abs(worth - weight) > 0.001:
            sys.exit(f"{key}: checks are worth {worth}, the weight is {weight}")
        results.append((key, title, weight, checks, earned))
    return results


def fmt(n):
    text = f"{n:.2f}".rstrip("0").rstrip(".")
    return text if text else "0"


def render(results):
    ext = external()
    total = sum(earned for _k, _t, _w, _c, earned in results)
    lines = []
    lines.append("# Readiness score")
    lines.append("")
    lines.append(
        "One number for how close midad is to being a language you can put in front of "
        "someone else, and the working behind it. Six dimensions, fixed weights that add "
        "to 100. Every dimension is a short list of checks, each worth a fixed number of "
        "points, and each check prints what it measured and the file it measured it in. "
        "The score is the sum of the rows. Nothing here is a feeling, and nothing is "
        "rounded to make a round number."
    )
    lines.append("")
    lines.append(f"## {fmt(total)} of 100")
    lines.append("")
    lines.append("| dimension | weight | score | what it asks |")
    lines.append("| --- | ---: | ---: | --- |")
    asks = {
        "install": "can someone go from nothing to a running program on the platforms we name",
        "docs": "can someone learn the language from the site, and is it still true",
        "tests": "does the suite catch what breaks, and does a gate stop it",
        "surface": "can the language express the programs people write",
        "tooling": "diagnostics, a formatter, an editor, a playground",
        "ecosystem": "does anyone who is not us use it",
    }
    for key, title, weight, _checks, earned in results:
        lines.append(f"| {title} | {weight} | {fmt(earned)} | {asks[key]} |")
    lines.append(f"| **total** | **100** | **{fmt(total)}** | |")
    lines.append("")
    lines.append(
        "The arithmetic, in one line: "
        + " + ".join(fmt(earned) for _k, _t, _w, _c, earned in results)
        + f" = {fmt(total)}."
    )
    lines.append("")
    lines.append(
        "A check earns the share of its points its measurement supports, and a check "
        "that cannot be counted earns nothing and says so in its row; no dimension is "
        "renormalised to hide a hole. The external numbers - stars, downloads, "
        "dependents - were read "
        f"on {ext['measured_at'][:10]} and every one carries the URL it came from in "
        "`docs/readiness-external.json`."
    )
    lines.append("")
    for index, (key, title, weight, checks, earned) in enumerate(results, start=1):
        lines.append(f"## {index}. {title} - {fmt(earned)} of {weight}")
        lines.append("")
        bands = re.sub(r"(?<![\d-])(\d{1,2}-\d{2,3})(?= )", r"**\1**", BANDS[key])
        lines.append(f"**Bands**, as a share of the {weight} points. {bands}")
        lines.append("")
        lines.append("| check | measured, and where it came from | earned |")
        lines.append("| --- | --- | ---: |")
        for check in checks:
            lines.append(
                f"| {check.label} | {check.measured} ({check.source}) "
                f"| {fmt(check.earned)} of {fmt(check.worth)} |"
            )
        lines.append(f"| **dimension** | **the rows above, added up** "
                     f"| **{fmt(earned)} of {weight}** |")
        lines.append("")
        lines.append(f"**How to move it.** {next_steps()[key]}")
        lines.append("")
    lines.append("## What could not be measured")
    lines.append("")
    lines.append(
        "These are the measurements this page does not have. Each one is named here "
        "instead of being guessed at, and none of them is counted in the total in "
        "either direction."
    )
    lines.append("")
    lines.append(
        "- **A stranger installing it unaided.** No one who is not the author has "
        "installed midad yet, so no path has been observed from the outside. The "
        "install rows count what is exercised by a workflow, which is the closest "
        "measurable thing."
    )
    lines.append(
        "- **Whether a reader understands the documentation.** There is no reader "
        "feedback, no search log and no comprehension study. The documentation rows "
        "count what the build can prove: pages validated, examples executed, "
        "reference generated."
    )
    lines.append(
        "- **Line coverage.** No coverage tool is configured, so the share of the "
        "code the tests reach is not a number we have. The suite's size is measured; "
        "its reach is not."
    )
    lines.append(
        "- **How much of a real program the language can express.** The surface "
        "checklist counts constructs, not the fraction of a real application they "
        "add up to. No conformance corpus exists to measure that."
    )
    lines.append(
        "- **Code in the wild.** Searching public code for midad programs needs an "
        "authenticated code search, which was not run; stars, forks, dependents and "
        "downloads are what the ecosystem rows rest on."
    )
    lines.append("")
    lines.append("## How to disagree")
    lines.append("")
    lines.append(
        "Every number above is one row, and every row names the file it was measured "
        "in. To argue with the total, point at a row: a check that measures the wrong "
        "thing, a measurement that is out of date, or a weight that puts too much on "
        "one dimension. Change the row and rerun `python3 bench/readiness.py`; the "
        "document is generated, and a test fails when it and the generator disagree."
    )
    lines.append("")
    lines.append(
        "This is not the same score as `docs/SCOREBOARD.md`. That one measures the "
        "health of the code with its own areas and weights; this one measures whether "
        "the language is ready for someone else to use. Neither is an average of the "
        "other, and a good score on one does not imply the other."
    )
    lines.append("")
    lines.append(
        "Generated by `bench/readiness.py` from the tree it runs in. "
        f"External numbers read {ext['measured_at'][:10]} from "
        + ", ".join(ext["sources"]) + "."
    )
    lines.append("")
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# refreshing the external numbers
# ---------------------------------------------------------------------------


def fetch_json(url):
    req = urllib.request.Request(url, headers={
        "User-Agent": "midad-readiness (https://github.com/midadlang/midad)",
        "Accept": "application/vnd.github+json",
    })
    with urllib.request.urlopen(req, timeout=30) as response:
        return json.load(response)


def online():
    now = datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0)
    repo = fetch_json("https://api.github.com/repos/midadlang/midad")
    releases = fetch_json("https://api.github.com/repos/midadlang/midad/releases")
    contributors = fetch_json("https://api.github.com/repos/midadlang/midad/contributors")
    latest = releases[0]
    crates = {}
    for name in ("midad", "midad-core", "midad-rt", "midad-native"):
        crate = fetch_json(f"https://crates.io/api/v1/crates/{name}")
        reverse = fetch_json(f"https://crates.io/api/v1/crates/{name}/reverse_dependencies")
        crates[name] = {
            "downloads": crate["crate"]["downloads"],
            "recent_downloads": crate["crate"].get("recent_downloads"),
            "versions": [v["num"] for v in crate["versions"]],
            "reverse_deps": reverse["meta"]["total"],
            "reverse_dep_crates": sorted({v["crate"] for v in reverse.get("versions", [])}),
            "url": f"https://crates.io/api/v1/crates/{name}",
        }
    data = {
        "measured_at": now.isoformat().replace("+00:00", "Z"),
        "sources": [
            "https://api.github.com/repos/midadlang/midad",
            "https://api.github.com/repos/midadlang/midad/releases",
            "https://api.github.com/repos/midadlang/midad/contributors",
            "https://crates.io/api/v1/crates/midad",
        ],
        "github": {
            "repo": "midadlang/midad",
            "stars": repo["stargazers_count"],
            "forks": repo["forks_count"],
            "watchers": repo["subscribers_count"],
            "open_issues": repo["open_issues_count"],
            "contributors_outside_owner": sum(
                1 for c in contributors if c["login"] != "elbayoumi"),
            "contributors": [{"login": c["login"], "commits": c["contributions"]}
                             for c in contributors],
        },
        "release": {
            "latest": latest["tag_name"],
            "published_at": latest["published_at"],
            "assets": [{"name": a["name"], "downloads": a["download_count"]}
                       for a in latest["assets"]],
            "downloads_all_releases": sum(
                a["download_count"] for r in releases for a in r["assets"]),
        },
        "crates": crates,
        "npm": {"published": False},
    }
    with open(EXTERNAL, "w", encoding="utf-8") as f:
        json.dump(data, f, indent=2, sort_keys=False)
        f.write("\n")
    print(f"wrote {os.path.relpath(EXTERNAL, ROOT)}: {data['measured_at']}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--online", action="store_true")
    args = parser.parse_args()

    if args.online:
        online()
        if not (args.check or args.dry_run):
            return

    results = score()
    text = render(results)
    if args.dry_run or args.check:
        for key, title, weight, _checks, earned in results:
            print(f"{title:<24} {fmt(earned):>5} of {weight}")
        print(f"{'total':<24} {fmt(sum(r[4] for r in results)):>5} of 100")
        if args.check:
            if not exists(os.path.relpath(DOC, ROOT)):
                sys.exit("docs/READINESS-SCORE.md is missing; run python3 bench/readiness.py")
            with open(DOC, encoding="utf-8") as f:
                have = f.read()
            if have != text:
                sys.exit("docs/READINESS-SCORE.md is stale: run python3 bench/readiness.py "
                         "and commit the result")
        return
    with open(DOC, "w", encoding="utf-8") as f:
        f.write(text)
    print(f"wrote {os.path.relpath(DOC, ROOT)}")
    for key, title, weight, _checks, earned in results:
        print(f"{title:<24} {fmt(earned):>5} of {weight}")
    print(f"{'total':<24} {fmt(sum(r[4] for r in results)):>5} of 100")


if __name__ == "__main__":
    main()
