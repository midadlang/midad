#![allow(clippy::expect_used)]

//! The documentation claims that a test can check.
//!
//! Every finding in `docs/REVIEW.md` about the docs was the same shape: a
//! sentence that was true when it was written and quietly stopped being true.
//! Prose cannot be tested, but a list of permission names, a link target and a
//! handful of sentences can, so those are held here. When a claim below becomes
//! false, this test fails with the file and the sentence.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> String {
    let p = root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// The permission names the code actually has, read from the struct the
/// frontmatter deserializes into.
fn permissions_in_code() -> BTreeSet<String> {
    let src = read("crates/midad-core/src/ast.rs");
    let start = src
        .find("pub struct Permissions {")
        .expect("ast.rs has a Permissions struct");
    let body = &src[start..];
    let end = body.find("\n}").expect("Permissions struct ends");
    let mut out = BTreeSet::new();
    for line in body[..end].lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("pub ") {
            if let Some(name) = rest.split(':').next() {
                let name = name.trim();
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    out.insert(name.to_string());
                }
            }
        }
    }
    assert!(out.len() >= 5, "parsed too few permissions: {out:?}");
    out
}

/// The permission names the README's security model lists.
fn permissions_in_readme() -> BTreeSet<String> {
    let readme = read("README.md");
    let start = readme
        .find("Permissions are declared per program (")
        .expect("README still has a permission list");
    let rest = &readme[start..];
    let open = rest.find('(').expect("list opens");
    let close = rest.find(')').expect("list closes");
    rest[open + 1..close]
        .split(',')
        .map(|n| n.trim().trim_matches('`').to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

#[test]
fn the_readme_lists_every_permission_the_code_has() {
    let code = permissions_in_code();
    let docs = permissions_in_readme();
    assert_eq!(
        docs, code,
        "README security model and Permissions in ast.rs disagree"
    );
}

/// Sentences that were true once. Each entry is the file, the sentence that must
/// not come back, and what is true instead, so a failure explains itself.
const STALE: &[(&str, &str, &str)] = &[
    (
        "README.md",
        "HTTP is interpreter-only",
        "a --features native-handlers build compiles route handlers to C",
    ),
    (
        "docs/READINESS.md",
        "Nothing is logged per request",
        "MIDAD_REQUEST_LOG=1 logs a line per request",
    ),
    (
        "docs/READINESS.md",
        "UTC only, no local time zones",
        "time.iso and time.date take a fixed offset such as \"+02:00\"; a zone name is still refused because no database is bundled",
    ),
    (
        "website/content/handbook/time.md",
        "No timezone conversion",
        "time.iso and time.date take a fixed offset, so a page does not do the arithmetic itself",
    ),
    (
        "docs/LLM-BRIEF.md",
        "`time.iso(x: number) -> string`",
        "time.iso takes an optional offset: time.iso(x: number, offset?: string)",
    ),
    (
        "docs/READINESS.md",
        "the C backend refuses those builtins by name",
        "db.* works on the C path, with a differential test",
    ),
    (
        "docs/DATABASE.md",
        "still refuse `db.*` by name",
        "a Cranelift build answers every db.* call except db.query, which refuses by name",
    ),
    (
        "docs/NATIVE.md",
        "needs a calling convention to a loaded library",
        "a Cranelift build answers the db.* calls and refuses db.query by name",
    ),
    (
        "docs/SECURITY.md",
        "No dependency audit has been run",
        "a cargo audit job runs in CI, advisory only",
    ),
    (
        "EVAL.md",
        "no LLM was run",
        "bench/llm runs are written up in docs/LLM-EVAL.md",
    ),
    (
        "docs/READINESS.md",
        "`random.bytes(n)`, `crypto.sha256`",
        "crypto.sha256, hmac, pbkdf2, hex and random.hex are built; the unbuilt one is random.bytes, and random.hex(n) is what ships",
    ),
    (
        "docs/READINESS.md",
        "Cookie and session helpers in `lib/midad-web`",
        "lib/midad-web ships session.md and passwords.md",
    ),
    (
        "docs/ROADMAP.md",
        "Not built: a single stdlib table",
        "BUILTIN-SUPPORT.md is the measured table and midad spec --json carries arity and types; what is missing is one source both read",
    ),
];

#[test]
fn no_doc_claims_something_the_code_stopped_doing() {
    let mut bad = Vec::new();
    for (file, sentence, truth) in STALE {
        if read(file).contains(sentence) {
            bad.push(format!("{file} still says {sentence:?}; {truth}"));
        }
    }
    assert!(bad.is_empty(), "stale doc claims:\n{}", bad.join("\n"));
}

/// A doc sentence that says a library helper is missing, paired with the symbol
/// that would make it false. The two must agree: the sentence belongs in the
/// docs only while the symbol is absent, and it must be there when the symbol
/// is. `docs/READINESS.md` went on saying there was no cookie parser for two
/// releases after `cookie()` shipped in `lib/midad-web/session.md`; a list of
/// sentences to avoid would not have caught a differently worded version of the
/// same mistake, so the claim is held against the code instead.
const HELPER_CLAIMS: &[(&str, &str, &str, &str)] = &[
    (
        "docs/READINESS.md",
        "No cookie parser in the library yet",
        "lib/midad-web/session.md",
        "function cookie(",
    ),
    (
        "docs/READINESS.md",
        "No password hashing helper in the library yet",
        "lib/midad-web/passwords.md",
        "function hash_password(",
    ),
];

#[test]
fn a_doc_does_not_say_a_helper_is_missing_while_it_exists() {
    let mut bad = Vec::new();
    for (doc, sentence, helper, symbol) in HELPER_CLAIMS {
        let says_missing = read(doc).contains(sentence);
        let exists = read(helper).contains(symbol);
        match (says_missing, exists) {
            (true, true) => bad.push(format!(
                "{doc} says {sentence:?}, but {helper} has {symbol}"
            )),
            (false, false) => bad.push(format!(
                "{helper} has no {symbol}, and {doc} does not say {sentence:?}"
            )),
            _ => {}
        }
    }
    assert!(
        bad.is_empty(),
        "doc claims about library helpers that disagree with the library:\n{}",
        bad.join("\n")
    );
}

/// Every relative link in the docs and the README points at a file that exists.
/// A moved page is the cheapest way for docs to start lying.
#[test]
fn every_relative_link_resolves() {
    let mut files = vec![
        "README.md".to_string(),
        "EVAL.md".to_string(),
        "CHANGELOG.md".to_string(),
        "CONTRIBUTING.md".to_string(),
    ];
    let docs = root().join("docs");
    let mut names: Vec<_> = std::fs::read_dir(&docs)
        .expect("docs directory")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".md"))
        .collect();
    names.sort();
    for n in names {
        files.push(format!("docs/{n}"));
    }

    let mut broken = Vec::new();
    for rel in &files {
        let text = read(rel);
        let dir = Path::new(rel).parent().map(|p| p.to_path_buf()).unwrap_or_default();
        for target in link_targets(&text) {
            if target.starts_with("http://")
                || target.starts_with("https://")
                || target.starts_with("mailto:")
                || target.starts_with('#')
                || target.is_empty()
            {
                continue;
            }
            let path = target.split('#').next().unwrap_or("");
            if path.is_empty() {
                continue;
            }
            let resolved = if path.starts_with('/') {
                root().join(path.trim_start_matches('/'))
            } else {
                root().join(&dir).join(path)
            };
            if !resolved.exists() {
                broken.push(format!("{rel}: {target}"));
            }
        }
    }
    assert!(broken.is_empty(), "links that go nowhere:\n{}", broken.join("\n"));
}

