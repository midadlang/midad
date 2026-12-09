//! `midad test`: the report, the exit code, and the object `--json` prints.
//!
//! A test runner is read by CI, so the exit code is the promise: zero when
//! every test passed, one when one did not, and the text says which.
#![allow(clippy::expect_used)]

use std::process::Command;

fn run(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_midad")).args(args).output().expect("run midad");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

/// A scratch project directory with one `.md` file in it.
fn write(tag: &str, body: &str) -> String {
    let dir = std::env::temp_dir().join(format!("midad-test-cmd-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    let f = dir.join("app.md");
    std::fs::write(&f, body).expect("write");
    f.to_str().expect("utf-8 path").to_string()
}

const ADDER: &str = "---
midad: \"0.1\"
module: app
---
```fn
function add(a: number, b: number): number {
  return a + b;
}
```
";

#[test]
fn a_passing_project_exits_zero_and_says_so() {
    let f = write("pass", &format!("{ADDER}```test:adds\nassert_eq(add(2, 3), 5);\n```\n"));
    let (code, out, err) = run(&["test", &f]);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("ok"), "stdout: {out}");
    assert!(out.contains("adds"), "stdout: {out}");
    assert!(out.contains("1 passed"), "stdout: {out}");
}

#[test]
fn one_failing_test_exits_one_and_names_the_test() {
    let f = write(
        "fail",
        &format!("{ADDER}```test:adds\nassert_eq(add(2, 3), 5);\n```\n\n```test:is_wrong\nassert_eq(add(2, 3), 6);\n```\n"),
    );
    let (code, out, err) = run(&["test", &f]);
    assert_eq!(code, 1, "stdout: {out} stderr: {err}");
    assert!(out.contains("is_wrong"), "stdout: {out}");
    assert!(out.contains("FAIL"), "stdout: {out}");
    assert!(out.contains("got 5, expected 6"), "stdout: {out}");
    assert!(out.contains("1 passed, 1 failed"), "stdout: {out}");
}

#[test]
fn json_is_one_object_with_a_row_per_test() {
    let f = write(
        "json",
        &format!("{ADDER}```test:adds\nassert_eq(add(2, 3), 5);\n```\n\n```test:is_wrong\nassert_eq(add(2, 3), 6);\n```\n"),
    );
    let (code, out, err) = run(&["test", &f, "--json"]);
    assert_eq!(code, 1, "stderr: {err}");
    let v: serde_json::Value = serde_json::from_str(&out).expect("stdout is one JSON object");
    assert_eq!(v["ok"], serde_json::json!(false));
    assert_eq!(v["command"], serde_json::json!("test"));
    assert_eq!(v["passed"], serde_json::json!(1));
    assert_eq!(v["failed"], serde_json::json!(1));
    let tests = v["tests"].as_array().expect("tests is an array");
    assert_eq!(tests.len(), 2);
    assert_eq!(tests[0]["name"], serde_json::json!("adds"));
    assert_eq!(tests[0]["ok"], serde_json::json!(true));
    assert_eq!(tests[1]["name"], serde_json::json!("is_wrong"));
    assert_eq!(tests[1]["ok"], serde_json::json!(false));
    assert_eq!(tests[1]["message"], serde_json::json!("assert_eq failed: got 5, expected 6"));
    assert!(tests[0]["line"].is_number(), "line: {}", tests[0]["line"]);
}

#[test]
fn a_project_with_no_tests_says_so_and_exits_zero() {
    let f = write("empty", &format!("{ADDER}```exec\nprint(\"hello\");\n```\n"));
    let (code, out, err) = run(&["test", &f]);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("no test blocks"), "stdout: {out}");
}

#[test]
fn a_check_error_stops_before_any_test_runs() {
    let f = write("broken", "---\nmidad: \"0.1\"\nmodule: app\n---\n```exec\nlet x: wat = 1;\n```\n\n```test:never\nassert(true);\n```\n");
    let (code, out, err) = run(&["test", &f]);
    assert_eq!(code, 1, "stdout: {out}");
    assert!(err.contains("E0121"), "stderr: {err}");
    assert!(!out.contains("never"), "a test ran on a program that does not check: {out}");
}

#[test]
fn the_usage_text_lists_the_subcommand() {
    let (code, out, _) = run(&["--help"]);
    assert_eq!(code, 0);
    assert!(out.contains("midad test"), "usage: {out}");
}

#[test]
fn a_file_with_only_tests_needs_no_entry_point() {
    // A library is functions and tests. `midad test` does not run the program, so
    // it does not ask the file for something to run: the file below has no `exec`
    // block and no `entry:`, and its test still runs.
    let f = write(
        "only-tests",
        "---\nmidad: \"0.1\"\nmodule: lib\n---\n```fn\nfunction add(a: number, b: number): number {\n  return a + b;\n}\n```\n\n```test:adds\nassert_eq(add(1, 2), 3);\n```\n",
    );
    let (code, out, err) = run(&["test", &f]);
    assert_eq!(code, 0, "stdout: {out} stderr: {err}");
    assert!(out.contains("1 passed"), "stdout: {out}");
}

#[test]
fn check_still_asks_a_program_for_an_entry_point() {
    // The one rule `midad test` drops, kept visible here so it cannot quietly
    // become a rule the checker has too: `midad check` on the same file still
    // reports E0222, because `check` is about a program that runs.
    let f = write(
        "only-tests-check",
        "---\nmidad: \"0.1\"\nmodule: lib\n---\n```fn\nfunction add(a: number, b: number): number {\n  return a + b;\n}\n```\n\n```test:adds\nassert_eq(add(1, 2), 3);\n```\n",
    );
    let (code, _, err) = run(&["check", &f]);
    assert_eq!(code, 1, "stderr: {err}");
    assert!(err.contains("E0222"), "stderr: {err}");
}
