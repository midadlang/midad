#![allow(clippy::expect_used)]
//! The interpreter defines the language. Every program here runs on it, then as
//! a Cranelift binary and as a C binary, and all three must print the same
//! text, or all three must refuse (non-zero exit, nothing on stdout).
//!
//! A diff harness over arithmetic found, in one pass: Cranelift wrapped on
//! integer overflow where the others refused, the C backend compared strings
//! the wrong way round and printed floats with 17 digits, and the bytecode VM
//! could not negate a float. Each of those had a test on one path only.

use midad_core::runtime::Runtime;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static SEQ: AtomicUsize = AtomicUsize::new(0);

fn archive_ready() -> bool {
    if std::env::var("MIDAD_RT_A").is_ok() {
        return true;
    }
    // A build with CARGO_TARGET_DIR set puts the archive somewhere else, and a
    // stale archive left in the default `target/` links every compiled program
    // against an old runtime: a cap that exists in the source then does not
    // exist in the binary, and the test fails for a reason that is not the
    // code. Follow the target directory the build actually used.
    let target = match std::env::var("CARGO_TARGET_DIR") {
        Ok(dir) => PathBuf::from(dir),
        Err(_) => std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
    };
    let a = target.join("release/libmidad_rt.a");
    if !a.exists() {
        return false;
    }
    std::env::set_var("MIDAD_RT_A", &a);
    true
}

fn cc_ready() -> bool {
    Command::new("cc").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn tmp(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("midad-fp-{}-{}-{}", std::process::id(), tag, n));
    std::fs::create_dir_all(&d).expect("temp dir");
    d
}

/// `Ok(stdout)` when the program ran, `Err(message)` when it refused.
fn interp(src: &'static str) -> Result<String, String> {
    let (p, d) = midad_core::analyze(src);
    assert!(d.iter().all(|x| x.is_warning()), "{d:?}");
    let p = p.expect("program");
    let mut rt = Runtime::new(&p).expect("runtime");
    rt.capture = Some(String::new());
    rt.vm_disabled = false;
    match rt.run_main() {
        Ok(()) => Ok(rt.capture.clone().unwrap_or_default()),
        Err(e) => Err(e.message.to_string()),
    }
}

/// A native refusal is exactly one scheme: exit status 1 and a single stderr
/// line `midad runtime error: <message>`; the message is what the interpreter says.
fn run_bin(path: &std::path::Path) -> Result<String, String> {
    let o = Command::new(path).output().expect("run built program");
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).to_string())
    } else {
        assert!(o.stdout.is_empty(), "a refusal must not print a partial answer first: {:?}", String::from_utf8_lossy(&o.stdout));
        assert_eq!(o.status.code(), Some(1), "a refusal exits with status 1 ({}, {:?})", path.display(), o.status);
        let err = String::from_utf8_lossy(&o.stderr).to_string();
        let msg = err.trim_end().strip_prefix("midad runtime error: ").unwrap_or_else(|| panic!("refusal text must start with `midad runtime error: `, got {err:?}"));
        assert!(!msg.contains('\n'), "one line: {err:?}");
        Err(msg.to_string())
    }
}

/// An `extern "C"` declaration is a symbol the build links in: the interpreter
/// finds it in the process image and the C backend calls it directly, so both
/// must print the same bytes. Cranelift has no call path for a linked symbol,
/// which is why this comparison allows it to refuse.
#[test]
fn an_extern_declaration_agrees_on_the_interpreter_and_c() {
    // `labs` is `long(long)` in the C library, the same width a midad `number`
    // crosses as, so the emitted prototype agrees with the linked one.
    let text = "---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  ffi: [\"labs\"]\n---\n```fn\nextern \"C\" fn labs(n: number): number;\n```\n```exec\nprint(str(labs(-7)));\nprint(str(labs(9)));\n```\n";
    agree_source("extern", text.to_string(), true);
}

/// The refusal has to say which declaration and which backend to use, or a user
/// is left with a native build that quietly cannot call their function.
#[test]
fn cranelift_refuses_an_extern_by_name() {
    let src: &'static str = Box::leak(
        "---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  ffi: [\"labs\"]\n---\n```fn\nextern \"C\" fn labs(n: number): number;\n```\n```exec\nprint(str(labs(-7)));\n```\n"
            .to_string()
            .into_boxed_str(),
    );
    let (p, d) = midad_core::analyze(src);
    assert!(d.iter().all(|x| x.is_warning()), "{d:?}");
    let p = p.expect("program");
    let out = tmp("extern-refuse").join("prog");
    match midad_native::build_program_executable(&p, out.to_str().expect("utf-8")) {
        Err(midad_native::NativeError::Unsupported(msg)) => {
            assert!(msg.contains("--backend c"), "the refusal must point at the backend that can call it: {msg}");
            assert!(msg.contains("labs"), "the refusal must name the declaration: {msg}");
        }
        other => panic!("expected a refusal by name, got {other:?}"),
    }
}

fn agree(label: &str, body: &str) {
    agree_inner(label, body, false);
}

/// Like `agree`, but a backend may say at build time that it does not support
/// the program (`Unsupported`). That is a refusal, not a wrong answer. A build that
/// fails any other way (for example the C compiler rejecting generated code) is a bug.
fn agree_where_supported(label: &str, body: &str) {
    agree_inner(label, body, true);
}

fn agree_inner(label: &str, body: &str, allow_unsupported: bool) {
    let text = format!("---\nmidad: \"0.1\"\nmodule: t\n---\n```exec\n{body}\n```\n");
    agree_source(label, text, allow_unsupported);
}