fn link_targets(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b']' && bytes[i + 1] == b'(' {
            let mut j = i + 2;
            let mut depth = 1;
            while j < bytes.len() {
                if bytes[j] == b'(' {
                    depth += 1;
                } else if bytes[j] == b')' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                j += 1;
            }
            if j <= bytes.len() {
                out.push(text[i + 2..j].trim().to_string());
            }
            i = j;
        }
        i += 1;
    }
    out
}

#[test]
fn the_link_scanner_finds_what_it_should() {
    let found = link_targets("see [a](b.md) and [c](https://x.example/y) and ![i](img/p.png)");
    assert_eq!(found, vec!["b.md", "https://x.example/y", "img/p.png"]);
}

/// The version `[workspace.package]` declares.
fn workspace_version() -> String {
    let cargo = read("Cargo.toml");
    let start = cargo
        .find("[workspace.package]")
        .expect("Cargo.toml still has a [workspace.package] table");
    for line in cargo[start..].lines().skip(1) {
        let line = line.trim();
        if line.starts_with('[') {
            break;
        }
        if let Some(rest) = line.strip_prefix("version") {
            let rest = rest.trim_start_matches([' ', '=']);
            return rest.trim().trim_matches('"').to_string();
        }
    }
    panic!("[workspace.package] has no version");
}

