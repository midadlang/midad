//! C and C++ sources a project is built with: the manifest, the compile, and
//! the link.
//!
//! The tests that need a compiler skip with a printed note when there is none,
//! the same way the C backend's own tests do: the feature is a compiler
//! feature, and a machine without one cannot exercise it.
#![allow(clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use midad_native::native_sources::NativeSources;

fn have(compiler: &str) -> bool {
    Command::new(compiler).arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

/// A temp directory no other test in this process shares.
fn unique_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("midad-native-src-{tag}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// A project directory: the manifest and the files it lists.
fn project(tag: &str, manifest: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = unique_dir(tag);
    std::fs::write(dir.join("midad.toml"), manifest).expect("manifest");
    for (name, body) in files {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("source dir");
        }
        std::fs::write(path, body).expect("source");
    }
    dir
}

fn analyze(src: &'static str) -> midad_core::ast::Program<'static> {
    let (p, d) = midad_core::analyze(src);
    assert!(d.iter().all(|x| x.is_warning()), "static errors: {d:?}");
    p.expect("program")
}

/// A one-file program: `body` is the program's text without frontmatter.
fn src_of(body: &str) -> &'static str {
    Box::leak(format!("---\nmidad: \"0.1\"\nmodule: t\n---\n{body}\n").into_boxed_str())
}

/// Build the program with `native` linked in, run it, and answer its stdout.
fn build_and_run(dir: &Path, native: &NativeSources, body: &str) -> String {
    let program = analyze(src_of(body));
    let out = dir.join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    midad_native::c_backend::build_program_c_native(&program, &out_s, native, &[]).expect("build");
    let run = Command::new(&out).output().expect("run built program");
    assert!(run.status.success(), "program exited {:?}", run.status);
    String::from_utf8_lossy(&run.stdout).to_string()
}

#[test]
fn a_c_source_is_compiled_and_linked_into_the_native_build() {
    if !have("cc") {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    // A constructor, so the proof the object is in the image is a line printed
    // before the program's own code runs: no `extern` call is needed for that,
    // which is what makes this test independent of the language half.
    let dir = project(
        "c",
        "[project]\nname = \"t\"\nentry = \"main.md\"\n\n[native]\nsources = [\"native/hello.c\"]\n",
        &[(
            "native/hello.c",
            "#include <stdio.h>\n__attribute__((constructor)) static void hello(void) { puts(\"from C\"); }\n",
        )],
    );
    let native = NativeSources::load(&dir).expect("manifest");
    assert_eq!(native.sources.len(), 1);
    let out = build_and_run(&dir, &native, "```exec\nprint(\"from midad\");\n```");
    assert!(out.contains("from C"), "the C source was not linked in: {out:?}");
    assert!(out.contains("from midad"), "the program did not run: {out:?}");
}

#[test]
fn a_cxx_source_is_compiled_with_the_cxx_driver_and_linked() {
    if !have("cc") || !have("c++") {
        eprintln!("skipping: no C++ compiler on PATH");
        return;
    }
    let dir = project(
        "cxx",
        "[project]\nname = \"t\"\nentry = \"main.md\"\n\n[native]\nsources = [\"native/hello.cpp\"]\n",
        &[(
            "native/hello.cpp",
            "#include <cstdio>\n#include <string>\n__attribute__((constructor)) static void hello(void) {\n    std::string who = \"C++\";\n    std::printf(\"from %s\\n\", who.c_str());\n}\n",
        )],
    );
    let native = NativeSources::load(&dir).expect("manifest");
    assert!(native.has_cxx(), "a .cpp source has to choose the C++ driver");
    assert_eq!(native.linker(), "c++");
    let out = build_and_run(&dir, &native, "```exec\nprint(\"from midad\");\n```");
    assert!(out.contains("from C++"), "the C++ source was not linked in: {out:?}");
}

#[test]
fn a_cxx_name_without_extern_c_is_explained_with_its_file_and_line() {
    if !have("cc") || !have("c++") {
        eprintln!("skipping: no C++ compiler on PATH");
        return;
    }
    let dir = project(
        "cxx-linkage",
        "[project]\nname = \"t\"\nentry = \"main.md\"\n\n[native]\nsources = [\"native/scale.cpp\"]\n",
        &[(
            "native/scale.cpp",
            "#include <cstdint>\n\nint64_t mx_scale(int64_t value, int64_t by) {\n    return value * by;\n}\n",
        )],
    );
    let native = NativeSources::load(&dir).expect("manifest");
    let objects = native.compile().expect("compile");
    // What the linker says when the program calls the C name and the object
    // exports the C++ one.
    let stderr = "ld: prog.o: in function `main':\nprog.c:(.text+0x2a): undefined reference to `mx_scale'\n";
    let said = native.explain_link_failure(stderr, &objects, &[]).expect("a diagnosis");
    assert!(said.contains("C++ linkage"), "{said}");
    assert!(said.contains("native/scale.cpp:3"), "the file and line are the useful part: {said}");
    assert!(said.contains("extern \"C\""), "{said}");
    assert!(!said.contains("collect2"), "a linker dump is what this replaces: {said}");
    // The mangled name in the message is the one this object really exports,
    // read back from it, not a string the test made up.
    let defined = midad_native::native_sources::defined_symbols(&objects[0]).expect("nm on the object");
    let mangled = midad_native::native_sources::mangled_cxx_name(&defined, "mx_scale")
        .unwrap_or_else(|| panic!("the object exports no mangled mx_scale: {defined:?}"));
    assert!(said.contains(mangled.as_str()), "the message quotes {mangled}, which the object exports: {said}");
}

#[test]
fn a_missing_symbol_names_the_file_that_declared_it() {
    let dir = project("missing", "[project]\nname = \"t\"\nentry = \"main.md\"\n\n[native]\nsources = [\"native/empty.c\"]\n", &[("native/empty.c", "int nothing(void) { return 0; }\n")]);
    let native = NativeSources::load(&dir).expect("manifest");
    let said = native.missing_symbol_message("mx_add", &[], &[("mx_add".to_string(), "main.md".to_string())]);
    assert!(said.contains("declared `extern` in main.md"), "{said}");
}

#[test]
fn a_declared_symbol_the_link_cannot_find_names_the_symbol_and_its_file() {
    if !have("cc") {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    // No `[native] sources` at all: the link succeeds, because nothing calls the
    // symbol, and the check against the declarations is what catches it.
    let dir = project("declared", "[project]\nname = \"t\"\nentry = \"main.md\"\n", &[]);
    let native = NativeSources::load(&dir).expect("manifest");
    let program = analyze(src_of("```exec\nprint(\"hi\");\n```"));
    let out = dir.join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    let declared = vec![("mx_missing".to_string(), "main.md".to_string())];
    let err = midad_native::c_backend::build_program_c_native(&program, &out_s, &native, &declared)
        .expect_err("a declared symbol nothing defines fails the build");
    let said = err.to_string();
    assert!(said.contains("mx_missing"), "it names the symbol: {said}");
    assert!(said.contains("main.md"), "it names the file that declared it: {said}");
    assert!(said.contains("does not define"), "it says what is missing: {said}");
    assert!(
        !said.contains("undefined reference") && !said.contains("collect2"),
        "the reader gets the sentence, not a linker dump: {said}"
    );
}

#[test]
fn a_source_that_is_not_there_is_named_with_what_was_looked_for() {
    let dir = project("absent", "[project]\nname = \"t\"\nentry = \"main.md\"\n\n[native]\nsources = [\"native/nope.c\"]\n", &[]);
    let err = NativeSources::load(&dir).expect_err("a missing source is an error");
    let said = err.to_string();
    assert!(said.contains("native/nope.c"), "{said}");
    assert!(said.contains("there is no such file"), "{said}");
}

#[test]
fn a_source_that_is_not_c_or_cxx_is_refused_by_name() {
    let dir = project("extension", "[project]\nname = \"t\"\nentry = \"main.md\"\n\n[native]\nsources = [\"native/notes.txt\"]\n", &[("native/notes.txt", "hello\n")]);
    let err = NativeSources::load(&dir).expect_err("a .txt is not a source");
    assert!(err.to_string().contains("not a C or C++ source"), "{err}");
}

#[test]
fn a_key_this_module_does_not_know_is_refused_rather_than_ignored() {
    let dir = project("key", "[project]\nname = \"t\"\nentry = \"main.md\"\n\n[native]\nsource = [\"a.c\"]\n", &[]);
    let err = NativeSources::load(&dir).expect_err("a misspelled key is an error");
    let said = err.to_string();
    assert!(said.contains("has no key `source`"), "{said}");
    assert!(said.contains("sources"), "the message lists the keys it does have: {said}");
    assert!(said.contains("ldflags"), "the message lists ldflags too: {said}");
}

#[test]
fn ldflags_reach_the_link_line() {
    if !have("cc") {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    // An rpath is only observable in what the linker produced, so this reads it
    // back out of the shared object instead of trusting the command it built.
    let dir = project(
        "ldflags",
        "[project]\nname = \"t\"\nentry = \"main.md\"\n\n[native]\nsources = [\"native/a.c\"]\nldflags = [\"-Wl,-rpath,/tmp/midad-ldflags-probe\"]\n",
        &[("native/a.c", "int mx_a(void) { return 1; }\n")],
    );
    let sources = NativeSources::load(&dir).expect("the manifest parses");
    assert_eq!(sources.link_flags(), vec!["-Wl,-rpath,/tmp/midad-ldflags-probe".to_string()]);
    let so = dir.join("liba.so");
    sources.build_shared(&so).expect("the shared object links");
    let Ok(out) = Command::new("readelf").arg("-d").arg(&so).output() else {
        eprintln!("skipping the rpath half: no readelf on PATH");
        return;
    };
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("/tmp/midad-ldflags-probe"), "the linker was given the rpath: {text}");
}

#[test]
fn a_project_without_a_native_section_has_nothing_to_build() {
    let dir = project("none", "[project]\nname = \"t\"\nentry = \"main.md\"\n", &[]);
    let native = NativeSources::load(&dir).expect("manifest");
    assert!(native.is_empty());
    assert_eq!(native.linker(), "cc");
}

#[test]
fn the_missing_compiler_message_names_what_to_install() {
    let err = midad_native::native_sources::missing_compiler("c++", None).to_string();
    assert!(err.contains("`c++` is not on PATH"), "{err}");
    assert!(err.contains("apt-get install g++"), "{err}");
    assert!(err.contains("xcode-select --install"), "{err}");
}