/// The same comparison, for a program that is more than an `exec` block: a
/// template and the code that renders it.
fn agree_source(label: &str, text: String, allow_unsupported: bool) {
    let src: &'static str = Box::leak(text.into_boxed_str());
    let want = interp(src);
    let (p, d) = midad_core::analyze(src);
    assert!(d.iter().all(|x| x.is_warning()), "{label}: {d:?}");
    let p = p.expect("program");
    if cc_ready() {
        let out = tmp("c").join("prog");
        match midad_native::c_backend::build_program_c(&p, out.to_str().expect("utf-8")) {
            Ok(_) => assert_eq!(run_bin(&out), want, "{label}: C backend disagrees with the interpreter"),
            Err(midad_native::NativeError::Unsupported(_)) if allow_unsupported => {}
            Err(e) => panic!("{label}: c build: {e:?}"),
        }
    }
    if archive_ready() {
        let out = tmp("cl").join("prog");
        match midad_native::build_program_executable(&p, out.to_str().expect("utf-8")) {
            Ok(_) => assert_eq!(run_bin(&out), want, "{label}: Cranelift backend disagrees with the interpreter"),
            Err(midad_native::NativeError::Unsupported(_)) if allow_unsupported => {}
            Err(e) => panic!("{label}: cranelift build: {e:?}"),
        }
    }
}


/// A template that loops and branches renders the same bytes on the interpreter
/// and on the C backend, which emits the template's instruction list. Cranelift
/// still refuses such a template by name, which `agree_where_supported` allows:
/// a refusal is not a wrong answer.
#[test]
fn a_template_that_loops_and_branches_agrees() {
    let src = "---\nmidad: \"0.1\"\nmodule: t\n---\n```html:list\nul\n  for x in items\n    li {{ x }}\n  if show\n    p on\n  else\n    p off\n```\n```exec\nlet items = [\"a\", \"b<\"];\nlet show = true;\nprint(html(\"list\"));\nlet none: list = [];\nshow = false;\nitems = none;\nprint(html(\"list\"));\n```\n";
    agree_source("html-control-flow", src.to_string(), true);
}


/// The same template control flow on all three paths, with no refusal allowed:
/// a loop with a nested `if`/`else`, and a second template whose loop runs over
/// an empty list (the path that skips the body entirely).
#[test]
fn template_control_flow_agrees_on_every_path() {
    let src = "---\nmidad: \"0.1\"\nmodule: t\n---\n```html:list\nul\n  for x in items\n    li {{ x }}\n  if show\n    p on\n  else\n    p off\n```\n```html:empty\nul\n  for x in none\n    li {{ x }}\n  p end\n```\n```exec\nlet items = [\"a\", \"b<\"];\nlet show = true;\nlet none: list = [];\nprint(html(\"list\"));\nprint(html(\"empty\"));\n```\n";
    agree_source("html-control-flow-all-paths", src.to_string(), false);
}

/// Nested loops, a loop over numbers, a raw hole inside a loop, and a loop
/// inside an `if` branch, all byte-identical on the interpreter, the C backend
/// and Cranelift.
#[test]
fn nested_template_loops_agree_on_every_path() {
    let src = "---\nmidad: \"0.1\"\nmodule: t\n---\n```html:deep\ntable\n  for r in rows\n    tr\n      td {{ r }}\n      for n in ns\n        td {{ n }}\n```\n```html:raw\ndiv\n  for h in holes\n    b {{! h }}\n```\n```html:branched\nsection\n  if on\n    for x in items\n      em {{ x }}\n  p after\n```\n```exec\nlet rows = [\"ab\", \"cd\"];\nlet ns = [1, 2, 3];\nlet holes = [\"<i>x</i>\"];\nlet items = [\"q\"];\nlet on = true;\nprint(html(\"deep\"));\nprint(html(\"raw\"));\nprint(html(\"branched\"));\non = false;\nprint(html(\"branched\"));\n```\n";
    agree_source("html-nested-loops-all-paths", src.to_string(), false);
}

/// A string literal written in a template hole. The C backend registered a
/// template's literal text but not the literals inside its expressions, so this
/// failed to build there with "string literal missing from the table".
#[test]
fn a_template_hole_with_a_string_literal_agrees() {
    let src = "---\nmidad: \"0.1\"\nmodule: t\n---\n```html:lit\np {{ \"hi\" }}\n  for x in items\n    i {{ x == \"a\" }}\n```\n```exec\nlet items = [\"a\", \"b\"];\nprint(html(\"lit\"));\n```\n";
    agree_source("html-hole-string-literal", src.to_string(), false);
}

/// An element read with `at` on the left of `+` (issue #132). The C backend
/// reported the expression as a dynamic `MxVal` while its lowering had already
/// turned it into a `MxStr *`, so the generated C passed an `MxStr *` to
/// `mx_rv` and did not compile. The element's type is the other side's.
#[test]
fn a_list_element_on_the_left_of_a_plus_agrees() {
    agree(
        "at-plus",
        "let xs = [\"a\", \"b\"];\n\
         print(at(xs, 0) + \"v\");\n\
         print(\"v=\" + at(xs, 1));\n\
         let ns = [1, 2];\n\
         print(str(at(ns, 0) + 1));\n\
         print(str(at(ns, 1) * 3));\n\
         let m = {\"k\": \"z\"};\n\
         print(unwrap_or(get(m, \"k\"), \"none\") + \"!\");",
    );
}

const MIN: &str = "let x = 0 - 9223372036854775807 - 1;";

#[test]
fn real_division_and_float_text() {
    agree("div", "print(str(1 / 3));\nprint(str(7 / 2));\nprint(str(0.1 + 0.2));\nprint(str(100.0));\nprint(str(0.000015));\nprint(str(123456789.125));\nprint(str(-3.9));");
}

#[test]
fn floor_division_and_remainder_signs() {
    agree("idiv", "print(str(idiv(7, 2)));\nprint(str(idiv(-7, 2)));\nprint(str(idiv(7, -2)));\nprint(str(idiv(-7, -2)));\nprint(str(-7 % 3));\nprint(str(7 % -3));");
}

#[test]
fn negating_a_float() {
    agree("neg", "let x = 3.9;\nprint(str(-x));\nprint(str(2.0 * -1.5));\nprint(str(-3));");
}

#[test]
fn strings_compare_in_byte_order() {
    agree("strcmp", "let a = \"a\";\nlet b = \"b\";\nprint(str(a < b));\nprint(str(b < a));\nprint(str(a <= a));\nprint(str(\"abc\" < \"abd\"));\nprint(str(\"b\" > \"a\"));\nprint(str(\"ab\" < \"abc\"));\nprint(str(\"abc\" >= \"abc\"));");
}

