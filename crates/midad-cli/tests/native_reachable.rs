#![allow(clippy::expect_used)]
//! #38: `--native FN` compiles what `FN` reaches, not every function imported.
//!
//! A shared `lib/` module is the normal way to organise a project, so one
//! helper outside the native subset used to fail every native build that
//! imported the module, with no line to look at.
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_midad")
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("midad-native-reach-{}-{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("temp dir");
    d
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("dir");
    }
    std::fs::write(path, text).expect("write");
}

const LIB: &str = "---\nmidad: \"0.1\"\nmodule: fmt\n---\n\n```fn\nfunction twice(n: int): int {\n  return n * 2;\n}\n```\n\n```fn\nfunction count_from(s: string): int {\n  return int_or(s, 0) + 1;\n}\n```\n";
const TOOL: &str = "---\nmidad: \"0.1\"\nmodule: x\nimports:\n  - ../lib/fmt.md\n---\n\n```fn\nfunction calc(n: int): int {\n  return fmt.twice(n);\n}\n```\n\n```exec\nprint(str(calc(3)));\n```\n";

#[test]
fn a_native_build_compiles_only_what_the_entry_reaches() {
    let d = tmp("reaches");
    write(&d.join("lib/fmt.md"), LIB);
    write(&d.join("tools/x.md"), TOOL);
    let out = d.join("out");
    let build = Command::new(bin())
        .arg("build")
        .arg(d.join("tools/x.md"))
        .args(["--native", "calc", "-o"])
        .arg(&out)
        .output()
        .expect("spawn midad");
    let err = String::from_utf8_lossy(&build.stderr);
    assert!(build.status.success(), "the build should not care about a function it never calls:\n{err}");
    let run = Command::new(&out).arg("3").output().expect("run the built binary");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "6");
}

#[test]
fn a_refusal_names_the_function_it_came_from() {
    // The function itself is reachable, so it is compiled and refused; the
    // message has to say which function asked for the missing builtin.
    let d = tmp("names");
    write(
        &d.join("y.md"),
        "---\nmidad: \"0.1\"\nmodule: y\n---\n\n```fn\nfunction calc(n: string): int {\n  return int_or(n, 0) + 1;\n}\n```\n\n```exec\nprint(str(calc(\"4\")));\n```\n",
    );
    let build = Command::new(bin())
        .arg("build")
        .arg(d.join("y.md"))
        .args(["--native", "calc", "-o"])
        .arg(d.join("outy"))
        .output()
        .expect("spawn midad");
    let err = String::from_utf8_lossy(&build.stderr);
    assert!(!build.status.success(), "expected the build to be refused:\n{err}");
    assert_eq!(
        err.trim(),
        "no native build for `calc`: the Cranelift backend does not cover it: call to non-native function int_or in native subset (in function `calc`)",
        "the refusal should name the function and the reason, once each:\n{err}"
    );
}