/// The numbers inside every element whose class list holds `ver`.
fn version_marks(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (start, _) in html.match_indices("<span") {
        let Some(tag_end) = html[start..].find('>') else { continue };
        let tag = &html[start..start + tag_end];
        let Some(class_at) = tag.find("class=\"") else { continue };
        let rest = &tag[class_at + 7..];
        let Some(class_end) = rest.find('"') else { continue };
        let class = &rest[..class_end];
        if !class.split_whitespace().any(|c| c == "ver") {
            continue;
        }
        let body_start = start + tag_end + 1;
        let Some(body_end) = html[body_start..].find("</span>") else { continue };
        let body = &html[body_start..body_start + body_end];
        let number: String = body
            .chars()
            .filter(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if !number.is_empty() {
            out.push(number);
        }
    }
    out
}

#[test]
fn every_page_that_names_the_version_names_the_workspace_one() {
    let v = workspace_version();
    assert_eq!(v.split('.').count(), 3, "the workspace version is X.Y.Z: {v}");

    let marks = version_marks(&read("site/landing.html"));
    assert!(marks.len() >= 2, "the landing badge and footer carry class=\"ver\": {marks:?}");
    for mark in &marks {
        assert_eq!(mark, &v, "site/landing.html says {mark} and Cargo.toml says {v}");
    }

    let formula = read("packaging/homebrew/midad.rb");
    assert!(
        formula.contains(&format!("version \"{v}\"")),
        "packaging/homebrew/midad.rb does not say version \"{v}\""
    );

    let readme = read("README.md");
    assert!(
        readme.contains(&format!("The tree is at {v},")),
        "README.md does not say the tree is at {v}"
    );
}

/// Every release URL, and the words that describe it, name the workspace version.
///
/// The badge and the footer were checked and the download line was not, so the
/// page said "v0.3.0 release" beside an href that already pointed at v0.4.0. A
/// version is load-bearing in the URL and in the words next to it: a reader
/// copies the words into a search and gets last release's page.
#[test]
fn every_release_url_and_link_text_names_the_workspace_version() {
    let v = workspace_version();
    for file in ["site/landing.html", "site/index.html"] {
        let html = read(file);
        let mut urls = 0;
        for marker in ["releases/tag/v", "releases/download/v"] {
            let mut from = 0;
            while let Some(i) = html[from..].find(marker) {
                let start = from + i + marker.len();
                let found: String = html[start..]
                    .chars()
                    .take_while(|c| c.is_ascii_digit() || *c == '.')
                    .collect();
                assert!(!found.is_empty(), "{file}: {marker} with no version after it");
                assert_eq!(found, v, "{file}: {marker}{found} is not the workspace version {v}");
                urls += 1;
                from = start;
            }
        }
        assert!(urls >= 2, "{file}: expected release URLs, found {urls}");

        let mut texts = 0;
        let mut from = 0;
        while let Some(i) = html[from..].find(">v") {
            let start = from + i + 2;
            let found: String = html[start..]
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if found.split('.').count() == 3 {
                assert_eq!(found, v, "{file}: a link reads v{found} and Cargo.toml says {v}");
                texts += 1;
            }
            from = start;
        }
        assert!(texts >= 1, "{file}: no versioned link text found");
    }
}

/// The export is the page. A landing page edited without re-running the export
/// leaves the copy GitHub Pages serves on the old version, which is how a stale
/// version reached a reader once already.
#[test]
fn the_landing_export_is_the_landing_page() {
    assert_eq!(
        read("site/index.html"),
        read("site/landing.html"),
        "site/index.html is the export of site/landing.html: run `cd site && ../target/release/midad run site.md export` and commit both"
    );
}

/// The launch post states its version, and it is generated, so the source is
/// what has to be typed and the generated page is what has to agree.
#[test]
fn the_launch_post_states_the_workspace_version() {
    let v = workspace_version();
    let src = read("website/content/launch.md");
    assert!(
        src.contains("version {{version}}"),
        "website/content/launch.md should say version {{{{version}}}} so the build fills it from Cargo.toml"
    );
    let page = read("site/launch/index.html");
    assert!(
        page.contains(&format!("\"softwareVersion\": \"{v}\"")),
        "site/launch/index.html: softwareVersion is not {v}"
    );
    assert!(
        page.contains(&format!("version {v}.")),
        "site/launch/index.html does not say version {v}."
    );
}

/// The landing page's claim about the backends, held to the report that
/// measures it.
///
/// The page used to say that on every example on the site the interpreter and
/// both native backends print the same output. Nothing measured that: the site
/// build runs the interpreter only and compares it to the output printed beside
/// the example, and the three-path comparison is CI's, over the examples that
/// build, which is what `bench/examples-parity.json` records. So the page may
/// state the report's count and nothing wider, and a report that changes
/// without the sentence changing fails here.
#[test]
fn the_landing_page_states_what_the_parity_report_measures() {
    let report: serde_json::Value = serde_json::from_str(&read("bench/examples-parity.json"))
        .expect("bench/examples-parity.json is one JSON object");
    let covered = report["covered"]
        .as_u64()
        .expect("the report counts the examples it covered");
    let buildable = report["buildable"]
        .as_u64()
        .expect("the report counts the examples that build");
    // A program a backend refuses by name, saying which backend to use, is the
    // documented answer rather than a build that went wrong: it is counted as
    // buildable and not as covered, so the two numbers differ by exactly the
    // programs the report names in `refused_by_one_backend`.
    let refused = report["refused_by_one_backend"]
        .as_object()
        .expect("the report names the programs a backend refuses by name")
        .len() as u64;
    assert_eq!(
        buildable,
        covered + refused,
        "the parity report built {buildable} examples, covered {covered} on every backend, and refuses {refused} on one backend by name"
    );
    // Fail closed. An exclusion is the documented kind only when the program
    // runs under the interpreter and the backend that did not build it names a
    // different backend to use. A row excused any other way would let a real
    // build failure leave the denominator without anyone seeing it.
    let rows = report["rows"].as_array().expect("the report has rows");
    for (name, backends) in report["refused_by_one_backend"]
        .as_object()
        .expect("checked above")
    {
        let row = rows
            .iter()
            .find(|r| r["example"].as_str() == Some(name.as_str()))
            .unwrap_or_else(|| panic!("the report has no row for {name}"));
        assert_eq!(
            row["interpreter"]["exit"].as_i64(),
            Some(0),
            "{name} is excused as a by-design refusal, but it does not run under the interpreter"
        );
        for (backend, names) in backends
            .as_object()
            .expect("the refused backends map to the backend they name")
        {
            let named = names.as_str().unwrap_or("");
            assert!(
                !named.is_empty() && named != backend,
                "{name} is excused because {backend} refused it, but {backend} names {named:?} instead of another backend"
            );
        }
    }
    let mismatched = report["mismatched"]
        .as_array()
        .expect("the report lists mismatches");
    assert!(
        mismatched.is_empty(),
        "the parity report has mismatches: {mismatched:?}"
    );
    for row in report["rows"].as_array().expect("the report has rows") {
        let name = row["example"].as_str().unwrap_or("?");
        for path in ["interpreter", "cranelift", "c"] {
            assert!(
                row[path].is_object(),
                "the report's row for {name} does not name the {path} path"
            );
        }
    }

    let html = read("site/landing.html");
    assert!(
        !html.contains("On every example on this site"),
        "site/landing.html claims every example on the site runs on all three paths"
    );

    // Each language's sentence, and the count in it, has to be the report's.
    for (anchor, lang) in [
        ("examples that build on all three paths", "en"),
        ("التي تُبنى على المسارات الثلاثة", "ar"),
    ] {
        let at = html
            .find(anchor)
            .unwrap_or_else(|| panic!("site/landing.html has no {lang} sentence about the three paths"));
        let before = html[..at].trim_end();
        let reversed: String = before.chars().rev().take_while(char::is_ascii_digit).collect();
        let digits: String = reversed.chars().rev().collect();
        assert_eq!(
            digits,
            covered.to_string(),
            "the {lang} sentence in site/landing.html says {digits:?} examples; the parity report covered {covered}"
        );
    }
}