#[test]
fn a_map_of_strings_agrees_on_every_path() {
    // get answers an option, including for a key that is not there; put and del
    // answer a new map and leave the one they were given alone.
    agree(
        "map-of-strings",
        "let m = {\"a\": \"one\", \"b\": \"two\"};\n\
         print(unwrap_or(get(m, \"a\"), \"none\"));\n\
         print(unwrap_or(get(m, \"zz\"), \"none\"));\n\
         print(str(has(m, \"b\")));\n\
         print(str(len(m)));\n\
         print(join(keys(m), \",\"));\n\
         let m2 = put(m, \"c\", \"three\");\n\
         print(str(len(m2)));\n\
         print(unwrap_or(get(m2, \"c\"), \"none\"));\n\
         print(str(len(m)));\n\
         let m3 = del(m, \"a\");\n\
         print(str(len(m3)));\n\
         print(str(has(m, \"a\")));",
    );
}

#[test]
fn integer_overflow_is_refused_everywhere() {
    agree("add", "let x = 9223372036854775807;\nlet y = x + 1;\nprint(str(y));");
    agree("mul", "let x = 4611686018427387904;\nprint(str(x * 2));");
    agree("sub", &format!("{MIN}\nprint(str(x - 1));"));
    agree("neg", &format!("{MIN}\nprint(str(0 - x));"));
    agree("unary", &format!("{MIN}\nprint(str(-x));"));
    agree("idiv", &format!("{MIN}\nprint(str(idiv(x, -1)));"));
    agree("rem", &format!("{MIN}\nprint(str(x % -1));"));
}

#[test]
fn the_edges_that_do_not_overflow_still_compute() {
    agree("edges", &format!("{MIN}\nprint(str(x));\nprint(str(x + 1));\nprint(str(9223372036854775807 - 1));\nprint(str(3037000499 * 3037000499));\nprint(str(x * 1));\nprint(str(x * 0));"));
}

#[test]
fn division_by_zero_is_refused_everywhere() {
    agree("div0", "print(str(1 / 0));");
    agree("idiv0", "print(str(idiv(1, 0)));");
    agree("rem0", "print(str(1 % 0));");
}

#[test]
fn runtime_refusals_use_one_scheme_and_the_same_message() {
    agree("int-text", "print(str(int(\"abc\")));");
    agree("int-range", "print(str(int(9007199254740993.0 * 100000.0)));");
}

/// A write into a directory that does not exist is refused for that reason, and
/// the message names the directory instead of a `fs_write` grant that is
/// already in the frontmatter. The grant is a directory grant, which is the
/// only shape the interpreter refuses this way, and a compiled program now says
/// the same sentence and exits the same way: the native runtime resolves the
/// grant and asks the same question the interpreter asks before it names the
/// directory (`check::missing_parent`).
#[test]
fn a_write_into_a_missing_directory_names_the_directory_everywhere() {
    let dir = format!("midad-no-such-dir-{}", std::process::id());
    let text = format!(
        "---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  fs_write: [\"./{dir}/\"]\n---\n\n```exec\nprint(is_ok(write_file(\"./{dir}/x.txt\", \"hi\")));\n```\n"
    );
    let src: &'static str = Box::leak(text.clone().into_boxed_str());
    let err = interp(src).expect_err("a write into a missing directory must be refused");
    assert!(err.contains(&format!("the directory \"./{dir}\" does not exist")), "{err}");
    assert!(!err.contains("missing `fs_write` permission"), "{err}");
    // The same sentence, and the same exit, on both compiled paths.
    agree_source("missing-dir-dir-grant", text, false);
}

/// A refusal must not say whether a path the program was not granted exists:
/// the same program, run once with the target there and once without, prints
/// the same refusal on every path.
#[test]
fn a_refusal_does_not_say_whether_an_ungranted_path_exists() {
    let name = format!("midad-oracle-{}.txt", std::process::id());
    // The target is computed, so the checker cannot decide it statically and
    // the runtime is what refuses: that is the state whose text must not depend
    // on whether the file is there.
    let text = format!(
        "---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  fs_write: [\"data/\"]\n---\n\n```exec\nlet p = \"midad-oracle-\" + \"{}\" + \".txt\";\nprint(is_ok(write_file(p, \"hi\")));\n```\n",
        std::process::id()
    );
    let src: &'static str = Box::leak(text.clone().into_boxed_str());
    let at = std::path::Path::new(&name);
    std::fs::write(at, b"there").expect("write the target");
    let there = interp(src);
    std::fs::remove_file(at).expect("remove the target");
    let gone = interp(src);
    assert_eq!(there, gone, "the refusal changed when the target appeared or vanished");
    assert!(there.is_err(), "an ungranted write must refuse: {there:?}");
    // And the compiled paths agree with it in both states.
    std::fs::write(at, b"there").expect("write the target");
    agree_source("oracle-there", text.clone(), false);
    std::fs::remove_file(at).expect("remove the target");
    agree_source("oracle-gone", text, false);
}

#[test]
fn lists_agree() {
    agree_where_supported("push-len", "let xs = [];\npush(xs, 3);\npush(xs, 1);\npush(xs, 2);\nprint(str(len(xs)));\nprint(str(int(at(xs, 0)) + int(at(xs, 2))));");
    agree_where_supported("for-sum", "let xs = [10, 20, 30];\nlet t = 0;\nfor n in xs {\n  t = t + int(n);\n}\nprint(str(t));");
    agree_where_supported("split-join", "let parts = split(\"a,b,,c\", \",\");\nprint(str(len(parts)));\nprint(join(parts, \"-\"));");
    agree_where_supported("chars", "let cs = chars(\"héy\");\nprint(str(len(cs)));\nprint(join(cs, \"|\"));");
    agree_where_supported("empty", "let xs = [];\nprint(str(len(xs)));\nprint(join(xs, \",\"));");
    agree_where_supported("string-list", "let w = [\"b\", \"a\"];\nprint(str(at(w, 1)) + str(at(w, 0)));");
}

