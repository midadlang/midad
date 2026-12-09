//! Differential tests for the C backend: every program is compiled to C,
//! built with the system compiler, and its printed output compared with the
//! value the same program produces when interpreted. The tests skip (with a
//! printed note) when no C compiler is installed, because the backend needs one.
#![allow(clippy::expect_used)]

use std::path::PathBuf;
use std::process::Command;

fn cc_available() -> bool {
    Command::new("cc").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn analyze(src: &'static str) -> midad_core::ast::Program<'static> {
    let (p, d) = midad_core::analyze(src);
    assert!(d.iter().all(|x| x.is_warning()), "static errors: {d:?}");
    p.expect("program")
}

fn src_of(body: &str) -> &'static str {
    Box::leak(
        format!("---\nmdx: \"0.1\"\nmodule: t\n---\n{body}\n")
            .into_boxed_str(),
    )
}

/// A temp directory that no other test in this process shares.
///
/// Tests run in parallel threads, so a fixed name per process let two of them
/// write and delete the same `prog.c` while `cc` was reading it. CI caught it
/// as "cc failed: prog.c: No such file or directory".
fn unique_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("midad-{tag}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// A `boolean` crosses as a C `int` holding 0 or 1, which is what the build side
/// promises a linked function. The prototype is the contract, so it is checked
/// as text: calling it would need a real object to link, which the build half
/// supplies.
#[test]
fn a_boolean_extern_is_declared_as_a_c_int() {
    let src: &'static str = Box::leak(
        "---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  ffi: [\"is_even\", \"toggle\"]\n---\n```fn\nextern \"C\" fn is_even(n: number): boolean;\nextern \"C\" fn toggle(flag: boolean): boolean;\n```\n```exec\nprint(1);\n```\n"
            .to_string()
            .into_boxed_str(),
    );
    let program = analyze(src);
    let c = midad_native::c_backend::emit_program_c(&program, true).expect("emit C");
    assert!(
        c.contains("extern int is_even(long a0);"),
        "a number crosses as a long and a boolean returns as an int: {}",
        c.lines().filter(|l| l.contains("is_even")).collect::<Vec<_>>().join(" | ")
    );
    assert!(
        c.contains("extern int toggle(int a0);"),
        "a boolean argument crosses as a C int: {}",
        c.lines().filter(|l| l.contains("toggle")).collect::<Vec<_>>().join(" | ")
    );
    if cc_available() {
        // and the prototype has to compile inside the generated file, not just
        // read right on its own
        let dir = unique_dir("extern-bool");
        let out = dir.join("prog");
        midad_native::c_backend::build_program_c(&program, out.to_str().expect("utf-8")).expect("build via C");
    }
}

/// Compile `body` through the C backend, run it, and return its stdout.
fn run_c(body: &str) -> Option<String> {
    if !cc_available() {
        eprintln!("skipping: no C compiler on PATH");
        return None;
    }
    let program = analyze(src_of(body));
    let out = unique_dir("c-test").join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    midad_native::c_backend::build_program_c(&program, &out_s).expect("build via C");
    let run = Command::new(&out).output().expect("run built program");
    assert!(run.status.success(), "program exited {:?}", run.status);
    Some(String::from_utf8_lossy(&run.stdout).to_string())
}

/// Compile and run without asserting success: the safety tests need the exit
/// code and the message the program refused with.
fn run_c_raw(body: &str) -> Option<(i32, String, String)> {
    if !cc_available() {
        eprintln!("skipping: no C compiler on PATH");
        return None;
    }
    let program = analyze(src_of(body));
    let out = unique_dir("c-safe").join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    midad_native::c_backend::build_program_c(&program, &out_s).expect("build via C");
    let run = Command::new(&out).output().expect("run built program");
    Some((
        run.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&run.stdout).to_string(),
        String::from_utf8_lossy(&run.stderr).to_string(),
    ))
}

/// A compiled program must refuse bad arithmetic the way the interpreter does:
/// a message and a non-zero exit, never a signal and never a wrong number.
#[test]
fn division_by_zero_refuses_instead_of_crashing() {
    let body = r#"```exec
let a = 10;
let b = 0;
print(a / b);
```"#;
    let Some((code, out, err)) = run_c_raw(body) else { return };
    assert_eq!(code, 1, "exit {code}, stderr {err}");
    assert!(err.contains("division by zero"), "stderr: {err}");
    assert!(out.is_empty(), "printed before refusing: {out}");
}

#[test]
fn modulo_by_zero_refuses_instead_of_crashing() {
    let body = r#"```exec
let a = 10;
let b = 0;
print(a % b);
```"#;
    let Some((code, _out, err)) = run_c_raw(body) else { return };
    assert_eq!(code, 1, "exit {code}, stderr {err}");
    assert!(err.contains("division by zero"), "stderr: {err}");
}

#[test]
fn integer_overflow_refuses_instead_of_wrapping() {
    let body = r#"```exec
let m = 9223372036854775807;
print(m + 1);
```"#;
    let Some((code, out, err)) = run_c_raw(body) else { return };
    assert_eq!(code, 1, "exit {code}, stderr {err}");
    assert!(err.contains("integer overflow"), "stderr: {err}");
    assert!(out.is_empty(), "printed a wrapped number: {out}");
}

#[test]
fn int_of_a_non_number_refuses_instead_of_returning_zero() {
    let body = r#"```exec
print(int("abc"));
```"#;
    let Some((code, out, err)) = run_c_raw(body) else { return };
    assert_eq!(code, 1, "exit {code}, stderr {err}");
    assert!(err.contains("not an integer"), "stderr: {err}");
    assert!(!out.contains('0'), "returned a value instead of refusing: {out}");
}

/// A piece of a split document is a view into the buffer, not a NUL-terminated
/// string: the character after it is the separator. The parser used to call
/// strtol on it, which read past the piece and refused a good number, so
/// `int(at(pair, 1))` worked on the last piece only. It has to work on every
/// piece.
#[test]
fn numbers_parse_out_of_split_pieces() {
    let body = r#"```exec
const doc = "x:5,y:6,z:7";
const lines = split(doc, ",");
let i = 0;
let sum = 0;
while (i < len(lines)) {
  const pair = split(str(at(lines, i)), ":");
  sum = sum + int(at(pair, 1));
  i = i + 1;
}
print(str(sum));
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out.trim(), "18");
}

