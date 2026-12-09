//! `test` blocks: the fence, the diagnostics for a bad one, and what running
//! one answers.
//!
//! These are the rules a library relies on when it ships its tests with its
//! code: a test is found, a test that fails says why, and one test cannot change
//! what the next one sees.
#![allow(clippy::expect_used)]

use midad_core::project::{self, Sources};
use midad_core::{testrun, Diagnostic};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Generous, because these tests are checking the report rather than the clock.
const BUDGET: Duration = Duration::from_secs(10);

fn codes(diags: &[Diagnostic]) -> Vec<&'static str> {
    diags.iter().map(|d| d.code).collect()
}

/// A scratch directory that no other test in this file shares.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("midad-test-blocks-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

const ADDER: &str = "---
midad: \"0.1\"
module: app
---
```exec
let ready: number = 1;
```
```fn
function add(a: number, b: number): number {
  return a + b;
}
```
";

#[test]
fn a_test_block_is_parsed_with_its_body() {
    let src = format!("{ADDER}```test:adds\nassert_eq(add(2, 3), 5);\n```\n");
    let sources = Sources::from_single(Path::new("app.md"), &src);
    let (prog, diags) = project::analyze(&sources);
    assert!(codes(&diags).is_empty(), "unexpected diagnostics: {:?}", codes(&diags));
    let prog = prog.expect("a program");
    assert_eq!(prog.tests.len(), 1);
    assert_eq!(prog.tests[0].name, "adds");
    assert_eq!(prog.tests[0].body.len(), 1);
}

#[test]
fn a_bad_test_name_is_e0174() {
    let src = format!("{ADDER}```test:two-words\nassert(true);\n```\n");
    let sources = Sources::from_single(Path::new("app.md"), &src);
    let (_, diags) = project::analyze(&sources);
    assert_eq!(codes(&diags), vec!["E0174"], "diagnostics: {:?}", codes(&diags));
}

#[test]
fn two_tests_with_one_name_is_e0182() {
    let src = format!("{ADDER}```test:same\nassert(true);\n```\n\n```test:same\nassert(true);\n```\n");
    let sources = Sources::from_single(Path::new("app.md"), &src);
    let (prog, diags) = project::analyze(&sources);
    assert_eq!(codes(&diags), vec!["E0176"], "diagnostics: {:?}", codes(&diags));
    assert_eq!(prog.expect("a program").tests.len(), 1);
}

#[test]
fn an_empty_test_is_e0181() {
    let src = format!("{ADDER}```test:nothing\n```\n");
    let sources = Sources::from_single(Path::new("app.md"), &src);
    let (_, diags) = project::analyze(&sources);
    assert_eq!(codes(&diags), vec!["E0175"], "diagnostics: {:?}", codes(&diags));
}

#[test]
fn a_passing_test_passes() {
    let src = format!("{ADDER}```test:adds\nassert_eq(add(2, 3), 5);\nassert(add(0, 0) == 0);\n```\n");
    let sources = Sources::from_single(Path::new("app.md"), &src);
    let (prog, diags) = project::analyze(&sources);
    assert!(codes(&diags).is_empty(), "unexpected diagnostics: {:?}", codes(&diags));
    let prog = prog.expect("a program");
    let out = testrun::run(&prog, &sources, u64::MAX, BUDGET);
    assert_eq!(out.len(), 1);
    assert!(out[0].ok, "failure: {:?}", out[0].failure);
    assert_eq!(out[0].name, "adds");
    assert_eq!(out[0].file, "app.md");
}

#[test]
fn assert_eq_that_fails_names_both_sides() {
    let src = format!("{ADDER}```test:adds\nassert_eq(add(2, 3), 6);\n```\n");
    let sources = Sources::from_single(Path::new("app.md"), &src);
    let (prog, diags) = project::analyze(&sources);
    assert!(codes(&diags).is_empty(), "unexpected diagnostics: {:?}", codes(&diags));
    let prog = prog.expect("a program");
    let out = testrun::run(&prog, &sources, u64::MAX, BUDGET);
    assert_eq!(out.len(), 1);
    assert!(!out[0].ok);
    let f = out[0].failure.as_ref().expect("a failure");
    assert_eq!(f.message, "assert_eq failed: got 5, expected 6");
    // The failure points at the statement, not at the fence.
    assert_eq!(f.line, out[0].line + 1);
}

#[test]
fn assert_that_fails_stops_the_test() {
    let src = format!("{ADDER}```test:checks\nassert(1 == 2);\nprint(\"not reached\");\n```\n");
    let sources = Sources::from_single(Path::new("app.md"), &src);
    let (prog, diags) = project::analyze(&sources);
    assert!(codes(&diags).is_empty(), "unexpected diagnostics: {:?}", codes(&diags));
    let prog = prog.expect("a program");
    let out = testrun::run(&prog, &sources, u64::MAX, BUDGET);
    assert!(!out[0].ok);
    assert_eq!(out[0].failure.as_ref().map(|f| f.message.as_str()), Some("assertion failed"));
    assert_eq!(out[0].output, "", "the statement after a failed assert did not run");
}