#[test]
fn maps_agree() {
    agree_where_supported("put-get", "let m = {};\nm = put(m, \"a\", 1);\nm = put(m, \"b\", 2);\nm = put(m, \"a\", 5);\nprint(str(len(m)));\nprint(str(int(unwrap_or(get(m, \"a\"), 0))));\nprint(str(int(unwrap_or(get(m, \"z\"), 7))));");
    agree_where_supported("keys-sorted", "let m = {\"zebra\": 1, \"alpha\": 2, \"mike\": 3, \"al\": 4, \"Zed\": 5};\nprint(join(keys(m), \",\"));");
    agree_where_supported("string-cap", "let s = \"xxxxxxxxxxxxxxxx\";\nlet i = 0;\nwhile i < 40 {\n  s = s + s;\n  i = i + 1;\n}\nprint(str(len(s)));");
    agree_where_supported("list-cap", "let xs = [];\nlet i = 0;\nwhile i < 5000000 {\n  push(xs, i);\n  i = i + 1;\n}\nprint(str(len(xs)));");
    agree_where_supported("has-keys", "let m = {\"x\": 1, \"y\": 2};\nprint(str(has(m, \"x\")));\nprint(str(has(m, \"q\")));\nprint(join(keys(m), \",\"));");
}

#[test]
fn options_and_results_agree() {
    agree_where_supported("opt", "let o = Some(4);\nlet n = None;\nprint(str(is_some(o)));\nprint(str(is_none(n)));\nprint(str(int(unwrap_or(o, 0))));\nprint(str(int(unwrap_or(n, 9))));");
    agree_where_supported("res", "let r = Ok(5);\nlet e = Err(\"bad\");\nprint(str(is_ok(r)));\nprint(str(is_err(e)));\nprint(str(int(unwrap_or(r, 0))));\nprint(str(int(unwrap_or(e, 8))));");
    agree_where_supported("res-str", "let e = Err(\"bad\");\nprint(unwrap_or(e, \"fallback\"));\nlet r = Ok(\"fine\");\nprint(unwrap_or(r, \"fallback\"));");
}

/// The parser joins the lines of a statement while a bracket is open, and a
/// one-line `if`/`else` is one statement. Neither is a backend feature, but a
/// program written that way still has to run the same on all three paths.
#[test]
fn statements_written_across_lines_agree() {
    agree(
        "list-across-lines",
        "let xs = [\n  1,\n  2,\n  3,\n];\nprint(str(len(xs)));\nprint(str(int(at(xs, 2))));",
    );
    // `len()` on a map is one of the shapes Cranelift does not build yet, so
    // this row asks only that every path that builds it agrees.
    agree_where_supported(
        "map-across-lines",
        "let m = {\n  \"a\": 1,\n  \"b\": 2,\n};\nprint(str(len(m)));\nprint(str(int(unwrap_or(get(m, \"b\"), 0))));",
    );
    agree(
        "call-across-lines",
        "let xs = [1, 2];\nprint(str(\n  int(at(xs, 0))\n  +\n  int(at(xs, 1)),\n));",
    );
    agree("if-else-one-line", "let n = 2;\nif (n > 1) { print(\"big\"); } else { print(\"small\"); }");
    agree(
        "else-if-one-line",
        "let n = 2;\nif (n > 2) { print(\"big\"); } else if (n == 2) { print(\"two\"); } else { print(\"small\"); }",
    );
}

/// C leaves the order of binary operands and of call arguments to the compiler,
/// and gcc evaluates them right to left. The interpreter goes left to right, so
/// a call that writes `state` between two reads of it computed a different value
/// on the C path, and two calls printed their lines in the other order. The C
/// backend pins such an operand into a statement expression now, which is the
/// one place in C where the written order is the order that runs.
#[test]
fn operands_and_arguments_evaluate_left_to_right() {
    let src = r#"---
midad: "0.1"
module: t
---
```state
cur: string = "start";
```
```fn
function swap_state(): string {
  let old = cur;
  cur = cur + "+";
  return old;
}

function reads_and_writes(): string {
  return cur + swap_state() + cur;
}

function one(): string {
  print("one");
  return "1";
}

function two(): string {
  print("two");
  return "2";
}
```
```exec
print(reads_and_writes());
print(one() + two());
print(cur);
```
"#;
    // Cranelift may refuse a `state` block by name; the C path must agree.
    agree_source("left-to-right", src.to_string(), true);
}

/// `push(xs, x)` answers a new list, so a bare statement throws the answer away
/// and the interpreter leaves `xs` alone. The C runtime grows the list in place,
/// so the C backend refuses that statement instead of disagreeing. `put` is the
/// same shape. A refusal is allowed here; a different answer is not.
#[test]
fn a_push_or_put_as_a_statement_refuses_rather_than_mutating() {
    agree_where_supported(
        "push-statement",
        "let xs = [1];\npush(xs, 2);\nprint(str(len(xs)));",
    );
    // A bare `put` statement is E0261 at check time now that `put` answers a
    // new map, so the checker stops it before any backend sees it: there is no
    // path that runs it, which is a stronger guarantee than three paths
    // agreeing on a runtime refusal.
    let src: &'static str = "---\nmidad: \"0.1\"\nmodule: t\n---\n```exec\nlet m = {\"a\": \"1\"};\nput(m, \"b\", \"2\");\nprint(str(len(keys(m))));\n```\n";
    let (_prog, d) = midad_core::analyze(src);
    assert!(
        d.iter().any(|x| x.code == "E0261" && !x.is_warning()),
        "expected E0261 as an error, got {d:?}"
    );
}


