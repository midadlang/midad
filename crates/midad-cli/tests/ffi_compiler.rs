//! The two messages a first FFI attempt hits before any symbol is involved: a
//! compiler that is not installed, and a source that does not compile.
//!
//! Both are run as a child process with a `PATH` this test chooses, so the
//! machine's real toolchain is not touched and no other test in this binary
//! sees a different `PATH`.
#![allow(clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

fn have(compiler: &str) -> Option<String> {
    let out = Command::new("sh").args(["-c", &format!("command -v {compiler}")]).output().ok()?;
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() && !path.is_empty() {
        Some(path)
    } else {
        None
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("midad-ffi-msg-{tag}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(dir.join("native")).expect("temp dir");
    dir
}

/// A project whose only content is one C or C++ source.
fn project(tag: &str, source: &str, body: &str) -> PathBuf {
    let dir = temp_dir(tag);
    std::fs::write(
        dir.join("midad.toml"),
        format!("[project]\nname = \"t\"\nentry = \"main.md\"\n\n[native]\nsources = [\"native/{source}\"]\n"),
    )
    .expect("manifest");
    std::fs::write(dir.join("native").join(source), body).expect("source");
    std::fs::write(dir.join("main.md"), "---\nmidad: \"0.1\"\nmodule: t\n---\n\n```exec\nprint(\"hi\");\n```\n").expect("program");
    dir
}

/// Run the CLI in `dir` with exactly `path` on its `PATH`. Answers whether it
/// succeeded and everything it printed, both streams together, because a build
/// failure is allowed to land on either.
fn run(dir: &Path, path: &str) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_midad"))
        .args(["build", ".", "--native-all", "--backend", "c", "-o", "prog"])
        .current_dir(dir)
        .env("PATH", path)
        .output()
        .expect("run midad");
    let mut said = String::from_utf8_lossy(&out.stdout).into_owned();
    said.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), said)
}

#[test]
fn a_missing_c_compiler_names_the_package_to_install() {
    let dir = project("no-cc", "hello.c", "int nothing(void) { return 0; }\n");
    let (ok, said) = run(&dir, "/nonexistent-midad-test-bin");
    assert!(!ok, "the build cannot succeed without a compiler: {said}");
    assert!(said.contains("`cc` is not on PATH"), "{said}");
    assert!(said.contains("apt-get install build-essential"), "it says what to install: {said}");
    assert!(said.contains("native/hello.c"), "it names the file that needed it: {said}");
}

#[test]
fn a_missing_cxx_compiler_names_the_package_to_install() {
    let Some(cc) = have("cc") else {
        eprintln!("skipping: no C compiler on PATH");
        return;
    };
    // A `PATH` with `cc` and nothing else: the C source would build, and the
    // C++ one is what cannot.
    let bin = temp_dir("only-cc");
    std::os::unix::fs::symlink(&cc, bin.join("cc")).expect("symlink cc");
    let dir = project("no-cxx", "hello.cpp", "int nothing() { return 0; }\n");
    let (ok, said) = run(&dir, bin.to_str().expect("utf-8 path"));
    assert!(!ok, "the build cannot succeed without a C++ compiler: {said}");
    assert!(said.contains("`c++` is not on PATH"), "{said}");
    assert!(said.contains("apt-get install g++"), "it says what to install: {said}");
    assert!(said.contains("native/hello.cpp"), "it names the file that needed it: {said}");
}

#[test]
fn a_source_that_does_not_compile_shows_the_compilers_own_error() {
    if have("cc").is_none() {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    let dir = project("broken", "broken.c", "int oops( {\n  return 0;\n}\n");
    let (ok, said) = run(&dir, &std::env::var("PATH").unwrap_or_default());
    assert!(!ok, "a source that does not compile cannot build: {said}");
    assert!(said.contains("native/broken.c"), "it names the file: {said}");
    assert!(said.contains("broken.c:1"), "the compiler's own line and column reach the user: {said}");
    assert!(said.contains("error:"), "the compiler's own words reach the user: {said}");
    assert!(!said.contains("build failed"), "not a generic message: {said}");
}

/// A declaration that names a symbol no object exports, called from the program
/// so the link itself fails: the reader gets the sentence, not a linker dump.
/// This is the negative half of `examples/ffi`, which cannot carry a program
/// that fails to build.
#[test]
fn a_declared_symbol_nothing_defines_fails_with_a_sentence_not_a_linker_dump() {
    if have("cc").is_none() {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    let dir = temp_dir("missing");
    std::fs::write(
        dir.join("midad.toml"),
        "[project]\nname = \"t\"\nentry = \"main.md\"\n\n[native]\nsources = [\"native/other.c\"]\n",
    )
    .expect("manifest");
    std::fs::write(dir.join("native/other.c"), "long mx_other(void) { return 1; }\n").expect("source");
    std::fs::write(
        dir.join("main.md"),
        "---\nmidad: \"0.1\"\nmodule: t\nentry: main\npermissions:\n  ffi: [\"*\"]\n---\n\n```fn\nextern \"C\" fn mx_gone(): number;\n\nfunction main() {\n  print(str(mx_gone()));\n}\n```\n",
    )
    .expect("program");
    let path = std::env::var("PATH").unwrap_or_default();
    let (ok, said) = run(&dir, &path);
    assert!(!ok, "a symbol nothing defines fails the build: {said}");
    assert!(said.contains("mx_gone"), "it names the symbol: {said}");
    assert!(said.contains("main.md"), "it names the file that declared it: {said}");
    assert!(
        !said.contains("undefined reference") && !said.contains("collect2"),
        "the reader gets the sentence, not a linker dump: {said}"
    );
}
