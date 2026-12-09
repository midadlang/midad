//! `midad vendor` and `midad.lock`, through the binary: a copy that is recorded,
//! a copy that is edited under the lockfile and refused, `--update` taking what
//! the source has now, and a git source whose tag moved under the same version.

#![allow(clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

fn run(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_midad")).args(args).current_dir(dir).output().expect("run midad");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").args(args).current_dir(dir).output().expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("midad-vendor-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("temp dir");
    d
}

/// A project `midad check .` accepts before anything is vendored into it.
fn project(tag: &str) -> PathBuf {
    let d = scratch(tag);
    std::fs::write(d.join("midad.toml"), "[project]\nname = \"app\"\nentry = \"main.md\"\n").expect("manifest");
    std::fs::write(d.join("main.md"), "---\nmidad: \"0.1\"\nmodule: main\n---\n```exec\nprint(\"hi\");\n```\n")
        .expect("main");
    d
}

fn library(tag: &str, files: &[(&str, &str)]) -> PathBuf {
    let d = std::env::temp_dir().join(format!("midad-vendor-lib-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("lib");
    for (name, body) in files {
        std::fs::write(d.join(name), body).expect("write");
    }
    d
}

fn lock_of(p: &Path) -> String {
    std::fs::read_to_string(p.join("midad.lock")).expect("midad.lock")
}

#[test]
fn a_vendored_copy_is_recorded_with_its_source_version_and_hashes() {
    let p = project("record");
    let lib = library("record", &[("view.md", "one\n")]);
    let (code, out, err) = run(
        &p,
        &["vendor", lib.to_str().expect("utf8"), "--into", "lib/web", "--version", "v1.0.0"],
    );
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("1 file vendored into lib/web"), "{out}");
    assert!(out.contains("lib/web recorded in"), "{out}");

    let lock = lock_of(&p);
    assert!(lock.contains("[[dependency]]"), "{lock}");
    assert!(lock.contains("into lib/web"), "{lock}");
    assert!(lock.contains(&format!("source {}", lib.display())), "{lock}");
    assert!(lock.contains("version v1.0.0"), "{lock}");
    assert!(lock.contains("file view.md sha256:"), "{lock}");
    assert!(lock.contains("hash sha256:"), "{lock}");

    let (code, out, err) = run(&p, &["check", "."]);
    assert_eq!(code, 0, "a fresh copy checks: {out}{err}");
}

#[test]
fn a_copy_edited_after_vendoring_is_refused_and_the_report_names_the_file() {
    let p = project("edited");
    let lib = library("edited", &[("view.md", "one\n")]);
    run(&p, &["vendor", lib.to_str().expect("utf8"), "--into", "lib/web", "--version", "v1.0.0"]);
    std::fs::write(p.join("lib/web/view.md"), "edited\n").expect("edit");

    let (code, out, err) = run(&p, &["check", "."]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("does not match midad.lock"), "{err}");
    assert!(err.contains("view.md"), "{err}");
    assert!(err.contains("midad vendor --update lib/web"), "{err}");

    let (code, out, err) = run(&p, &["check", ".", "--json"]);
    assert_eq!(code, 1, "{err}");
    let v: Value = serde_json::from_str(&out).expect("one JSON object");
    assert_eq!(v["ok"], json!(false));
    assert_eq!(v["summary"]["errors"], json!(1), "{out}");
    let d = v["diagnostics"].as_array().and_then(|a| a.first()).cloned().unwrap_or(Value::Null);
    assert_eq!(d["code"], json!("E0405"), "a project-level error carries a code: {out}");
    assert_eq!(d["severity"], json!("error"));
    assert_eq!(d["line"], Value::Null);
    assert!(d["fix"].as_str().unwrap_or_default().contains("midad vendor --update lib/web"), "{out}");
}

#[test]
fn a_file_the_lockfile_does_not_list_is_refused() {
    let p = project("extra");
    let lib = library("extra", &[("view.md", "one\n")]);
    run(&p, &["vendor", lib.to_str().expect("utf8"), "--into", "lib/web", "--version", "v1.0.0"]);
    std::fs::write(p.join("lib/web/mine.md"), "mine\n").expect("extra");

    let (code, _, err) = run(&p, &["check", "."]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("is in the copy of lib/web but not in midad.lock"), "{err}");
}

#[test]
fn a_lockfile_whose_hash_disagrees_with_its_own_file_list_is_refused() {
    let p = project("handedit");
    let lib = library("handedit", &[("view.md", "one\n")]);
    run(&p, &["vendor", lib.to_str().expect("utf8"), "--into", "lib/web", "--version", "v1.0.0"]);
    let lock = lock_of(&p);
    let zeros = format!("file view.md sha256:{}", "0".repeat(64));
    let edited: Vec<String> = lock
        .lines()
        .map(|l| if l.starts_with("file view.md sha256:") { zeros.clone() } else { l.to_string() })
        .collect();
    std::fs::write(p.join("midad.lock"), edited.join("\n")).expect("edit lock");

    let (code, _, err) = run(&p, &["check", "."]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("does not match its own file list"), "{err}");
}

#[test]
fn a_recorded_copy_that_is_gone_is_refused() {
    let p = project("gone");
    let lib = library("gone", &[("view.md", "one\n")]);
    run(&p, &["vendor", lib.to_str().expect("utf8"), "--into", "lib/web", "--version", "v1.0.0"]);
    std::fs::remove_dir_all(p.join("lib/web")).expect("remove");

    let (code, _, err) = run(&p, &["check", "."]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("the directory is gone"), "{err}");
}

#[test]
fn update_takes_the_new_bytes_and_says_the_version_no_longer_names_one_content() {
    let p = project("update");
    let lib = library("update", &[("view.md", "one\n")]);
    run(&p, &["vendor", lib.to_str().expect("utf8"), "--into", "lib/web", "--version", "v1.0.0"]);
    let before = lock_of(&p);

    std::fs::write(lib.join("view.md"), "two\n").expect("edit source");
    std::fs::write(lib.join("added.md"), "added\n").expect("new file");

    let (code, out, err) = run(&p, &["vendor", "--update", "lib/web"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("1 changed, 1 added, 0 removed"), "{out}");
    assert!(out.contains("changed  lib/web/view.md"), "{out}");
    assert!(out.contains("midad.lock updated"), "{out}");
    assert!(err.contains("changed under the same version v1.0.0"), "{err}");
    assert_eq!(std::fs::read_to_string(p.join("lib/web/view.md")).expect("copy"), "two\n");
    assert!(p.join("lib/web/added.md").exists(), "a new file is copied");

    let after = lock_of(&p);
    assert_ne!(before, after, "the lockfile records the new bytes");
    assert!(after.contains("version v1.0.0"), "the version stays what the caller claimed");
    assert!(after.contains("added.md"), "{after}");

    let (code, _, err) = run(&p, &["check", "."]);
    assert_eq!(code, 0, "the copy matches the lockfile again: {err}");

    // A second update with nothing changed says so and leaves the lockfile alone.
    let (code, out, _) = run(&p, &["vendor", "--update", "lib/web"]);
    assert_eq!(code, 0);
    assert!(out.contains("is up to date"), "{out}");
    assert_eq!(lock_of(&p), after);
}

#[test]
fn update_can_move_a_dependency_to_a_new_version() {
    let p = project("bump");
    let lib = library("bump", &[("view.md", "one\n")]);
    run(&p, &["vendor", lib.to_str().expect("utf8"), "--into", "lib/web", "--version", "v1.0.0"]);
    let (code, out, err) = run(&p, &["vendor", "--update", "lib/web", "--version", "v2.0.0"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(lock_of(&p).contains("version v2.0.0"), "{}", lock_of(&p));
}

#[test]
fn update_without_a_lockfile_says_so() {
    let p = project("nolock");
    let (code, _, err) = run(&p, &["vendor", "--update"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("no midad.lock to update"), "{err}");
}

#[test]
fn update_of_a_dependency_the_lockfile_does_not_name_says_so() {
    let p = project("notnamed");
    let lib = library("notnamed", &[("view.md", "one\n")]);
    run(&p, &["vendor", lib.to_str().expect("utf8"), "--into", "lib/web", "--version", "v1.0.0"]);
    let (code, _, err) = run(&p, &["vendor", "--update", "lib/other"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("it records lib/web"), "{err}");
}

#[test]
fn a_git_source_records_its_commit_and_a_moved_tag_is_visible_in_the_lockfile() {
    if Command::new("git").arg("--version").output().is_err() {
        eprintln!("skipping: this machine has no git, and a URL source is fetched with it");
        return;
    }
    let p = project("git");
    let work = scratch("git-work");
    git(&work, &["init", "-q"]);
    std::fs::write(work.join("view.md"), "one\n").expect("write");
    git(&work, &["add", "."]);
    git(&work, &["-c", "user.name=midad", "-c", "user.email=midad@example.test", "commit", "-qm", "one"]);
    git(&work, &["tag", "v1"]);

    let bare = scratch("git-bare");
    let repo = bare.join("web.git");
    git(&bare, &["clone", "-q", "--bare", work.to_str().expect("utf8"), repo.to_str().expect("utf8")]);
    let url = format!("file://{}", repo.display());

    let (code, out, err) = run(&p, &["vendor", &url, "--into", "lib/web", "--version", "v1"]);
    assert_eq!(code, 0, "{out}{err}");
    let lock = lock_of(&p);
    assert!(lock.contains(&format!("source {url}")), "{lock}");
    assert!(lock.contains("version v1"), "{lock}");
    assert!(lock.contains("commit "), "a git source records the commit: {lock}");
    let first_commit = git(&repo, &["rev-parse", "v1^{commit}"]);

    // The library changes and its tag moves: same version, different bytes.
    std::fs::write(work.join("view.md"), "two\n").expect("write");
    git(&work, &["add", "."]);
    git(&work, &["-c", "user.name=midad", "-c", "user.email=midad@example.test", "commit", "-qm", "two"]);
    git(&work, &["tag", "-f", "v1"]);
    git(
        &repo,
        &["fetch", "-q", "--force", work.to_str().expect("utf8"), "+refs/tags/v1:refs/tags/v1"],
    );

    let (code, out, err) = run(&p, &["vendor", "--update", "lib/web"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("1 changed"), "{out}");
    assert!(err.contains("changed under the same version v1"), "{err}");
    let lock = lock_of(&p);
    let second_commit = git(&repo, &["rev-parse", "v1^{commit}"]);
    assert_ne!(first_commit, second_commit, "the tag moved");
    assert!(lock.contains(&second_commit), "the lockfile records the commit it copied: {lock}");
    assert!(!lock.contains(&first_commit), "{lock}");
    assert_eq!(std::fs::read_to_string(p.join("lib/web/view.md")).expect("copy"), "two\n");
}