/// SHA-256, HMAC-SHA-256 and hex against their published vectors (FIPS 180-4,
/// RFC 4231), pinned as literal bytes so that two implementations agreeing on a
/// wrong answer cannot pass. Cranelift carries none of these builtins yet, so a
/// refusal there is allowed and is not a wrong answer.
#[test]
fn crypto_builtins_match_published_vectors() {
    let src: &'static str = "---\nmidad: \"0.1\"\nmodule: t\n---\n```exec\n\
print(crypto.sha256(\"abc\"));\n\
print(crypto.sha256(\"\"));\n\
print(crypto.sha256(\"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq\"));\n\
print(crypto.hmac_sha256(\"Jefe\", \"what do ya want for nothing?\"));\n\
print(hex.encode(\"hi\"));\n\
print(unwrap_or(hex.decode(\"6869\"), \"none\"));\n\
print(str(is_none(hex.decode(\"ff\"))));\n\
print(str(is_none(hex.decode(\"abc\"))));\n\
print(hex.encode(\"é\"));\n\
print(str(len(random.hex(16))));\n\
```\n";
    let want = String::from("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n\
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n\
248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1\n\
5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843\n\
6869\nhi\ntrue\ntrue\nc3a9\n32\n");
    assert_eq!(interp(src), Ok(want.to_string()), "interpreter");
    let (p, d) = midad_core::analyze(src);
    assert!(d.iter().all(|x| x.is_warning()), "{d:?}");
    let p = p.expect("program");
    if cc_ready() {
        let out = tmp("crypto").join("prog");
        midad_native::c_backend::build_program_c(&p, out.to_str().expect("utf-8")).expect("c build");
        assert_eq!(run_bin(&out), Ok(want.clone()), "C backend");
    }
    if archive_ready() {
        let out = tmp("crypto-cl").join("prog");
        match midad_native::build_program_executable(&p, out.to_str().expect("utf-8")) {
            Ok(_) => assert_eq!(run_bin(&out), Ok(want), "Cranelift backend"),
            Err(midad_native::NativeError::Unsupported(_)) => {}
            Err(e) => panic!("cranelift build: {e:?}"),
        }
    }
}

/// `ends_with` and `lines`: a byte suffix test, and the other half of `split`
/// with the `\r` of a CRLF file already off. Both are checked on all three
/// paths, because a string builtin that answers one way in the interpreter and
/// another in a compiled build is worse than no builtin at all.
#[test]
fn ends_with_and_lines_agree_on_every_path() {
    agree(
        "ends_with",
        "print(str(ends_with(\"a.md\", \".md\")));\nprint(str(ends_with(\"a.md\", \".txt\")));\nprint(str(ends_with(\"ab\", \"abc\")));\nprint(str(ends_with(\"\", \"\")));\nprint(str(ends_with(\"\", \"a\")));",
    );
    agree(
        "lines",
        "print(join(lines(\"one\\ntwo\\nthree\\n\"), \"|\"));\nprint(str(len(lines(\"\"))));\nprint(str(len(lines(\"\\n\"))));\nprint(str(len(lines(\"a\"))));\nprint(join(lines(\"a\\n\\nb\"), \"|\"));",
    );
}

/// `url_encode` and `url_decode`: percent-encoding for a query string, and the
/// inverse that reads `+` as a space. The vectors cover the unreserved set, the
/// three bytes that mean something in a query, a multi-byte character, the empty
/// string, and `%2B` (an encoded plus, which must not come back as a space).
#[test]
fn url_encode_and_decode_agree_on_every_path() {
    agree(
        "url_encode",
        "print(url_encode(\"a b&c=d/\u{e9}\"));\nprint(url_encode(\"AZaz09-_.~\"));\nprint(\"[\" + url_encode(\"\") + \"]\");\nprint(url_encode(\"?a=1&b=2\"));",
    );
    agree(
        "url_decode",
        "print(\"[\" + url_decode(\"a+b%20c\") + \"]\");\nprint(\"[\" + url_decode(\"%2B%20\") + \"]\");\nprint(url_decode(\"a%20b%26c%3Dd%2F%C3%A9\"));\nprint(\"[\" + url_decode(\"\") + \"]\");",
    );
}

/// The number helpers. `abs` keeps the type it was given, `min`/`max` answer
/// the smaller or larger of two of one type, and the three rounding calls
/// answer a whole number, so each of those has to agree with the interpreter
/// rather than with whatever the C compiler's cast does.
#[test]
fn number_helpers_agree_on_every_path() {
    agree(
        "abs",
        "print(str(abs(-5)));\nprint(str(abs(5)));\nprint(str(abs(0)));\nprint(str(abs(-2.5)));\nprint(str(abs(2.5)));",
    );
    agree(
        "min/max",
        "print(str(min(3, 7)) + \",\" + str(max(3, 7)));\nprint(str(min(-1, -9)) + \",\" + str(max(-1, -9)));\nprint(str(min(2.5, 1.5)) + \",\" + str(max(2.5, 1.5)));\nprint(str(min(1, 1)) + \",\" + str(max(1, 1)));",
    );
    agree(
        "round",
        "print(str(round(2.5)));\nprint(str(round(-2.5)));\nprint(str(round(2.4)));\nprint(str(round(-2.4)));\nprint(str(round(0.5)));\nprint(str(round(-0.5)));\nprint(str(round(7)));",
    );
    agree(
        "floor/ceil",
        "print(str(floor(2.7)) + \",\" + str(ceil(2.1)));\nprint(str(floor(-2.1)) + \",\" + str(ceil(-2.7)));\nprint(str(floor(2.0)) + \",\" + str(ceil(-2.0)));\nprint(str(floor(7)) + \",\" + str(ceil(7)));",
    );
}

/// The string helpers the Cranelift backend emits calls for: a prefix test, a
/// substring test, trim, the two case mappings (Unicode, not ASCII), replace,
/// substr counted in characters, and chars as a list of one-character strings.
/// Every vector here is pinned: the interpreter's answer is the expected one.
///
/// The C backend refuses `starts_with`, `substr`, `upper` and `lower` by name
/// today (`trim`, `contains`, `replace` and `chars` it builds), so this uses
/// `agree_where_supported`: a refusal is not a wrong answer, and the C side of
/// that gap is its own work item.
#[test]
fn string_helpers_agree_on_every_path() {
    agree_where_supported(
        "starts_with",
        "print(str(starts_with(\"hello\", \"he\")));\nprint(str(starts_with(\"hello\", \"lo\")));\nprint(str(starts_with(\"\", \"\")));",
    );
    agree_where_supported(
        "contains",
        "print(str(contains(\"hello\", \"ell\")));\nprint(str(contains(\"hello\", \"\")));\nprint(str(contains(\"\", \"x\")));",
    );
    agree_where_supported(
        "trim",
        "print(trim(\"  hi there  \") + \"|\");\nprint(trim(\"   \") + \"|\");\nprint(trim(\"x\") + \"|\");",
    );
    agree_where_supported(
        "case",
        "print(upper(\"Ünïcode ok\"));\nprint(lower(\"Ünïcode OK\"));\nprint(upper(\"ß\"));\nprint(lower(\"İ\"));",
    );
    agree_where_supported(
        "replace",
        "print(replace(\"a-b-c\", \"-\", \"+\"));\nprint(replace(\"aaa\", \"aa\", \"b\"));\nprint(replace(\"x\", \"x\", \"\") + \"|\");",
    );
    agree_where_supported(
        "substr",
        "print(substr(\"héllo\", 1, 3));\nprint(substr(\"abc\", 1, 99));\nprint(substr(\"abc\", 5, 2) + \"|\");\nprint(substr(\"\", 0, 0) + \"|\");",
    );
    agree_where_supported(
        "chars",
        "print(join(chars(\"héllo\"), \".\"));\nprint(str(len(chars(\"\"))));\nprint(join(chars(\"a\"), \",\"));",
    );
}