#[test]
fn int_of_an_out_of_range_float_refuses_instead_of_saturating() {
    let body = r#"```exec
print(int(9007199254740993.0 * 100000.0));
```"#;
    let Some((code, out, err)) = run_c_raw(body) else { return };
    assert_eq!(code, 1, "exit {code}, stderr {err}");
    assert!(err.contains("out of range"), "stderr: {err}");
    assert!(!out.contains("9223372036854775807"), "saturated to the maximum: {out}");
}

/// The option-returning parse forms are the documented way to handle user
/// input, so they have to exist and behave in the compiled backend too.
#[test]
fn parse_forms_return_options_in_c() {
    let body = r#"```exec
let ok = int.parse("42");
if let Some(v) = ok {
  print(v);
}
print(int_or("7x", 5));
let bad = int.parse("abc");
if let Some(v) = bad {
  print(v);
} else {
  print("none");
}
print(float.parse("1.5"));
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out, "42\n5\nnone\nSome(1.5)\n");
}

#[test]
fn strings_concat_len_split_join() {
    let body = r#"```exec
let s = "";
let i = 0;
while (i < 3) {
  s = s + "ab";
  i = i + 1;
}
print(str(len(s)));
const parts = split("a,b,c", ",");
print(join(parts, "-"));
print(str(len(parts)));
if (s == "ababab") {
  print("equal");
} else {
  print("different");
}
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out, "6\na-b-c\n3\nequal\n");
}

/// In-place append must never change what another variable sees. `s` is
/// appended to after `t` copies it, so the backend has to fall back to
/// allocating a fresh buffer.
#[test]
fn aliased_string_keeps_its_value() {
    let body = r#"```exec
let s = "";
let i = 0;
while (i < 3) {
  s = s + "ab";
  i = i + 1;
}
let t = s;
s = s + "cd";
print(t);
print(s);
print(str(len(t)));
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out, "ababab\nabababcd\n6\n");
}

#[test]
fn lists_push_at_len() {
    let body = r#"```exec
let xs = [];
let i = 0;
while (i < 5) {
  push(xs, i * 2);
  i = i + 1;
}
let j = 0;
let sum = 0;
while (j < len(xs)) {
  sum = sum + int(at(xs, j));
  j = j + 1;
}
print(str(sum));
print(str(len(xs)));
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out, "20\n5\n");
}

#[test]
fn maps_put_get_keys() {
    let body = r#"```exec
let m = {};
let i = 0;
while (i < 100) {
  m = put(m, "k" + str(i), i);
  i = i + 1;
}
print(str(len(keys(m))));
print(str(int(unwrap_or(get(m, "k42"), "0"))));
print(str(int(unwrap_or(get(m, "absent"), "7"))));
// Keys come back in byte order, as the interpreter's sorted map gives them. The
// C runtime returned them in hash order until this loop existed: the same
// program printed "c a b" here and "a b c" in the other two paths.
let o = {};
o = put(o, "b", 1);
o = put(o, "a", 2);
o = put(o, "c", 3);
let ks = keys(o);
let j = 0;
while (j < len(ks)) {
  print(at(ks, j));
  j = j + 1;
}
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out, "100\n42\n7\na\nb\nc\n");
}

#[test]
fn a_typed_local_takes_a_map_value_unboxed() {
    // `let s = 0` is a C `long`; `s = get(m, k)` hands it a boxed `MxVal`.
    // The backend emitted the assignment without unboxing and cc refused the
    // program ("incompatible type for argument 1 of 'mx_rel_v'"), so a group-by
    // over a map could not be compiled at all. Found by the `db` benchmark.
    let body = r#"```exec
let sums = {};
let i = 0;
while (i < 1000) {
  let key = "r" + str(i % 7);
  let amount = (i * 7) % 1000;
  let s = 0;
  if (has(sums, key)) { s = get(sums, key); }
  sums = put(sums, key, s + amount);
  i = i + 1;
}
let k = 0;
while (k < 7) {
  let key = "r" + str(k);
  let s = 0;
  if (has(sums, key)) { s = get(sums, key); }
  print(key + "=" + str(s));
  k = k + 1;
}
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out, "r0=71497\nr1=71498\nr2=71499\nr3=71500\nr4=71501\nr5=71502\nr6=70503\n");
}

#[test]
fn a_typed_return_takes_a_map_value_unboxed() {
    // The same unbox on the way out: a function declared `: number` that
    // returns a map value stored the boxed value in a `long` in its epilogue.
    let body = r#"```fn
function pick(m: map, k: string): number {
  return get(m, k);
}
```

```exec
let m = {};
m = put(m, "a", 41);
print(str(pick(m, "a") + 1));
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out, "42\n");
}

#[test]
fn starts_with_matches_the_interpreter() {
    // Coverage, not a defect: `starts_with` was refused by the C backend while
    // `contains` was covered, so the same program ran on the other two paths.
    let body = r#"```exec
print(str(starts_with("midad", "mid")));
print(str(starts_with("midad", "")));
print(str(starts_with("midad", "midad!")));
print(str(starts_with("", "a")));
print(str(starts_with("midad", "dad")));
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out, "true\ntrue\nfalse\nfalse\nfalse\n");
}

#[test]
fn list_and_map_edits_match_the_interpreter() {
    // set_at, remove_at, del and substr were refused by the C backend, so a
    // program that edits a list or drops a key ran on the other two paths and
    // not here. The edits are in place, the way the interpreter's own list
    // edits are: `remove_at(l, 0)` shortens `l` and answers the element it
    // took out. The map half runs sixty keys through every-third deletion, which is
    // the backward-shift path in `mx_del` rather than a single empty slot.
    let body = r#"```exec
let l = [1, 2, 3];
set_at(l, 1, 9);
print(str(at(l, 0)) + "," + str(at(l, 1)) + "," + str(at(l, 2)));
let gone = remove_at(l, 0);
print(str(len(l)) + ":" + str(at(l, 0)) + "," + str(at(l, 1)));
print(str(gone));
print(str(len(l)));
let m = {};
m = put(m, "a", 1);
m = put(m, "b", 2);
m = del(m, "a");
print(str(has(m, "a")) + "," + str(has(m, "b")) + "," + str(len(keys(m))));
print(substr("midad", 1, 3));
print(substr("midad", 4, 10));
print(substr("midad", 10, 2));
print(substr("héllo", 1, 2));
let big = {};
let i = 0;
while (i < 60) {
  big = put(big, "k" + str(i), i);
  i = i + 1;
}
let j = 0;
while (j < 60) {
  if (j % 3 == 0) { big = del(big, "k" + str(j)); }
  j = j + 1;
}
let missing = 0;
let found = 0;
let k = 0;
while (k < 60) {
  if (has(big, "k" + str(k))) { found = found + 1; } else { missing = missing + 1; }
  k = k + 1;
}
print(str(len(keys(big))) + " " + str(found) + " " + str(missing));
print(str(int(unwrap_or(get(big, "k1"), "0"))) + "," + str(int(unwrap_or(get(big, "k59"), "0"))));
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out, "1,9,3\n2:9,3\n1\n2\nfalse,true,1\nida\nd\n\nél\n40 40 20\n1,59\n");
}

