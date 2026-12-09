//! The `--native-all` note when the C backend refuses a program.
//!
//! The build used to say "using the Cranelift backend" before trying it, so a
//! program that neither backend covers was told it was falling back and then
//! failed with "unsupported in native subset". The note follows the attempt
//! now: it is written after Cranelift has an answer, and when the answer is a
//! refusal the build says so instead of describing a path that does not exist.
#![allow(clippy::expect_used)]

use std::process::Command;

fn cc_ok() -> bool {
    Command::new("cc")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Build `body` with `--native-all`, answering the exit code and everything the
/// command printed, stdout and stderr together.
fn build(tag: &str, body: &str) -> (i32, String) {
    build_with(tag, body, &[])
}

/// As [`build`], with extra flags before `-o`: `--backend c` picks one backend.
fn build_with(tag: &str, body: &str, extra: &[&str]) -> (i32, String) {
    let dir = std::env::temp_dir().join(format!("midad-native-fallback-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let f = dir.join("app.md");
    std::fs::write(&f, body).expect("write");
    let out = dir.join("app.bin");
    let res = Command::new(env!("CARGO_BIN_EXE_midad"))
        .arg("build")
        .arg(&f)
        .arg("--native-all")
        .args(extra)
        .arg("-o")
        .arg(&out)
        .output()
        .expect("run midad");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&res.stdout),
        String::from_utf8_lossy(&res.stderr)
    );
    (res.status.code().unwrap_or(-1), text)
}

#[test]
fn a_refused_fallback_is_not_announced_before_it_is_tried() {
    if !cc_ok() {
        return;
    }
    // `sort` is refused by the C backend and by Cranelift, so there is no
    // native build for this program at all.
    let (code, text) = build(
        "sort",
        "---\nmidad: \"0.1\"\nmodule: app\n---\n```exec\nlet xs = [3, 1, 2];\nsort(xs);\nprint(str(xs));\n```\n",
    );
    assert_eq!(
        code, 1,
        "the build must fail when neither backend covers the program: {text}"
    );
    assert!(
        !text.contains("using the Cranelift backend"),
        "the build promised a fallback it did not get: {text}"
    );
    assert!(
        text.contains("C backend"),
        "the message must name the C backend's refusal: {text}"
    );
    assert!(
        text.contains("Cranelift"),
        "the message must name the Cranelift refusal: {text}"
    );
}

#[test]
fn a_fallback_that_builds_says_so_after_it_builds() {
    if !cc_ok() {
        return;
    }
    // `upper` is refused by the C backend by name and built by Cranelift, which
    // is the documented fallback.
    let (code, text) = build(
        "upper",
        "---\nmidad: \"0.1\"\nmodule: app\n---\n```exec\nprint(upper(\"x\"));\n```\n",
    );
    assert_eq!(code, 0, "the fallback must build this program: {text}");
    assert!(
        text.contains("Cranelift"),
        "the message must say the fallback built it: {text}"
    );
}

/// The program from the tutorial page: `split` is refused by the C backend,
/// `json.parse` by Cranelift, and the command that calls them is `remote`.
const TUTORIAL_REPORT: &str = r#"---
midad: "0.1"
module: report
permissions:
  fs_read: ["./"]
  net: ["http://127.0.0.1:18820/counts.json"]
---

# notes report

```fn
function counts(text: string): map {
  let lines = split(trim(text), "\n");
  let words = 0;
  for line in lines {
    for word in split(line, " ") {
      if word != "" {
        words = words + 1;
      }
    }
  }
  return {"lines": len(lines), "words": words};
}
```

```command:report
if len(args) == 0 {
  print("usage: midad run report.md report <file>");
} else {
  let path = at(args, 0);
  let text = read_file(path);
  if is_none(text) {
    print("cannot read " + path);
  } else {
    print(json.stringify(counts(unwrap_or(text, ""))));
  }
}
```

```command:remote
let body = http_get("http://127.0.0.1:18820/counts.json");
if is_none(body) {
  print("no answer from the server");
} else {
  let counts = json.parse(unwrap_or(body, ""));
  print("lines: " + str(get(counts, "lines")));
  print("words: " + str(get(counts, "words")));
}
```
"#;

/// A program whose route is answered by an inline body, which no native build
/// can serve.
const ROUTE_INLINE: &str = r#"---
midad: "0.1"
module: pub
permissions:
  listen: ["127.0.0.1:18820"]
---

# pub

```route:GET /c
return respond(200, {"a": 1});
```
"#;

/// The exact line a refusal prints. These are the strings a reader sees, so a
/// change to one is a change to what the tool says, not a refactor.
#[test]
fn a_refusal_states_each_fact_once() {
    let (code, text) = build("wording", TUTORIAL_REPORT);
    assert_eq!(code, 1, "neither backend covers this program:\n{text}");
    assert_eq!(
        text.trim(),
        "no native build for this program: the C backend does not cover it: argument 1 of `split` has the wrong type; the Cranelift backend refused it too: call to non-native function json.parse in native subset (in function `remote`); `midad run` runs it in the interpreter"
    );
    // The compiled symbol for the command `remote` is not something a reader of
    // the program can find, and the phrase the CLI already used is not repeated.
    assert!(!text.contains("midad_cmd_"), "the internal symbol name reached the message:\n{text}");
    assert!(
        !text.contains("unsupported in native subset: "),
        "the CLI and the error both said the program is outside the native subset:\n{text}"
    );
    assert_eq!(
        text.matches("the C backend").count(),
        1,
        "the C backend is named once, not once per layer:\n{text}"
    );
}

#[test]
fn a_backend_choice_refusal_names_the_backend_once() {
    let (code, text) = build_with("backend-c", TUTORIAL_REPORT, &["--backend", "c"]);
    assert_eq!(code, 1, "the C backend cannot build this program:\n{text}");
    assert_eq!(
        text.trim(),
        "no native build for this program: the C backend does not cover it: argument 1 of `split` has the wrong type; `--native-all` without `--backend` tries Cranelift, and `midad run` runs it in the interpreter"
    );
}

#[test]
fn a_route_refusal_reads_as_one_sentence_per_backend() {
    let (code, text) = build("route", ROUTE_INLINE);
    assert_eq!(code, 1, "a native build cannot serve an inline route body:\n{text}");
    assert_eq!(
        text.trim(),
        "no native build for this program: the C backend does not cover it: route:GET /c: a native build serves a route only when it is answered by a named handler (`handler: name`), not by an inline body; the Cranelift backend refused it too: a whole-program native build runs `exec`, its functions and its commands, and cannot serve HTTP (routes); `midad run` runs it in the interpreter"
    );
}

/// A `cc` that fails the way a broken toolchain does. The failure is a backend
/// error, not a refusal, and the message used to stack two prefixes in front of
/// cc's own words: `c backend failed: native backend error: cc failed with ...`.
#[cfg(unix)]
#[test]
fn a_compiler_failure_is_reported_once() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("midad-native-fallback-{}-cc", std::process::id()));
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("dir");
    let cc = bin.join("cc");
    std::fs::write(&cc, "#!/bin/sh\necho 'cc: cannot find crt1.o' >&2\nexit 1\n").expect("write cc");
    std::fs::set_permissions(&cc, std::fs::Permissions::from_mode(0o755)).expect("chmod cc");
    let app = dir.join("app.md");
    std::fs::write(&app, "---\nmidad: \"0.1\"\nmodule: app\n---\n\n```exec\nprint(\"hi\");\n```\n").expect("write app");

    let res = Command::new(env!("CARGO_BIN_EXE_midad"))
        .arg("build")
        .arg(&app)
        .args(["--native-all", "--backend", "c", "-o"])
        .arg(dir.join("app.bin"))
        .env("PATH", &bin)
        .output()
        .expect("run midad");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&res.stdout),
        String::from_utf8_lossy(&res.stderr)
    );
    assert_eq!(res.status.code(), Some(1), "the build must fail when cc does:\n{text}");
    assert!(
        text.contains("the C backend could not build it: cc failed with exit status: 1; kept "),
        "the failure is reported once, with cc's own words:\n{text}"
    );
    assert!(!text.contains("native backend error"), "a second prefix is stacked in front of it:\n{text}");
    assert!(!text.contains("c backend failed"), "the old wording is back:\n{text}");
}

/// The whole-program entry is a symbol the compiler makes up for `exec`. It is
/// not a function anyone wrote, so it is not named; the reason still is.
#[test]
fn a_synthetic_entry_is_not_named() {
    let (code, text) = build(
        "sort",
        "---\nmidad: \"0.1\"\nmodule: s\n---\n\n```exec\nlet xs = [3, 1, 2];\nsort(xs);\nprint(str(xs));\n```\n",
    );
    assert_eq!(code, 1, "neither backend covers `sort`:\n{text}");
    assert_eq!(
        text.trim(),
        "no native build for this program: the C backend does not cover it: builtin `sort`; the Cranelift backend refused it too: call to non-native function sort in native subset; `midad run` runs it in the interpreter"
    );
    assert!(
        !text.contains("midad_program_main"),
        "a symbol the compiler made up reached the message:\n{text}"
    );
}