/// A compiled binary refuses a URL whose host is a private address, whatever the
/// program was granted: the native runtime carries no permission table, so it
/// cannot tell a host the program named from one it did not, and refusing every
/// non-public address is the only answer that cannot be widened. The
/// interpreter still allows a private host the grant names, which is the
/// documented difference between the two paths.
#[test]
fn a_compiled_binary_refuses_a_private_address() {
    let src: &'static str = Box::leak(
        "---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  net: [\"http://127.0.0.1:1\"]\n---\n```exec\nprint(unwrap_or(http_get(\"http://127.0.0.1:1/x\"), \"NONE\"));\n```\n"
            .to_string()
            .into_boxed_str(),
    );
    let (p, d) = midad_core::analyze(src);
    assert!(d.iter().all(|x| x.is_warning()), "{d:?}");
    let p = p.expect("program");
    if !(archive_ready() && cc_ready()) {
        return;
    }
    // The C backend does not emit `http_get` at all; the Cranelift build is the
    // one that runs the native fetch, so that is the path this pins.
    let out = tmp("netguard").join("prog");
    match midad_native::build_program_executable(&p, out.to_str().expect("utf-8")) {
        Ok(_) => {
            let e = run_bin(&out).expect_err("a private address must be refused");
            assert!(e.contains("not a public address"), "{e}");
        }
        Err(midad_native::NativeError::Unsupported(_)) => {}
        Err(e) => panic!("cranelift build: {e:?}"),
    }
}

/// `crypto.sha256` on every path, held to the published vectors. Cranelift used
/// to refuse it by name while the interpreter and the C backend answered, so a
/// refusal here fails the test rather than counting as allowed.
#[test]
fn crypto_sha256_agrees_on_every_path() {
    let src: &'static str = "---\nmidad: \"0.1\"\nmodule: t\n---\n```exec\n\
print(crypto.sha256(\"abc\"));\n\
print(crypto.sha256(\"\"));\n\
print(crypto.sha256(\"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq\"));\n\
print(crypto.sha256(\"é\"));\n\
```\n";
    let want = String::from("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n\
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n\
248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1\n\
4a99557e4033c3539de2eb65472017cad5f9557f7a0625a09f1c3f6e2ba69c4c\n");
    assert_eq!(interp(src), Ok(want.clone()), "interpreter");
    let (p, d) = midad_core::analyze(src);
    assert!(d.iter().all(|x| x.is_warning()), "{d:?}");
    let p = p.expect("program");
    if cc_ready() {
        let out = tmp("sha256-c").join("prog");
        midad_native::c_backend::build_program_c(&p, out.to_str().expect("utf-8"))
            .expect("c build");
        assert_eq!(run_bin(&out), Ok(want.clone()), "C backend");
    }
    if archive_ready() {
        let out = tmp("sha256-cl").join("prog");
        match midad_native::build_program_executable(&p, out.to_str().expect("utf-8")) {
            Ok(_) => assert_eq!(run_bin(&out), Ok(want.clone()), "Cranelift backend"),
            Err(e) => panic!("cranelift must build crypto.sha256: {e:?}"),
        }
    }
}

/// `crypto.hmac_sha256` on every path, held to RFC 4231's second vector.
/// Cranelift used to refuse it by name while the interpreter and the C backend
/// answered, so a refusal here fails the test rather than counting as allowed.
#[test]
fn crypto_hmac_sha256_agrees_on_every_path() {
    let src: &'static str = "---\nmidad: \"0.1\"\nmodule: t\n---\n```exec\n\
print(crypto.hmac_sha256(\"Jefe\", \"what do ya want for nothing?\"));\n\
```\n";
    let want = String::from(
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843\n",
    );
    assert_eq!(interp(src), Ok(want.clone()), "interpreter");
    let (p, d) = midad_core::analyze(src);
    assert!(d.iter().all(|x| x.is_warning()), "{d:?}");
    let p = p.expect("program");
    if cc_ready() {
        let out = tmp("hmac-c").join("prog");
        midad_native::c_backend::build_program_c(&p, out.to_str().expect("utf-8"))
            .expect("c build");
        assert_eq!(run_bin(&out), Ok(want.clone()), "C backend");
    }
    if archive_ready() {
        let out = tmp("hmac-cl").join("prog");
        match midad_native::build_program_executable(&p, out.to_str().expect("utf-8")) {
            Ok(_) => assert_eq!(run_bin(&out), Ok(want.clone()), "Cranelift backend"),
            Err(e) => panic!("cranelift must build crypto.hmac_sha256: {e:?}"),
        }
    }
}