#[test]
fn str_of_a_list_is_refused_with_the_native_message() {
    // Before this, the C backend emitted `mx_to_str(list)`, cc failed with a
    // type mismatch, and the person compiling a program got a compiler error
    // for a program the other two paths run happily.
    let body = r#"```exec
let xs = [1, 2, 3];
print(str(xs));
```"#;
    let program = analyze(src_of(body));
    let out = unique_dir("c-str-list").join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    let err = midad_native::c_backend::build_program_c(&program, &out_s).expect_err("must refuse");
    let text = err.to_string();
    assert!(
        text.contains("native str() supports number, boolean and string for now"),
        "refusal did not carry the native message: {text}"
    );
}

#[test]
fn a_variable_named_like_a_c_keyword_is_refused_by_name() {
    // The sentence a person reads here has to name the variable and what to do
    // about it, and nothing else: it is printed after the caller's "the C
    // backend does not cover it: ", so naming the backend again said it twice.
    let body = r#"```exec
let int = 1;
print(int);
```"#;
    let program = analyze(src_of(body));
    let out = unique_dir("c-keyword").join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    let err = midad_native::c_backend::build_program_c(&program, &out_s).expect_err("must refuse");
    assert_eq!(
        err.to_string(),
        "a variable named `int`: it is a C keyword (rename it)"
    );
}

#[test]
fn break_and_continue_run_in_compiled_code() {
    // C's break and continue mean what midad's do inside the emitted while, so
    // the same program must print the same thing here as in the interpreter.
    let body = r#"```exec
let i = 0;
let total = 0;
while (i < 10) {
  i++;
  if (i % 2 == 0) {
    continue;
  }
  if (i > 7) {
    break;
  }
  total += i;
}
print(str(total) + " " + str(i));
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out, "16 9\n");
}

#[test]
fn json_get_and_arithmetic() {
    let body = r#"```exec
const doc = "{{\"a\": 1, \"b\": \"two\", \"c\": 3}}";
print(str(int(unwrap_or(json_get(doc, "a"), "0")) + int(unwrap_or(json_get(doc, "c"), "0"))));
print(unwrap_or(json_get(doc, "b"), "missing"));
print(unwrap_or(json_get(doc, "zz"), "missing"));
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out, "4\ntwo\nmissing\n");
}

#[test]
fn functions_with_collection_parameters() {
    let body = r#"```fn
function total(xs: list): number {
  let i = 0;
  let sum = 0;
  while (i < len(xs)) {
    sum = sum + int(at(xs, i));
    i = i + 1;
  }
  return sum;
}
```

```exec
let xs = [1, 2, 3, 4];
print(str(total(xs)));
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out, "10\n");
}

