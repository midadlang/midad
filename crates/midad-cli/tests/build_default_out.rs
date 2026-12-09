#![allow(clippy::expect_used)]
//! `midad build .` writes the binary beside the project, not over it.
//!
//! A directory argument has no name of its own, so the default output used to be
//! the directory itself and the link failed with `cannot open output file .: Is a
//! directory`. The name now comes from `[project] name`, or from the entry file's
//! stem when the manifest names no project.
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_midad")
}

fn project(tag: &str, manifest: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("midad-out-{}-{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("temp dir");
    std::fs::write(d.join("midad.toml"), manifest).expect("manifest");
    std::fs::write(
        d.join("main.md"),
        "---\nmidad: \"0.1\"\nmodule: p\nentry: main\n---\n\n```fn\nfunction main() {\n  print(\"hello from the build\");\n}\n```\n",
    )
    .expect("program");
    d
}

fn build(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(bin())
        .arg("build")
        .arg(".")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run build")
}

#[test]
fn a_directory_build_takes_its_name_from_the_manifest() {
    let d = project("name", "[project]\nname = \"p2\"\nentry = \"main.md\"\n");
    let out = build(&d, &["--native-all", "--backend", "c"]);
    assert!(out.status.success(), "build failed: {}", String::from_utf8_lossy(&out.stderr));
    let exe = d.join("p2");
    assert!(exe.is_file(), "no p2 next to the project: {:?}", std::fs::read_dir(&d).map(|r| r.filter_map(|e| e.ok()).map(|e| e.file_name()).collect::<Vec<_>>()));
    let run = Command::new(&exe).output().expect("run the binary");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "hello from the build");
}

#[test]
fn a_manifest_without_a_name_uses_the_entry_stem() {
    let d = project("entry", "[project]\nentry = \"main.md\"\n");
    let out = build(&d, &["--native-all", "--backend", "c"]);
    assert!(out.status.success(), "build failed: {}", String::from_utf8_lossy(&out.stderr));
    assert!(d.join("main").is_file(), "no main next to the project");
}

#[test]
fn an_explicit_output_still_wins() {
    let d = project("explicit", "[project]\nname = \"p2\"\nentry = \"main.md\"\n");
    let out = build(&d, &["--native-all", "--backend", "c", "-o", "chosen"]);
    assert!(out.status.success(), "build failed: {}", String::from_utf8_lossy(&out.stderr));
    assert!(d.join("chosen").is_file(), "the explicit name was not used");
    assert!(!d.join("p2").exists(), "the default name was used as well");
}