/// `del` on every path. Cranelift used to refuse it by name while the
/// interpreter and the C backend answered, so a refusal here fails the test.
/// The program never reads the map it deleted from, so it does not depend on
/// whether a backend copies the map or works in place.
#[test]
fn del_agrees_on_every_path() {
    let src: &'static str = "---\nmidad: \"0.1\"\nmodule: t\n---\n```exec\n\
let m = {\"a\": 1, \"b\": 2, \"c\": 3};\n\
let n = del(m, \"b\");\n\
print(join(keys(n), \",\"));\n\
print(str(has(n, \"b\")));\n\
print(str(len(keys(del(n, \"zz\")))));\n\
```\n";
    let want = String::from("a,c\nfalse\n2\n");
    assert_eq!(interp(src), Ok(want.clone()), "interpreter");
    let (p, d) = midad_core::analyze(src);
    assert!(d.iter().all(|x| x.is_warning()), "{d:?}");
    let p = p.expect("program");
    if cc_ready() {
        let out = tmp("del-c").join("prog");
        midad_native::c_backend::build_program_c(&p, out.to_str().expect("utf-8"))
            .expect("c build");
        assert_eq!(run_bin(&out), Ok(want.clone()), "C backend");
    }
    if archive_ready() {
        let out = tmp("del-cl").join("prog");
        match midad_native::build_program_executable(&p, out.to_str().expect("utf-8")) {
            Ok(_) => assert_eq!(run_bin(&out), Ok(want.clone()), "Cranelift backend"),
            Err(e) => panic!("cranelift must build del: {e:?}"),
        }
    }
}

/// `Err(...)` where nothing names the Ok payload type, which is what a reader
/// writes when the value only ever goes to `is_err`. The interpreter is the
/// spec here; Cranelift used to refuse the whole program, and a refusal now
/// fails this test rather than counting as allowed.
#[test]
fn a_context_free_err_agrees_on_every_path() {
    let src: &'static str = "---\nmidad: \"0.1\"\nmodule: t\n---\n```exec\n\
print(str(is_err(Err(\"boom\"))));\n\
print(str(is_err(Err(\"\"))));\n\
print(str(is_err(Ok(\"fine\"))));\n\
```\n";
    let want = String::from("true\ntrue\nfalse\n");
    assert_eq!(interp(src), Ok(want.clone()), "interpreter");
    let (p, d) = midad_core::analyze(src);
    assert!(d.iter().all(|x| x.is_warning()), "{d:?}");
    let p = p.expect("program");
    if cc_ready() {
        let out = tmp("err-c").join("prog");
        midad_native::c_backend::build_program_c(&p, out.to_str().expect("utf-8"))
            .expect("c build");
        assert_eq!(run_bin(&out), Ok(want.clone()), "C backend");
    }
    if archive_ready() {
        let out = tmp("err-cl").join("prog");
        match midad_native::build_program_executable(&p, out.to_str().expect("utf-8")) {
            Ok(_) => assert_eq!(run_bin(&out), Ok(want.clone()), "Cranelift backend"),
            Err(e) => panic!("cranelift must build a context-free Err: {e:?}"),
        }
    }
}

#[test]
fn json_stringify_of_scalars_agrees_on_every_path() {
    // The interpreter is the reference, and its `json.stringify` is
    // `Value::write_json`, which goes through serde_json. Two things that are
    // easy to get wrong on the native paths: a whole float keeps its `.0`, and a
    // string is quoted with serde's escape table while non-ASCII passes raw.
    agree(
        "json-scalars",
        "print(json.stringify(7));\nprint(json.stringify(-2));\nprint(json.stringify(1.5));\nprint(json.stringify(2.0));\nprint(json.stringify(true));\nprint(json.stringify(false));\nprint(json.stringify(\"a\\\"b\"));\nprint(json.stringify(\"line\\nnext\\ttab\"));\nprint(json.stringify(\"مداد\"));\nprint(json.stringify(0.1 + 0.2));",
    );
}

#[test]
fn json_stringify_of_containers_agrees_on_every_path() {
    // The interpreter's writer is serde_json, and for a container it says: no
    // space after a separator, map keys sorted by bytes, a whole float keeps
    // its `.0`, and every element written exactly as a bare value is. The C
    // backend walks the tagged value and can nest; the typed path writes the
    // container it was told the type of.
    agree(
        "json-containers",
        "let xs = [1, 2, 3];\nprint(json.stringify(xs));\nlet fs = [1.5, 2.0];\nprint(json.stringify(fs));\nlet ss = [\"a\", \"b\\\"c\"];\nprint(json.stringify(ss));\nlet m = {\"b\": 2, \"a\": 1};\nprint(json.stringify(m));\nlet t = {\"x\": \"y\"};\nprint(json.stringify(t));",
    );
}

#[test]
fn json_stringify_of_the_shapes_only_c_can_hold_agrees() {
    // The C values carry their tag, so the C writer nests and unwraps an option
    // or a result. The typed Cranelift path has no tag to read: it refuses
    // those by name, which `agree_where_supported` allows because a refusal is
    // not a wrong answer.
    agree_where_supported(
        "json-tagged",
        "let xs = [[1], [2]];\nprint(json.stringify(xs));\nprint(json.stringify(Some(3)));\nprint(json.stringify(None));\nprint(json.stringify(Ok(1)));\nprint(json.stringify(Err(\"bad\")));",
    );
}

#[test]
fn json_stringify_of_an_option_or_a_result_agrees_on_every_path() {
    // The interpreter writes an option or a result as its payload, `null` for
    // None: `Some(3)` is `3`, `None` is `null`, `Ok(1)` is `1`, `Err("bad")` is
    // `"bad"`. The typed path reads the sentinel or the result tag in the
    // runtime, so both halves are the interpreter's own text.
    agree(
        "json-option-result",
        "let a = Some(3);\nprint(json.stringify(a));\nlet b: option = None;\nprint(json.stringify(b));\nlet c = Some(\"x\");\nprint(json.stringify(c));\nlet d = Some(1.5);\nprint(json.stringify(d));\nlet e = Ok(1);\nprint(json.stringify(e));\nlet f = Err(\"bad\");\nprint(json.stringify(f));",
    );
}

#[test]
fn interpolation_of_a_hole_agrees_on_every_path() {
    // `{x}` is a concatenation and `str(x)` after parsing, so every path that
    // already adds strings gets it: there is nothing new to lower.
    agree(
        "interpolation-hole",
        "let x = 7;\nprint(\"value {x} end\");\nprint(\"{{x}}\");\nlet doc = \"{{\\\"port\\\": 8080}}\";\nprint(doc);",
    );
}