/// Options and results: constructors, `?`, and `if let` in both arms.
#[test]
fn options_results_and_question_mark() {
    let body = r#"```fn
function maybe(n: number): option {
  if (n > 0) {
    return Some(n * 2);
  }
  return None;
}

function twice(n: number): option {
  let v = maybe(n)?;
  return Some(int(v) + 1);
}

function checked(n: number): result {
  if (n < 0) {
    return Err("negative");
  }
  return Ok(n + 1);
}
```

```exec
if let Some(x) = twice(10) {
  print(str(int(x)));
} else {
  print("none");
}
if let Some(y) = twice(-5) {
  print(str(int(y)));
} else {
  print("none");
}
if let Ok(v) = checked(4) {
  print(str(int(v)));
}
if let Err(e) = checked(-1) {
  print(e);
}
print(str(is_some(maybe(1))));
print(str(is_none(maybe(0))));
print(str(is_ok(checked(1))));
print(str(is_err(checked(-1))));
```"#;
    let Some(out) = run_c(body) else { return };
    assert_eq!(out, "21\nnone\n5\nnegative\ntrue\ntrue\ntrue\ntrue\n");
}

/// Checked arithmetic must catch what it claims to catch, and unchecked builds
/// must stay fast enough to be worth choosing.
#[test]
fn checked_build_traps_on_division_by_zero() {
    if !cc_available() {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    let body = r#"```exec
let zero = 0;
print(str(1 / zero));
```"#;
    let program = analyze(src_of(body));
    let dir = std::env::temp_dir().join(format!("midad-c-chk-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let out = dir.join("chk");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    midad_native::c_backend::build_program_c_with(&program, &out_s, true).expect("build via C");
    let run = Command::new(&out).output().expect("run");
    assert!(!run.status.success(), "a division by zero must not exit 0");
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(err.contains("division by zero"), "stderr was {err:?}");
}

/// Every shipped example the C backend can compile must print exactly what the
/// interpreter prints for it. Examples it refuses are skipped here; they are
/// covered by the refusal message test elsewhere.
#[test]
fn examples_match_the_interpreter() {
    if !cc_available() {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let midad_bin = root.join("target/release/midad");
    if !midad_bin.exists() {
        eprintln!("skipping: build the release binary first (cargo build --release)");
        return;
    }
    let temp = std::env::temp_dir().join(format!("midad-c-ex-{}", std::process::id()));
    std::fs::create_dir_all(&temp).expect("temp dir");
    let mut compared = 0;
    let mut dirs = vec![root.join("docs/brief")];
    dirs.push(root.join("examples"));
    for dir in dirs {
    for entry in std::fs::read_dir(&dir).expect("example dir") {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("read example");
        // A server example never exits, so comparing its output means killing
        // it, which is what bench/examples_parity.py does with a timeout. This
        // test compares whole-program output, so it only takes programs.
        if text.contains("```route:") || text.contains("\nstatic:") || !text.contains("```exec") {
            continue;
        }
        let leaked: &'static str = Box::leak(text.into_boxed_str());
        let (program, diags) = midad_core::analyze(leaked);
        let Some(mut program) = program else { continue };
        if !diags.is_empty() {
            continue;
        }
        // A program means the directory its file lives in: a relative grant and
        // a relative path resolve against it, so a program built from the text
        // alone would read whatever directory the test happened to run in.
        if let Some(parent) = path.parent() {
            program.dir = parent.to_path_buf();
        }
        // build into the temp dir, never next to the source: an artifact in the
        // tree is one `git add -A` away from being committed
        let out = temp.join(path.file_stem().expect("stem").to_string_lossy().to_string());
        let out_s = out.to_str().expect("utf-8 path").to_string();
        if midad_native::c_backend::build_program_c(&program, &out_s).is_err() {
            continue;
        }
        let native = Command::new(&out).output().expect("run native");
        let interp = Command::new(&midad_bin).arg("run").arg(&path).output().expect("run interpreter");
        assert_eq!(
            String::from_utf8_lossy(&native.stdout),
            String::from_utf8_lossy(&interp.stdout),
            "{} printed differently through the C backend",
            path.display()
        );
        compared += 1;
    }
    }
    assert!(compared > 0, "no example was compared; the test would prove nothing");
}

/// A `par` loop must print what the interpreter prints, and the thread count
/// must not change the answer.
#[test]
fn par_loop_matches_the_interpreter() {
    if !cc_available() {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    let src = r#"---
mdx: "0.1"
module: par_test
---

# par_test

```exec
let total = 0;
par i in 0..1000 with total {
  if (i % 3 == 0) {
    total = total + i;
  }
}
print(str(total));

let f = 0.0;
par k in 0..10 with f {
  f = f + 0.5;
}
print(str(f));
```
"#;
    let dir = std::env::temp_dir().join(format!("midad-par-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let src_path = dir.join("par_test.md");
    std::fs::write(&src_path, src).expect("write source");
    let leaked: &'static str = Box::leak(src.to_string().into_boxed_str());
    let (program, diags) = midad_core::analyze(leaked);
    assert!(diags.is_empty(), "the par test program has diagnostics: {diags:?}");
    let program = program.expect("par test program parses");
    let out = dir.join("par_test");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    midad_native::c_backend::build_program_c(&program, &out_s).expect("C backend builds par");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let midad_bin = root.join("target/release/midad");
    let expected = if midad_bin.exists() {
        let interp = Command::new(&midad_bin).arg("run").arg(&src_path).output().expect("run interpreter");
        String::from_utf8_lossy(&interp.stdout).to_string()
    } else {
        // the values are stable: the interpreter and every thread count agree
        String::new()
    };
    for threads in ["1", "3", "8"] {
        let native = Command::new(&out).env("MIDAD_THREADS", threads).output().expect("run native");
        let got = String::from_utf8_lossy(&native.stdout).to_string();
        assert_eq!(got, "166833\n5\n", "par printed a different value with MIDAD_THREADS={threads}");
        if !expected.is_empty() {
            assert_eq!(got, expected, "par and the interpreter disagree with MIDAD_THREADS={threads}");
        }
    }
}

/// The whole benchmark suite must produce the same output through the C
/// backend as it does interpreted. The expected values are the ones the
/// interpreter prints for the same files.
#[test]
fn every_workload_prints_the_interpreted_value() {
    if !cc_available() {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    let cases = [
        ("loops", "199999990000000\n"),
        ("strcat", "10000\n"),
        ("splitjoin", "297800\n"),
        ("lists", "199990000\n"),
        ("maps", "20000\n"),
        ("json", "35000\n"),
        ("fib", "196418\n"),
    ];
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (name, want) in cases {
        let path = root.join("bench/workloads").join(format!("{name}.md"));
        let text = std::fs::read_to_string(&path).expect("read workload");
        let leaked: &'static str = Box::leak(text.into_boxed_str());
        let program = analyze(leaked);
        let dir = std::env::temp_dir().join(format!("midad-c-bench-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let out = dir.join(name);
        let out_s = out.to_str().expect("utf-8 path").to_string();
        midad_native::c_backend::build_program_c(&program, &out_s).expect("build via C");
        let run = Command::new(&out).output().expect("run");
        assert_eq!(
            String::from_utf8_lossy(&run.stdout),
            want,
            "{name} printed a different value through the C backend"
        );
    }
}

/// A `state` block is a file-scope cell: a function and the `exec` block see
/// the same value, and `function main()` (the documented entry name) is called
/// after `exec` rather than colliding with C's `main`.
#[test]
fn state_and_a_function_named_main() {
    let program = analyze(src_of(
        "```state\ncount: number = 0;\ngreeting: string = \"hi\";\n```\n```fn\nfunction bump() {\n  count = count + 2;\n}\nfunction main() {\n  bump();\n  bump();\n  print(greeting + \" \" + str(count));\n}\n```\n",
    ));
    let dir = std::env::temp_dir().join(format!("midad-c-state-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let out = dir.join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    midad_native::c_backend::build_program_c(&program, &out_s).expect("build via C");
    let run = Command::new(&out).output().expect("run");
    assert_eq!(String::from_utf8_lossy(&run.stdout), "hi 4\n");
}

/// An `ai:intent` has no model in a native build, so a call lowers to the
/// intent's own fallback - the same value the interpreter returns when no model
/// is configured.
#[test]
fn intent_call_lowers_to_its_fallback() {
    let src: &'static str = Box::leak(
        format!(
            "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  ai: true\n---\n{}\n",
            "```ai:intent\nname: mood\ninput: text: string\noutput: string\nprompt: Classify the mood.\nfallback: \"neutral\"\n```\n```exec\nlet t = \"quiet\";\nprint(\"mood: \" + mood(t));\n```"
        )
        .into_boxed_str(),
    );
    let program = analyze(src);
    let dir = std::env::temp_dir().join(format!("midad-c-intent-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let out = dir.join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    midad_native::c_backend::build_program_c(&program, &out_s).expect("build via C");
    let run = Command::new(&out).output().expect("run");
    assert_eq!(String::from_utf8_lossy(&run.stdout), "mood: neutral\n");
}

/// `html("NAME")` renders through the C backend too, with the same escaping as
/// the interpreter: an interpolated value is escaped, `{{! }}` is not, and a
/// float prints the way the interpreter prints it.
#[test]
fn html_block_renders_through_c() {
    let program = analyze(src_of(
        "```html:t\np.a {{ v }}|{{! v }}|{{ n }}\n```\n```exec\nlet v = \"<b>&\\\"\";\nlet n = 1.5;\nprint(html(\"t\"));\n```\n",
    ));
    let dir = std::env::temp_dir().join(format!("midad-c-html-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let out = dir.join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    midad_native::c_backend::build_program_c(&program, &out_s).expect("build via C");
    let run = Command::new(&out).output().expect("run");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "<p class=\"a\">&lt;b&gt;&amp;&quot;|<b>&\"|1.5</p>\n",
        "the C backend rendered the template differently from the interpreter"
    );
}

#[test]
fn function_references_compile_through_c() {
    if !cc_available() {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/function_refs.md")).expect("example");
    let leaked: &'static str = Box::leak(text.into_boxed_str());
    let program = analyze(leaked);
    let out = unique_dir("c-fnref").join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    midad_native::c_backend::build_program_c(&program, &out_s).expect("build via C");
    let run = Command::new(&out).output().expect("run built program");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "12\n81\nhi!!\n30\n20\n14\n42\n");
}

/// A command runs on its own, with `args` as the words after its name, and
/// `exec` does not run for it: the same dispatch the interpreter does. An
/// unknown name is refused the same way too, with exit code 2.
#[test]
fn commands_dispatch_like_the_interpreter() {
    if !cc_available() {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    let body = r#"
```command:greet
print("greet " + str(len(args)));
let k = 0;
while k < len(args) {
  print("arg " + str(k) + ": " + at(args, k));
  k = k + 1;
}
```
```command:plain
print("plain");
```
```exec
print("exec");
```
"#;
    let program = analyze(src_of(body));
    let dir = unique_dir("c-cmd");
    let out = dir.join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    midad_native::c_backend::build_program_c(&program, &out_s).expect("build via C");

    let run = |args: &[&str]| {
        let r = Command::new(&out).args(args).output().expect("run built program");
        (
            r.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&r.stdout).to_string(),
            String::from_utf8_lossy(&r.stderr).to_string(),
        )
    };

    let (code, out_text, _) = run(&["greet", "a", "b"]);
    assert_eq!(code, 0);
    assert_eq!(out_text, "greet 2\narg 0: a\narg 1: b\n");

    let (code, out_text, _) = run(&["plain"]);
    assert_eq!(code, 0);
    assert_eq!(out_text, "plain\n");

    // No command named: `exec` runs, as interpreted.
    let (code, out_text, _) = run(&[]);
    assert_eq!(code, 0);
    assert_eq!(out_text, "exec\n");

    let (code, out_text, err) = run(&["nope"]);
    assert_eq!(code, 2);
    assert_eq!(out_text, "");
    assert!(err.contains("unknown command `nope`"), "stderr was {err:?}");
}

// ---------------------------------------------------------------------------
// Memory: the C runtime reference-counts, so a loop's temporaries are freed.

/// Build `body` with extra `cc` flags and run it; `(stdout, stderr, success)`.
fn run_c_flags(body: &str, flags: &[&str]) -> Option<(String, String, bool)> {
    if !cc_available() {
        eprintln!("skipping: no C compiler on PATH");
        return None;
    }
    let program = analyze(src_of(body));
    let out = unique_dir("c-mem").join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    let flags: Vec<String> = flags.iter().map(|f| f.to_string()).collect();
    midad_native::c_backend::build_program_c_flags(&program, &out_s, true, &flags).expect("build via C");
    let run = Command::new(&out).env("ASAN_OPTIONS", "detect_leaks=0").output().expect("run built program");
    Some((
        String::from_utf8_lossy(&run.stdout).to_string(),
        String::from_utf8_lossy(&run.stderr).to_string(),
        run.status.success(),
    ))
}

/// The `mx-stats: made=N live=M` line a `-DMX_STATS` build prints at exit.
fn live_objects(stderr: &str) -> i64 {
    let line = stderr.lines().find(|l| l.starts_with("mx-stats: made=")).expect("stats line");
    line.rsplit("live=").next().expect("live=").trim().parse().expect("live count")
}

fn churn(n: usize) -> String {
    // strings built and dropped, a map and a list per iteration, a split whose
    // pieces outlive the list, a returned string, a break and a continue
    format!(
        "```fn\nfunction mk(n: number): string {{\n  let s = \"\";\n  let i = 0;\n  while (i < n) {{\n    s = s + str(i) + \",\";\n    i = i + 1;\n  }}\n  return s;\n}}\nfunction wrap(xs: list): map {{\n  let m = {{\"a\": \"x\"}};\n  m = put(m, \"list\", xs);\n  m = put(m, \"n\", len(xs));\n  return m;\n}}\nfunction find(xs: list, want: string): option {{\n  let i = 0;\n  while (i < len(xs)) {{\n    let it = at(xs, i);\n    if (str(it) == want) {{\n      return Some(it);\n    }}\n    i = i + 1;\n  }}\n  return None;\n}}\n```\n```exec\nlet total = 0;\nlet kept = \"\";\nlet i = 0;\nwhile (i < {n}) {{\n  let a = mk(3);\n  let ps = split(mk(4), \",\");\n  if (i % 2 == 0) {{\n    i = i + 1;\n    continue;\n  }}\n  let m = wrap(ps);\n  let f = find(ps, \"2\");\n  if let Some(v) = f {{\n    kept = str(v);\n  }}\n  total = total + len(a) + len(ps) + int(get(m, \"n\"));\n  if (total > 100000000) {{\n    break;\n  }}\n  i = i + 1;\n}}\nprint(str(total));\nprint(kept);\n```\n"
    )
}

#[test]
fn a_loop_that_allocates_frees_what_it_allocates() {
    let few = run_c_flags(&churn(1000), &["-DMX_STATS"]);
    let many = run_c_flags(&churn(20000), &["-DMX_STATS"]);
    let (Some(few), Some(many)) = (few, many) else { return };
    assert!(few.2 && many.2, "{} {}", few.1, many.1);
    // an odd pass adds len("0,1,2,") + 5 pieces + 5 keys = 16
    assert_eq!(few.0, format!("{}\n2\n", 1000 / 2 * 16));
    // everything the loop made is gone by the time it ends: the count of live
    // objects does not depend on how many times the loop ran
    assert_eq!(live_objects(&few.1), live_objects(&many.1), "{} vs {}", few.1, many.1);
}

/// The same programs under AddressSanitizer: a reference released one time too
/// many is a use-after-free, which this reports and a plain run may not.
#[test]
fn reference_counting_has_no_use_after_free() {
    let probe = run_c_flags("```exec\nprint(\"x\");\n```\n", &["-fsanitize=address"]);
    let Some(probe) = probe else { return };
    if !probe.2 {
        eprintln!("skipping: this compiler cannot build with -fsanitize=address");
        return;
    }
    let (out, err, ok) =
        run_c_flags(&churn(3000), &["-fsanitize=address", "-fno-omit-frame-pointer"]).expect("built");
    assert!(ok, "{err}");
    assert_eq!(out, format!("{}\n2\n", 3000 / 2 * 16));
}

/// `trim`, `contains` and `replace` used to be emitted by the backend and never
/// defined in the runtime header, so cc failed with an undefined-function error
/// for a program the interpreter runs. They are defined now, and this pins their
/// behaviour to the interpreter's: whitespace trimmed a character at a time
/// (Unicode White_Space, as Rust's trim does), `contains` a byte substring,
/// `replace` every non-overlapping hit.
#[test]
fn trim_contains_and_replace_match_the_interpreter() {
    let body = concat!(
        "```exec\n",
        "print(trim(\"  hello  \"));\n",
        "print(str(len(trim(\"   \"))));\n",
        "print(trim(\"\u{a0}nbsp\u{a0}\"));\n",
        "print(trim(\"\u{3000}wide\u{3000}\"));\n",
        "print(contains(\"hello, world\", \"lo, w\"));\n",
        "print(contains(\"hello\", \"zz\"));\n",
        "print(contains(\"hello\", \"\"));\n",
        "print(replace(\"hello\", \"l\", \"L\"));\n",
        "print(replace(\"aaa\", \"aa\", \"b\"));\n",
        "print(replace(\"abc\", \"x\", \"y\"));\n",
        "print(replace(\"abc\", \"b\", \"\"));\n",
        "```",
    );
    let Some(out) = run_c(body) else { return };
    assert_eq!(
        out,
        "hello\n0\nnbsp\nwide\ntrue\nfalse\ntrue\nheLLo\nba\nabc\nac\n"
    );
}

/// `upper` and `lower` are refused by name instead of reaching cc, where they
/// used to fail as an undefined function.
#[test]
fn upper_is_refused_with_the_native_message() {
    let body = r#"```exec
print(upper("hello"));
```"#;
    let program = analyze(src_of(body));
    let out = unique_dir("c-upper").join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    let err = midad_native::c_backend::build_program_c(&program, &out_s).expect_err("must refuse");
    let text = err.to_string();
    assert!(
        text.contains("native upper() is not supported yet"),
        "refusal did not carry the native message: {text}"
    );
}

/// A route handler is an ordinary `function h(req: map): map`, so the ABI at a
/// server boundary is the shape it already has: one map in, one map out. A
/// native build exports `MxMap *mx_route_h(MxMap *req)` for it now, instead of
/// refusing every program with a `route:`. This builds the generated C with a
/// driver that fills a request map the way the server does, calls the exported
/// function, and compares the response with the interpreter running the same
/// handler on the same request.
#[test]
fn a_route_handler_is_callable_through_the_c_abi() {
    if !cc_available() {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    let src: &'static str = r#"---
midad: "0.1"
module: t
permissions:
  listen: ["127.0.0.1:8799"]
---
```fn
function show(req: map): map {
  let id = str(get(get(req, "params"), "id"));
  let q = str(get(get(req, "query"), "q"));
  let n = str(len(str(get(req, "body"))));
  return respond(200, id + "|" + q + "|" + n);
}
```
```route:GET /links/:id show
```
```exec
let req = {"method": "GET", "path": "/links/42", "params": {"id": "42"}, "query": {"q": "x"}, "headers": {}, "body": "hello", "ctx": {}};
let r = show(req);
print(str(get(r, "status")));
print(str(get(r, "body")));
```
"#;
    let (program, diags) = midad_core::analyze(src);
    assert!(diags.iter().all(|x| x.is_warning()), "{diags:?}");
    let program = program.expect("program");
    let mut rt = midad_core::runtime::Runtime::new(&program).expect("runtime");
    rt.capture = Some(String::new());
    rt.vm_disabled = false;
    rt.run_main().expect("interpreted run");
    let want = rt.capture.clone().unwrap_or_default();

    let source = midad_native::c_backend::emit_program_c(&program, true).expect("emit C");
    let dir = unique_dir("c-route");
    std::fs::write(dir.join("prog.c"), &source).expect("write prog.c");
    std::fs::write(
        dir.join("driver.c"),
        r#"#define main midad_program_main
#include "prog.c"
#undef main
int main(void) {
  MxMap *req = mx_map_new();
  mx_put(req, mx_str_new("method", 6), mx_str(mx_str_new("GET", 3)));
  mx_put(req, mx_str_new("path", 4), mx_str(mx_str_new("/links/42", 9)));
  MxMap *params = mx_map_new();
  mx_put(params, mx_str_new("id", 2), mx_str(mx_str_new("42", 2)));
  mx_put(req, mx_str_new("params", 6), mx_map_val(params));
  MxMap *query = mx_map_new();
  mx_put(query, mx_str_new("q", 1), mx_str(mx_str_new("x", 1)));
  mx_put(req, mx_str_new("query", 5), mx_map_val(query));
  mx_put(req, mx_str_new("headers", 7), mx_map_val(mx_map_new()));
  mx_put(req, mx_str_new("body", 4), mx_str(mx_str_new("hello", 5)));
  mx_put(req, mx_str_new("ctx", 3), mx_map_val(mx_map_new()));
  MxMap *resp = mx_route_show(req);
  mx_print_str(mx_to_str(mx_get(resp, mx_str_new("status", 6))));
  putchar('\n');
  mx_print_str(mx_to_str(mx_get(resp, mx_str_new("body", 4))));
  putchar('\n');
  return 0;
}
"#,
    )
    .expect("write driver.c");
    let bin = dir.join("driver");
    let out = Command::new("cc")
        .args(["-O1", "-fno-math-errno", "-pthread", "-I"])
        .arg(&dir)
        .arg(dir.join("driver.c"))
        .arg("-o")
        .arg(&bin)
        .output()
        .expect("run cc");
    assert!(out.status.success(), "cc: {}", String::from_utf8_lossy(&out.stderr));
    let run = Command::new(&bin).output().expect("run driver");
    assert!(run.status.success(), "driver exited {:?}", run.status);
    let got = String::from_utf8_lossy(&run.stdout).to_string();
    assert_eq!(got, want, "the compiled handler and the interpreter disagree");
    assert_eq!(got, "200\n42|x|5\n");
}

#[test]
fn doubling_a_string_stops_at_the_limit_like_the_interpreter() {
    let Some((code, _out, err)) = run_c_raw("```exec\nlet s = \"xxxxxxxxxxxxxxxx\";\nlet i = 0;\nwhile i < 40 {\n  s = s + s;\n  i = i + 1;\n}\nprint(str(len(s)));\n```") else { return };
    assert_ne!(code, 0, "must fail, not allocate until the OS kills it");
    assert!(err.contains("string would exceed"), "{err}");
}

#[test]
fn a_list_stops_growing_at_the_limit_like_the_interpreter() {
    let Some((code, _out, err)) = run_c_raw("```exec\nlet xs = [];\nlet i = 0;\nwhile i < 5000000 {\n  push(xs, i);\n  i = i + 1;\n}\nprint(str(len(xs)));\n```") else { return };
    assert_ne!(code, 0);
    assert!(err.contains("list would exceed"), "{err}");
}

#[test]
fn replace_that_would_blow_up_is_refused_in_c() {
    let Some((code, _out, err)) = run_c_raw("```exec\nlet s = \"aaaaaaaaaaaaaaaa\";\nlet i = 0;\nwhile i < 20 {\n  s = s + s;\n  i = i + 1;\n}\nlet t = replace(s, \"a\", \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\");\nprint(str(len(t)));\n```") else { return };
    assert_ne!(code, 0);
    assert!(err.contains("string would exceed"), "{err}");
}

/// `db.*` in a compiled program, against the same program interpreted: the
/// same rows, the same numbers, the same rollback. The C runtime loads SQLite
/// with dlopen at run time, so this also proves the loaded API is the one the
/// interpreter binds.
const DB_BODY: &str = r#"let c = db.open("{db}");
let made = db.exec(c, "create table if not exists t (id integer, name text, score real)", []);
print(made);
db.exec(c, "delete from t", []);
let empty = db.query(c, "select id from t", []);
print(len(empty));
let one = db.exec(c, "insert into t (id, name, score) values (?, ?, ?)", [1, "one", 1.5]);
print(one);
let two = db.exec(c, "insert into t (id, name, score) values (?, ?, ?)", [2, "two", null]);
print(two);
let rows = db.query(c, "select id, name, score from t order by id", []);
print(len(rows));
let first = at(rows, 0);
print(get(first, "id"));
print(get(first, "name"));
print(get(first, "score"));
let second = at(rows, 1);
print(get(second, "score"));
print(type_of(get(second, "score")));
print(is_null(get(second, "score")));
print(is_null(get(first, "score")));
print(is_null(hex.decode("zz")));
print(hex.decode("zz"));
print(type_of(hex.decode("zz")));
let nulls = db.query(c, "select id from t where score is null", []);
print(len(nulls));
let began = db.begin(c);
print(is_null(began));
print(began);
let three = db.exec(c, "insert into t (id, name, score) values (?, ?, ?)", [3, "three", 3.5]);
print(three);
db.rollback(c);
let after = db.query(c, "select id from t", []);
print(len(after));
db.close(c);
print("done");
"#;

fn db_src(path: &str) -> &'static str {
    Box::leak(
        format!(
            "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  db: [\"{path}\"]\n---\n```exec\n{body}\n```\n",
            body = DB_BODY.replace("{db}", path)
        )
        .into_boxed_str(),
    )
}

fn interp_out(src: &'static str) -> String {
    let (p, d) = midad_core::analyze(src);
    assert!(d.iter().all(|x| x.is_warning()), "{d:?}");
    let p = p.expect("program");
    let mut rt = midad_core::runtime::Runtime::new(&p).expect("runtime");
    rt.capture = Some(String::new());
    rt.vm_disabled = false;
    rt.run_main().expect("interpreter run");
    rt.capture.clone().unwrap_or_default()
}

fn run_c_src(src: &'static str) -> Option<String> {
    if !cc_available() {
        eprintln!("skipping: no C compiler on PATH");
        return None;
    }
    let program = analyze(src);
    let out = unique_dir("c-db").join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    midad_native::c_backend::build_program_c(&program, &out_s).expect("build via C");
    let run = Command::new(&out).output().expect("run built program");
    assert!(run.status.success(), "program exited {:?}", run.status);
    Some(String::from_utf8_lossy(&run.stdout).to_string())
}

#[test]
fn db_matches_the_interpreter_in_a_c_binary() {
    let dir = unique_dir("db");
    let path = dir.join("t.db");
    let path = path.to_str().expect("utf-8 path");
    let src = db_src(path);
    let want = interp_out(src);
    let Some(got) = run_c_src(src) else { return };
    assert_eq!(got, want, "C output differs from the interpreter");
    assert!(want.contains("done"), "output: {want}");
}

/// A native build has no permission table of its own, so a `db` grant that
/// covers more than one exact file cannot be enforced there. It refuses instead
/// of compiling unbounded access.
#[test]
fn native_build_refuses_a_wildcard_db_grant() {
    let src = "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  db: [\"*\"]\n---\n```fn\nfunction open_it(p: string): int {\n  return db.open(p);\n}\n```\n```exec\nprint(\"x\");\n```\n";
    let program = analyze(Box::leak(src.to_string().into_boxed_str()));
    let out = unique_dir("db-wild").join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    let err = midad_native::c_backend::build_program_c(&program, &out_s).expect_err("must refuse");
    let msg = err.to_string();
    assert!(msg.contains("db"), "message: {msg}");
}

#[cfg(unix)]
#[test]
fn a_symlink_at_a_granted_path_is_refused() {
    // A grant names a path, and the interpreter holds a call to the file that
    // path names right now. A compiled binary that only compared the string
    // would follow a symlink planted at the granted path and read whatever it
    // points at, so the runtime check has to look at the path, not the string.
    if !cc_available() {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    let dir = unique_dir("c-symlink");
    std::fs::create_dir_all(dir.join("data")).expect("data dir");
    std::fs::write(dir.join("data/ok.txt"), "real contents\n").expect("write the real file");
    let granted = dir.join("data/ok.txt");
    let g = granted.to_str().expect("utf-8 path");
    // A native build refuses a relative grant, because it cannot anchor one to
    // the program's directory the way the interpreter does, so this program
    // names the absolute path the interpreter would have resolved it to.
    let src = format!("---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  fs_read: [\"{g}\"]\n---\n```exec\nprint(unwrap_or(read_file(\"{g}\"), \"none\"));\n```\n");
    let program = analyze(Box::leak(src.into_boxed_str()));
    let out = dir.join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    midad_native::c_backend::build_program_c(&program, &out_s).expect("build via C");

    let run = Command::new(&out).current_dir(&dir).output().expect("run built program");
    assert!(run.status.success(), "the granted file must read: {:?}", run.status);
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "real contents");

    std::fs::remove_file(dir.join("data/ok.txt")).expect("remove the real file");
    std::os::unix::fs::symlink("/etc/passwd", dir.join("data/ok.txt")).expect("plant the symlink");
    let run = Command::new(&out).current_dir(&dir).output().expect("run built program");
    assert_eq!(run.status.code(), Some(1), "a symlink at the granted path must be refused");
    let err = String::from_utf8_lossy(&run.stderr).to_string();
    assert!(
        err.contains(&format!("`read_file` on \"{g}\" denied: missing `fs_read` permission")),
        "refusal did not name the missing permission: {err}"
    );
}

/// A grant whose parent directory is a symlink reads the same file, because the
/// grant and the call resolve to the same path.
///
/// macOS made this visible: `std::env::temp_dir()` is under `/var/folders/...`
/// and `/var` is a symlink to `/private/var`, so a native build denied every
/// read of a file under the temporary directory while the interpreter read it
/// (ci's test-macos job, native_handlers.rs:292). The shape is the same here: a
/// directory reached through a link, granted by the path through the link.
#[cfg(unix)]
#[test]
fn a_grant_under_a_symlinked_parent_reads() {
    if !cc_available() {
        eprintln!("skipping: no C compiler on PATH");
        return;
    }
    let dir = unique_dir("c-linkparent");
    std::fs::create_dir_all(dir.join("real/data")).expect("real dir");
    std::fs::write(dir.join("real/data/ok.txt"), "through the link\n").expect("write the file");
    std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).expect("plant the link");

    let granted = dir.join("link/data/ok.txt");
    let g = granted.to_str().expect("utf-8 path");
    let src = format!("---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  fs_read: [\"{g}\"]\n---\n```exec\nprint(unwrap_or(read_file(\"{g}\"), \"none\"));\n```\n");
    let program = analyze(Box::leak(src.into_boxed_str()));
    let out = dir.join("prog");
    let out_s = out.to_str().expect("utf-8 path").to_string();
    midad_native::c_backend::build_program_c(&program, &out_s).expect("build via C");

    let run = Command::new(&out).current_dir(&dir).output().expect("run built program");
    let err = String::from_utf8_lossy(&run.stderr).to_string();
    assert!(run.status.success(), "a granted read through a symlinked parent must work: {err}");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "through the link");
}