#[test]
fn one_test_cannot_change_what_the_next_one_sees() {
    let src = "---
midad: \"0.1\"
module: app
---
```state
count: number = 0;
```
```exec
let ready: number = 1;
```
```test:raises_it
count = count + 1;
assert(count == 1);
```
```test:still_zero
assert(count == 0);
```
";
    let sources = Sources::from_single(Path::new("app.md"), src);
    let (prog, diags) = project::analyze(&sources);
    assert!(codes(&diags).is_empty(), "unexpected diagnostics: {:?}", codes(&diags));
    let prog = prog.expect("a program");
    let out = testrun::run(&prog, &sources, u64::MAX, BUDGET);
    assert_eq!(out.len(), 2);
    for o in &out {
        assert!(o.ok, "{} failed: {:?}", o.name, o.failure);
    }
}

#[test]
fn the_exec_block_does_not_run_before_a_test() {
    let src = "---
midad: \"0.1\"
module: app
---
```exec
print(\"the program ran\");
```
```test:quiet
assert(true);
```
";
    let sources = Sources::from_single(Path::new("app.md"), src);
    let (prog, diags) = project::analyze(&sources);
    assert!(codes(&diags).is_empty(), "unexpected diagnostics: {:?}", codes(&diags));
    let prog = prog.expect("a program");
    let out = testrun::run(&prog, &sources, u64::MAX, BUDGET);
    assert!(out[0].ok);
    assert_eq!(out[0].output, "", "the exec block printed nothing into the test");
}

#[test]
fn a_test_keeps_what_it_printed() {
    let src = "---
midad: \"0.1\"
module: app
---
```exec
let ready: number = 1;
```
```test:talks
print(\"first\");
print(\"second\");
assert(1 == 2);
```
";
    let sources = Sources::from_single(Path::new("app.md"), src);
    let (prog, diags) = project::analyze(&sources);
    assert!(codes(&diags).is_empty(), "unexpected diagnostics: {:?}", codes(&diags));
    let prog = prog.expect("a program");
    let out = testrun::run(&prog, &sources, u64::MAX, BUDGET);
    assert!(!out[0].ok);
    assert_eq!(out[0].output, "first\nsecond\n");
}

#[test]
fn assert_outside_a_test_block_is_an_unknown_function() {
    // `assert` is a test's word. A program that calls it from `exec` is refused
    // by the checker, because `check::builtin` does not carry it: the two names
    // live in `testrun::test_builtin` and reach a body through the rules for
    // `test` blocks, which is the one thing this change left to the checker.
    let src = "---
midad: \"0.1\"
module: app
---
```exec
assert(1 == 1);
```
";
    let sources = Sources::from_single(Path::new("app.md"), src);
    let (_, diags) = project::analyze(&sources);
    assert!(!diags.is_empty(), "the checker accepted `assert` outside a test");
    assert!(
        diags.iter().any(|d| d.message.contains("assert")),
        "no diagnostic names assert: {:?}",
        diags.iter().map(|d| d.message.clone()).collect::<Vec<_>>()
    );
}

#[test]
fn an_imported_files_tests_come_with_it() {
    let dir = scratch("imports");
    let lib = dir.join("lib.md");
    let main = dir.join("main.md");
    std::fs::write(
        &lib,
        "---
midad: \"0.1\"
module: lib
---
```fn
function greet(name: string): string {
  return \"hi \" + name;
}
```
```test:greets
assert_eq(greet(\"sam\"), \"hi sam\");
```
",
    )
    .expect("write lib");
    std::fs::write(
        &main,
        "---
midad: \"0.1\"
module: app
imports: [\"./lib.md\"]
---
```exec
print(\"app\");
```
",
    )
    .expect("write main");

    let (sources, import_diags) = project::load(&main);
    assert!(import_diags.is_empty(), "load: {:?}", codes(&import_diags));
    let (prog, diags) = project::analyze(&sources);
    assert!(diags.iter().all(|d| d.is_warning()), "diagnostics: {:?}", codes(&diags));
    let prog = prog.expect("a program");
    assert_eq!(prog.tests.len(), 1, "the imported file's test was dropped");
    assert_eq!(prog.tests[0].name, "greets");
    let out = testrun::run(&prog, &sources, u64::MAX, BUDGET);
    assert!(out[0].ok, "the test did not resolve the imported function: {:?}", out[0].failure);
    assert!(out[0].file.ends_with("lib.md"), "the report names the file the test is in: {}", out[0].file);
}

#[test]
fn a_runaway_test_stops_on_the_budget() {
    let src = "---
midad: \"0.1\"
module: app
---
```exec
let ready: number = 1;
```
```test:forever
let i: number = 0;
while (i >= 0) {
  i = i + 1;
}
```
";
    let sources = Sources::from_single(Path::new("app.md"), src);
    let (prog, diags) = project::analyze(&sources);
    assert!(codes(&diags).is_empty(), "unexpected diagnostics: {:?}", codes(&diags));
    let prog = prog.expect("a program");
    let out = testrun::run(&prog, &sources, 10_000, BUDGET);
    assert!(!out[0].ok, "a test with no fuel left passed");
    assert!(out[0].failure.is_some());
}