#[test]
fn interpolation_with_a_decimal_count_agrees_on_every_path() {
    // `float.fixed` is the one builtin behind format control. Every path now
    // prints the same string: the interpreter and the C backend round the same
    // way, and the Cranelift path calls the Rust formatting code itself.
    agree(
        "interpolation-fixed",
        "let p = 12.345;\nprint(\"price {p:.2f} end\");\nlet n = 7;\nprint(\"count {n:.2f}\");\nlet neg = -2.005;\nprint(\"neg {neg:.2f}\");\nlet whole = 3.0;\nprint(\"whole {whole:.0f}\");",
    );
}

#[test]
fn at_or_answers_the_same_default_on_every_path() {
    agree(
        "at-or",
        "let xs = [\"a\", \"b\"];\nprint(at_or(xs, 0, \"none\"));\nprint(at_or(xs, 9, \"none\"));\nprint(str(at_or([1, 2], 5, 0)));\nprint(str(at_or([1.5], 3, 0.5)));",
    );
}
/// A database program on all three paths. The frontmatter grants one database
/// file, and every path runs on its own copy of it: the first run would
/// otherwise leave rows the second one reads. `$DB` in the body is that path as
/// a string literal.
fn agree_db(label: &str, body: &str) {
    let build_src = |tag: &str| -> &'static str {
        let dir = tmp(tag);
        let db = dir.join("app.db");
        let text = format!(
            "---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  db: [\"{}\"]\n---\n```exec\n{}\n```\n",
            db.display(),
            body.replace("$DB", &format!("\"{}\"", db.display()))
        );
        Box::leak(text.into_boxed_str())
    };
    let want = interp(build_src("db-interp"));
    let (p, d) = midad_core::analyze(build_src("db-analyze"));
    assert!(d.iter().all(|x| x.is_warning()), "{label}: {d:?}");
    let p = p.expect("program");
    if cc_ready() {
        let out = tmp("db-c").join("prog");
        midad_native::c_backend::build_program_c(&p, out.to_str().expect("utf-8"))
            .expect("c build");
        assert_eq!(run_bin(&out), want, "{label}: C backend disagrees with the interpreter");
    }
    if archive_ready() {
        let out = tmp("db-cl").join("prog");
        match midad_native::build_program_executable(&p, out.to_str().expect("utf-8")) {
            Ok(_) => assert_eq!(
                run_bin(&out),
                want,
                "{label}: Cranelift backend disagrees with the interpreter"
            ),
            Err(e) => panic!("{label}: cranelift must build this database program: {e:?}"),
        }
    }
}

/// A transaction that rolls back leaves nothing, and one that commits stays.
/// The check is `db.exec`'s change count, because a typed native build has no
/// `db.query` to read the rows back with: deleting the row that was rolled back
/// changes 0 rows, and deleting the one that was committed changes 1.
#[test]
fn a_transaction_agrees_on_every_path() {
    agree_db(
        "db-transaction",
        "let conn = db.open($DB);\n\
         db.exec(conn, \"create table if not exists t (id integer primary key, v text)\", []);\n\
         db.begin(conn);\n\
         let rolled = db.exec(conn, \"insert into t (v) values (?)\", [\"rolled\"]);\n\
         db.rollback(conn);\n\
         db.begin(conn);\n\
         let kept = db.exec(conn, \"insert into t (v) values (?)\", [\"kept\"]);\n\
         db.commit(conn);\n\
         let gone = db.exec(conn, \"delete from t where v = ?\", [\"rolled\"]);\n\
         let stays = db.exec(conn, \"delete from t where v = ?\", [\"kept\"]);\n\
         db.close(conn);\n\
         print(str(rolled));\nprint(str(kept));\nprint(str(gone));\nprint(str(stays));",
    );
}

/// Parameters of every type in one statement, which is what an insert into a
/// real table looks like. A native list holds one element type, so a written-out
/// parameter list lowers to an array of tagged entries instead: each value binds
/// as what it is, the way the interpreter binds it.
#[test]
fn database_parameters_of_each_type_agree() {
    agree_db(
        "db-params",
        "let conn = db.open($DB);\n\
         db.exec(conn, \"create table if not exists p (i integer, f real, s text, b boolean)\", []);\n\
         let n = db.exec(conn, \"insert into p (i, f, s, b) values (?, ?, ?, ?)\", [7, 1.5, \"x\", true]);\n\
         print(str(n));\n\
         let m = db.exec(conn, \"delete from p where s = ? and i = ?\", [\"x\", 7]);\n\
         print(str(m));\n\
         let none = db.exec(conn, \"delete from p where s = ?\", [\"missing\"]);\n\
         print(str(none));\n\
         db.close(conn);\n",
    );
}

/// A second `begin` and a `commit` with none open are SQLite's errors, passed
/// on under the call's own name: the refusal text is the interpreter's on every
/// path, and a refusal is a single line on stderr with status 1.
#[test]
fn a_misused_transaction_refuses_the_same_way_on_every_path() {
    agree_db(
        "db-misuse",
        "let conn = db.open($DB);\n\
         db.begin(conn);\n\
         db.begin(conn);\n\
         db.close(conn);\n",
    );
}

/// `db.query` answers a list of maps whose values are typed per column and per
/// row, and the native subset has no dynamic value to put them in, so a
/// Cranelift build refuses it by name instead of answering something the
/// interpreter would not have answered.
#[test]
fn cranelift_refuses_db_query_by_name() {
    if !archive_ready() {
        return;
    }
    let dir = tmp("db-query");
    let db = dir.join("app.db");
    let src: &'static str = Box::leak(
        format!(
            "---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  db: [\"{}\"]\n---\n```exec\nlet conn = db.open(\"{}\");\nlet rows = db.query(conn, \"select 1\", []);\nprint(str(len(rows)));\n```\n",
            db.display(),
            db.display()
        )
        .into_boxed_str(),
    );
    let (p, d) = midad_core::analyze(src);
    assert!(d.iter().all(|x| x.is_warning()), "{d:?}");
    let p = p.expect("program");
    let out = dir.join("prog");
    match midad_native::build_program_executable(&p, out.to_str().expect("utf-8")) {
        Err(midad_native::NativeError::Unsupported(m)) => {
            assert!(m.contains("db.query"), "the refusal must name the builtin: {m}");
        }
        other => panic!("cranelift must refuse db.query by name, got {other:?}"),
    }
}