/// A list has no printer on this path. The refusal has to come from the
/// backend by name: the arm that emitted `mx_print_val` on a `MxList *` wrote C
/// that `cc` rejected, so the build died inside the C compiler and read as a
/// broken backend instead of a shape outside the subset. Cranelift refuses the
/// same program with these words, and the two paths should say the same thing.
#[test]
fn print_of_a_list_is_refused_by_name() {
    let program = analyze(src_of("```exec\nlet xs = [1, 2];\nprint(xs);\n```\n"));
    let out = unique_dir("c-list-print").join("prog");
    let err = midad_native::c_backend::build_program_c(&program, out.to_str().expect("utf-8 path"))
        .expect_err("print of a list must be refused");
    let msg = err.to_string();
    assert!(msg.contains("print of this type is not in the native subset yet"), "got: {msg}");
}

/// A map value is copied on put and on del, so the map the program passed keeps
/// what it had. The C runtime grew the map in place before this, so the same
/// program answered differently here and in the interpreter.
#[test]
fn put_and_del_copy_the_map_on_the_c_path() {
    let Some(out) = run_c("```exec\nlet m = {\"a\": 1};\nlet n = put(m, \"b\", 2);\nprint(str(len(m)) + \" \" + str(len(n)));\nlet gone = del(n, \"a\");\nprint(str(len(n)) + \" \" + str(len(gone)));\n```\n") else { return };
    assert_eq!(out.trim(), "1 2\n2 1");
}

/// The copy rule holds on the C path for every shape: the map a program still
/// holds is left as it was by `put`, whether it is passed to a function, taken
/// out of a list, or the answer of a previous put. The C runtime copies on every
/// put and del, so `m = put(m, ...)` copies there too and stays quadratic in a
/// loop: that is the documented asymmetry with the interpreter, which changes the
/// map in place only in the assignment shape.
#[test]
fn the_copy_rule_holds_on_the_c_path() {
    let body = "```fn\nfunction bump(m: map): map {\n  return put(m, \"from_function\", true);\n}\n```\n```exec\nlet m = {\"a\": 1};\nlet n = put(m, \"b\", 2);\nprint(str(len(m)) + \" \" + str(len(n)));\nlet after = bump(m);\nprint(str(len(m)) + \" \" + str(len(after)));\nlet box = [m];\nlet through = put(at(box, 0), \"c\", 3);\nprint(str(len(at(box, 0))) + \" \" + str(len(through)));\nm = put(m, \"d\", 4);\nprint(str(len(m)));\n```\n";
    let Some(out) = run_c(body) else { return };
    assert_eq!(out.trim(), "1 2\n1 2\n1 2\n2");
}
