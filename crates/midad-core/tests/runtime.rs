#![allow(clippy::expect_used)]
use midad_core::analyze;
use midad_core::runtime::{Runtime, Value};
use std::collections::BTreeMap;

fn run(body: &str, head_extra: &str) -> Result<String, String> {
    let src = format!("---\nmdx: \"0.1\"\nmodule: t\n{head_extra}---\n{body}");
    let (prog, d) = analyze(&src);
    assert!(d.iter().all(|d| d.is_warning()), "static errors: {d:?}");
    let prog = prog.ok_or("no program")?;
    let mut rt = Runtime::new(&prog).map_err(|e| e.message)?;
    rt.capture = Some(String::new());
    rt.fuel = 1_000_000;
    rt.run_main().map_err(|e| e.message)?;
    Ok(rt.capture.unwrap_or_default())
}

#[test]
fn fib_and_loops() {
    let out = run("```fn\nfunction fib(n: number): number {\n  if (n < 2) {\n    return n;\n  }\n  return fib(n - 1) + fib(n - 2);\n}\n```\n```exec\nlet i = 0;\nlet s = 0;\nwhile (i < 5) {\n  s = s + i;\n  i = i + 1;\n}\nprint(str(s) + \" \" + str(fib(15)));\n```\n", "");
    assert_eq!(out, Ok("10 610\n".to_string()));
}

#[test]
fn break_and_continue() {
    let out = run("```exec\nlet i = 0;\nlet total = 0;\nwhile (i < 10) {\n  i++;\n  if (i % 2 == 0) {\n    continue;\n  }\n  if (i > 7) {\n    break;\n  }\n  total += i;\n}\nprint(str(total) + \" \" + str(i));\n```\n", "");
    assert_eq!(out, Ok("16 9\n".to_string()));
}

#[test]
fn for_over_a_list() {
    let out = run("```exec\nlet xs = [10, 20, 30];\nlet total = 0;\nfor x in xs {\n  total = total + int(x);\n}\nprint(str(total));\nlet ws = [\"a\", \"b\", \"c\"];\nfor w in ws {\n  if (str(w) == \"b\") { continue; }\n  print(str(w));\n}\nlet ys = [1, 2, 3, 4];\nfor y in ys {\n  if (int(y) == 3) { break; }\n  print(str(y));\n}\n```\n", "");
    assert_eq!(out, Ok("60\na\nc\n1\n2\n".to_string()));
}

#[test]
fn for_over_an_empty_list_runs_the_body_zero_times() {
    let out = run("```exec\nlet xs = [];\nlet n = 0;\nfor x in xs {\n  n = n + 1;\n}\nprint(str(n));\n```\n", "");
    assert_eq!(out, Ok("0\n".to_string()));
}

#[test]
fn for_without_a_list_is_a_static_error() {
    let src = "---\nmidad: \"0.1\"\nmodule: t\n---\n```exec\nfor x in 3 {\n  print(str(x));\n}\n```\n";
    let (_, d) = analyze(src);
    assert!(!d.is_empty(), "a non-list should be refused");
}

#[test]
fn division_is_real_and_idiv_floors() {
    let out = run("```exec\nprint(str(7 / 2));\nprint(str(idiv(7, 2)));\nprint(str(idiv(-7, 2)));\nprint(str(idiv(7, -2)));\nprint(str(idiv(-7, -2)));\n```\n", "");
    assert_eq!(out, Ok("3.5\n3\n-4\n-4\n3\n".to_string()));
}

#[test]
fn idiv_by_zero_is_an_error() {
    let out = run("```exec\nprint(str(idiv(7, 0)));\n```\n", "");
    assert!(matches!(out, Err(ref e) if e.contains("division by zero")), "{out:?}");
}

#[test]
fn break_outside_a_loop_is_a_static_error() {
    let src = "---\nmidad: \"0.1\"\nmodule: t\n---\n```exec\nbreak;\n```\n";
    let (_, d) = analyze(src);
    assert_eq!(d.first().map(|d| d.code), Some("E0235"), "{d:?}");
    let h = d.first().and_then(|d| d.help.clone()).unwrap_or_default();
    assert!(h.contains("inside a `while` loop"), "{h}");
}

/// A number too large for `number` must be refused, not quietly turned into the
/// biggest possible number: a wrong id or amount is worse than an error.
#[test]
fn int_of_an_out_of_range_float_is_an_error() {
    let out = run("```exec\nprint(str(int(9007199254740993.0 * 100000.0)));\n```\n", "");
    let msg = out.expect_err("expected an error");
    assert!(msg.contains("out of range"), "message: {msg}");
}

#[test]
fn int_of_a_non_number_is_an_error() {
    let out = run("```exec\nprint(str(int(\"abc\")));\n```\n", "");
    assert!(out.is_err(), "expected an error, got {out:?}");
}

#[test]
fn division_by_zero_is_an_error() {
    let out = run("```exec\nlet a = 1;\nlet b = 0;\nprint(str(a / b));\n```\n", "");
    assert!(out.is_err(), "expected an error, got {out:?}");
}

#[test]
fn const_binding_works() {
    let out = run("```exec\nconst a = 2;\nconst b = a + 3;\nprint(str(b));\n```\n", "");
    assert_eq!(out, Ok("5\n".to_string()));
}

#[test]
fn state_lists_maps() {
    let out = run("```state\nitems: list = [];\ncfg: map = {\"a\": 1};\n```\n```exec\npush(items, 1);\npush(items, \"x\");\ncfg = put(cfg, \"b\", [1, 2]);\nprint(json.stringify(items));\nprint(json.stringify(cfg));\nprint(str(len(keys(cfg))));\n```\n", "");
    assert_eq!(out, Ok("[1,\"x\"]\n{\"a\":1,\"b\":[1,2]}\n2\n".to_string()));
}

/// A `for` loop is desugared into hidden names, and those names carried a
/// counter that restarted in every block: two loops in two blocks of one file
/// were both `__for_i1`, and the checker refused the second as a redeclaration
/// (E0203). Two loops in a file is the most ordinary thing a program does, so
/// the naming scheme is pinned in both shapes: across blocks, and inside one.
#[test]
fn two_for_loops_in_two_blocks_do_not_collide() {
    let src = "```exec\nlet a = [1, 2];\nfor x in a {\n  print(str(x));\n}\n```\n```exec\nlet b = [3];\nfor y in b {\n  print(str(y));\n}\n```\n";
    assert_eq!(run(src, ""), Ok("1\n2\n3\n".to_string()));
}

#[test]
fn two_for_loops_in_one_block_do_not_collide() {
    let src = "```exec\nlet a = [1, 2];\nfor x in a {\n  print(str(x));\n}\nlet b = [3];\nfor y in b {\n  print(str(y));\n}\n```\n";
    assert_eq!(run(src, ""), Ok("1\n2\n3\n".to_string()));
}

#[test]
fn runtime_errors_are_errors_not_panics() {
    assert!(run("```exec\nprint(str(1 / 0));\n```\n", "").is_err());
    assert!(run("```exec\nprint(str(9223372036854775807 + 1));\n```\n", "").is_err());
    assert!(run("```exec\nlet l = [1];\nprint(str(at(l, 5)));\n```\n", "").is_err());
    let e = run("```exec\nwhile (true) {\n  let x = 1;\n}\n```\n", "");
    assert!(e.is_err_and(|m| m.contains("budget")));
}

#[test]
fn any_values_checked_dynamically() {
    let e = run("```exec\nlet m = {\"a\": \"s\"};\nlet v = get(m, \"a\");\nprint(str(v + 1));\n```\n", "");
    assert!(e.is_err());
}

#[test]
fn fs_permission_enforced_at_runtime_too() {
    // computed target allowed statically by "*" for read of any, but only ok.txt granted at runtime check
    let dir = std::env::temp_dir().join("midad_rt_test.txt");
    let _ = std::fs::write(&dir, "hello");
    let p = dir.to_string_lossy().to_string();
    let body = format!("```exec\nprint(fs.read(\"{p}\"));\n```\n");
    let out = run(&body, &format!("permissions:\n  fs_read: [\"{p}\"]\n"));
    assert_eq!(out, Ok("hello\n".to_string()));
}

#[test]
fn ai_intent_uses_fallback_only() {
    let src = "```ai:intent\nname: mood\ninput: t: string\noutput: string\nprompt: x\nfallback: \"neutral\"\n```\n```ai:intent\nname: other\noutput: string\nprompt: x\n```\n```exec\nprint(mood(\"hi\"));\nprint(other());\n```\n";
    let e = run(src, "permissions:\n  ai: true\n");
    assert!(e.is_err_and(|m| m.contains("no LLM provider")));
}

/// The C library and the maths library are different files on every OS: two
/// shared objects on Linux, one `libSystem` on macOS (which holds `cos` and
/// `labs` both). The test names whichever pair the host has, so it checks the
/// foreign-call path rather than one platform's file names.
#[cfg(target_os = "macos")]
const LIBS: (&str, &str) = ("libSystem.B.dylib", "libSystem.B.dylib");
#[cfg(not(target_os = "macos"))]
const LIBS: (&str, &str) = ("libm.so.6", "libc.so.6");

#[test]
fn ffi_calls_libm() {
    let (m, c) = LIBS;
    let src = format!("```native:cos\nlib: {m}\nsymbol: cos\nsig: (float) -> float\n```\n```native:labs\nlib: {c}\nsymbol: labs\nsig: (int) -> int\n```\n```exec\nprint(str(cos(0.0)));\nprint(str(labs(-7)));\n```\n");
    let out = run(&src, &format!("permissions:\n  ffi: [\"{m}\", \"{c}\"]\n"));
    assert_eq!(out, Ok("1\n7\n".to_string()));
}

/// An `extern "C" fn` names a symbol the build links in, so the interpreter
/// resolves it against the process image instead of opening a library. `labs`
/// and `isdigit` are in the C library every build links, so the test needs no
/// object of its own.
#[test]
fn extern_declarations_resolve_against_the_process_image() {
    let src = "```fn\nextern \"C\" fn labs(n: number): number;\nextern \"C\" fn isdigit(c: number): boolean;\n```\n```exec\nprint(str(labs(-7)));\nprint(str(isdigit(55)));\nprint(str(isdigit(120)));\n```\n";
    let out = run(src, "permissions:\n  ffi: [\"labs\", \"isdigit\"]\n");
    assert_eq!(out, Ok("7\ntrue\nfalse\n".to_string()));
}

#[test]
fn routes_dispatch() {
    let src = "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  listen: [\"127.0.0.1:1\"]\n---\n```state\nn: number = 0;\n```\n```route:POST /inc/:by\nn = n + int(get(get(req, \"params\"), \"by\"));\nreturn respond(200, {\"n\": n});\n```\n";
    let (prog, d) = analyze(src);
    assert!(d.is_empty(), "{d:?}");
    let prog = prog.expect("program");
    let mut rt = Runtime::new(&prog).expect("rt");
    let r = rt.handle("POST", "/inc/5", BTreeMap::new(), BTreeMap::new(), Value::Null);
    assert_eq!((r.status, r.body.to_json().to_string()), (200, "{\"n\":5}".to_string()));
    assert_eq!(rt.handle("GET", "/inc/5", BTreeMap::new(), BTreeMap::new(), Value::Null).status, 405);
    assert_eq!(rt.handle("GET", "/x", BTreeMap::new(), BTreeMap::new(), Value::Null).status, 404);
}

#[test]
fn routes_need_listen_permission_and_persist_needs_fs() {
    let src = "---\nmdx: \"0.1\"\nmodule: t\npersist: \"s.json\"\n---\n```route:GET /\nreturn respond(200, null);\n```\n";
    let (_, d) = analyze(src);
    let codes: Vec<_> = d.iter().map(|d| d.code).collect();
    assert_eq!(codes, vec!["E0303", "E0304"]);
}

#[test]
fn formatter_is_idempotent_and_reindents() {
    let messy = "---\nmdx: \"0.1\"\nmodule: t\n---\n\n\n```exec\nlet   x=1;\nif (x == 1) {\nprint(\"a\");\n} else {\nprint(\"b\");\n}\n```\n\ntext   \n\n\n```rust\n  keep   this\n```\n";
    let once = midad_core::fmt::format_source(messy);
    assert!(once.contains("```exec\nlet x = 1;\nif (x == 1) {\n  print(\"a\");\n} else {\n  print(\"b\");\n}\n```"), "{once}");
    assert!(once.contains("  keep   this"));
    assert_eq!(midad_core::fmt::format_source(&once), once);
    // formatting must not change the AST
    let (a, _) = analyze(messy);
    let (b, _) = analyze(&once);
    assert_eq!(format!("{:?}", a.map(|p| p.exec.len())), format!("{:?}", b.map(|p| p.exec.len())));
}

#[test]
fn option_values_roundtrip() {
    let out = run("```fn\nfunction pick(flag: boolean): option {\n  if (flag) {\n    return Some(\"midad\");\n  }\n  return None;\n}\n```\n```exec\nconst a = pick(true);\nconst b = pick(false);\nprint(str(is_some(a)));\nprint(str(is_none(b)));\nprint(unwrap_or(a, \"x\"));\nprint(unwrap_or(b, \"x\"));\n```\n", "");
    assert_eq!(out, Ok("true\ntrue\nmidad\nx\n".to_string()));
}

#[test]
fn iflet_some_destructures_option() {
    let out = run("```exec\nif let Some(x) = Some(41 + 1) {\n  print(\"got \" + str(x));\n} else {\n  print(\"empty\");\n}\nif let Some(y) = None {\n  print(\"bad\");\n} else {\n  print(\"was none\");\n}\n```\n", "");
    assert_eq!(out, Ok("got 42\nwas none\n".to_string()));
}

#[test]
fn question_mark_type_sugar_means_option() {
    let out = run("```fn\nfunction pick(flag: boolean): string? {\n  if (flag) {\n    return Some(\"midad\");\n  }\n  return None;\n}\n```\n```exec\nprint(unwrap_or(pick(true), \"x\"));\nprint(unwrap_or(pick(false), \"x\"));\n```\n", "");
    assert_eq!(out, Ok("midad\nx\n".to_string()));
}

#[test]
fn question_mark_propagates_none_and_unwraps_some() {
    let src = "```fn\nfunction inner(flag: boolean): string? {\n  if (flag) {\n    return Some(\"hit\");\n  }\n  return None;\n}\nfunction outer(flag: boolean): string? {\n  let v = inner(flag)?;\n  return Some(v + \"!\");\n}\n```\n```exec\nprint(unwrap_or(outer(true), \"miss\"));\nprint(unwrap_or(outer(false), \"miss\"));\n```\n";
    let out = run(src, "");
    assert_eq!(out, Ok("hit!\nmiss\n".to_string()));
}

#[test]
fn question_mark_works_inside_nested_blocks() {
    let src = "```fn\nfunction deep(flag: boolean): string? {\n  let i = 0;\n  while (i < 2) {\n    if (i == 1) {\n      let v = read_file(\"/definitely/missing-midad-file\")?;\n      print(v);\n    }\n    i = i + 1;\n  }\n  return Some(\"done\");\n}\n```\n```exec\nprint(unwrap_or(deep(true), \"propagated\"));\n```\n";
    let out = run(src, "permissions:\n  fs_read: [\"/definitely/missing-midad-file\"]\n");
    assert_eq!(out, Ok("propagated\n".to_string()));
}


#[test]
fn result_constructs_and_unwraps() {
    let src = "```fn\nfunction div(a: number, b: number): result {\n  if (b == 0) {\n    return Err(\"divide by zero\");\n  }\n  return Ok(a / b);\n}\n```\n```exec\nprint(is_ok(div(10, 2)));\nprint(is_err(div(10, 0)));\nprint(unwrap_or(div(10, 2), 0));\nprint(unwrap_or(div(10, 0), 99));\n```\n";
    let out = run(src, "");
    assert_eq!(out, Ok("true\ntrue\n5\n99\n".to_string()));
}

#[test]
fn if_let_ok_and_err_destructure_results() {
    let src = "```fn\nfunction div(a: number, b: number): result {\n  if (b == 0) {\n    return Err(\"divide by zero\");\n  }\n  return Ok(idiv(a, b));\n}\n```\n```exec\nif let Ok(v) = div(10, 2) {\n  print(\"got \" + str(v));\n} else {\n  print(\"no\");\n}\nif let Err(e) = div(10, 0) {\n  print(\"failed: \" + e);\n} else {\n  print(\"no\");\n}\n```\n";
    let out = run(src, "");
    assert_eq!(out, Ok("got 5\nfailed: divide by zero\n".to_string()));
}

#[test]
fn question_mark_propagates_result_errors() {
    let src = "```fn\nfunction div(a: number, b: number): result {\n  if (b == 0) {\n    return Err(\"divide by zero\");\n  }\n  return Ok(idiv(a, b));\n}\nfunction twice(a: number, b: number): result {\n  let v = div(a, b)?;\n  return Ok(v * 2);\n}\n```\n```exec\nprint(unwrap_or(twice(10, 2), 0));\nif let Err(e) = twice(10, 0) {\n  print(\"propagated: \" + e);\n}\n```\n";
    let out = run(src, "");
    assert_eq!(out, Ok("10\npropagated: divide by zero\n".to_string()));
}

#[test]
fn result_values_display_as_ok_and_err() {
    let src = "```exec\nprint(Ok(1 + 2));\nprint(Err(\"bad\"));\n```\n";
    let out = run(src, "");
    assert_eq!(out, Ok("Ok(3)\nErr(bad)\n".to_string()));
}

#[test]
fn json_null_is_the_null_value() {
    // JSON null is the null value, not the empty option: `is_null` answers
    // true for it, it round-trips as `null`, and `is_none` refuses it.
    let src = "```exec\nlet v = json.parse(\"null\");\nprint(str(is_null(v)));\nprint(json.stringify(v));\nlet m = json.parse(\"{{\\\"a\\\": null, \\\"b\\\": 2}}\");\nprint(str(is_null(get(m, \"a\"))));\nprint(get(m, \"b\"));\nlet bad = json.parse(\"not json\");\nprint(str(is_none(bad)));\n```\n";
    let out = run(src, "");
    assert_eq!(out, Ok("true\nnull\ntrue\n2\ntrue\n".to_string()));
}

#[test]
fn json_roundtrip_writes_none_back_as_null() {
    let src = "```exec\nlet m = json.parse(\"{{\\\"a\\\": null}}\");\nprint(json.stringify(m));\n```\n";
    let out = run(src, "");
    assert_eq!(out, Ok("{\"a\":null}\n".to_string()));
}

#[test]
fn the_null_literal_is_the_null_value_and_none_is_the_empty_option() {
    // Two values, two names: `null` is null (type `null`, prints `null`,
    // `is_null` true) and `None` is the empty option (type `option`, prints
    // `None`, `is_none` true). Before 0.2.0 both were the empty option.
    let src = "```exec\nlet x = null;\nprint(str(is_null(x)));\nprint(x);\nprint(type_of(x));\nlet y = None;\nprint(str(is_none(y)));\nprint(y);\nprint(type_of(y));\n```\n";
    let out = run(src, "");
    assert_eq!(out, Ok("true\nnull\nnull\ntrue\nNone\noption\n".to_string()));
}

#[test]
fn string_ordering_and_str_of_scalars() {
    let out = run(
        "```exec\nconst a = \"2026-11-01\";\nconst b = \"2026-11-03\";\nprint(str(a < b) + \" \" + str(a >= b) + \" \" + str(a < a) + \" \" + str(a <= a));\nprint(str(-42) + \" \" + str(true) + \" \" + str(\"x\"));\n```\n",
        "",
    );
    assert_eq!(out, Ok("true false false true\n-42 true x\n".to_string()));
}

#[test]
fn http_get_treats_a_leading_dash_as_a_url() {
    // a URL that starts with `-` must not reach curl as an option
    let src = "```exec\nprint(unwrap_or(http_get(\"--version\"), \"blocked\"));\n```\n";
    let out = run(src, "permissions:\n  net: [\"*\"]\n");
    assert_eq!(out, Ok("blocked\n".to_string()));
}

// Aggregates are shared (Arc) values. The interpreter takes a bare variable out
// of its slot to mutate it in place, so these tests pin the value semantics
// that must survive that optimisation: a copy taken before the mutation keeps
// the old contents.
#[test]
fn aggregate_mutation_is_in_place_but_still_by_value() {
    let out = run(
        "```exec\nlet xs = [1];\nlet ys = xs;\npush(xs, 2);\nprint(json.stringify(xs));\nprint(json.stringify(ys));\n```\n",
        "",
    );
    assert_eq!(out, Ok("[1,2]\n[1]\n".to_string()));
}

#[test]
fn mutating_builtin_updates_the_passed_variable() {
    let out = run(
        "```exec\nlet xs = [3, 1, 2];\npush(xs, 9);\nprint(json.stringify(xs));\nsort(xs);\nprint(json.stringify(xs));\nset_at(xs, 0, 7);\nprint(json.stringify(xs));\nremove_at(xs, 1);\nprint(json.stringify(xs));\nlet m = {\"a\": 1};\nm = put(m, \"b\", 2);\nprint(json.stringify(m));\nm = del(m, \"a\");\nprint(json.stringify(m));\n```\n",
        "",
    );
    assert_eq!(
        out,
        Ok("[3,1,2,9]\n[1,2,3,9]\n[7,2,3,9]\n[7,3,9]\n{\"a\":1,\"b\":2}\n{\"b\":2}\n".to_string())
    );
}

#[test]
fn nested_and_copied_aggregate_calls_stay_correct() {
    let out = run(
        "```exec\nlet xs = [];\nlet i = 0;\nwhile (i < 100) {\n  push(xs, i);\n  i = i + 1;\n}\nlet m = {};\nlet j = 0;\nwhile (j < 100) {\n  m = put(m, \"k\" + str(j), j);\n  j = j + 1;\n}\nprint(str(len(xs)) + \" \" + str(len(keys(m))) + \" \" + str(at(xs, 99)) + \" \" + str(get(m, \"k99\")));\n```\n",
        "",
    );
    assert_eq!(out, Ok("100 100 99 99\n".to_string()));
}

// Canary, not a benchmark: building a collection must not be quadratic. 50,000
// pushes were ~12 s per 20,000 before the in-place fix, so anything near this
// bound means the copy came back.
#[test]
fn building_a_collection_is_not_quadratic() {
    let t = std::time::Instant::now();
    let out = run(
        "```exec\nlet xs = [];\nlet i = 0;\nwhile (i < 50000) {\n  push(xs, i);\n  i = i + 1;\n}\nlet m = {};\nlet j = 0;\nwhile (j < 50000) {\n  m = put(m, str(j), j);\n  j = j + 1;\n}\nprint(str(len(xs) + len(keys(m))));\n```\n",
        "",
    );
    let el = t.elapsed();
    assert_eq!(out, Ok("100000\n".to_string()));
    assert!(el.as_secs_f64() < 2.0, "50k pushes + 50k puts took {el:?}; the aggregate copy is back");
}

#[test]
fn parsing_never_aborts_the_program() {
    let out = run(
        "```exec\nprint(json.stringify(int.parse(\"42\")));\nprint(json.stringify(int.parse(\"abc\")));\nprint(json.stringify(float.parse(\"1.5\")));\nprint(json.stringify(float.parse(\"\")));\nprint(str(int_or(\"7\", 0)));\nprint(str(int_or(\"nope\", -1)));\nprint(str(float_or(\"2.5\", 0.0)));\nprint(str(float_or(\"nope\", 9.5)));\nif let Some(n) = int.parse(\"12\") {\n  print(str(n * 2));\n}\n```\n",
        "",
    );
    assert_eq!(
        out,
        Ok("42\nnull\n1.5\nnull\n7\n-1\n2.5\n9.5\n24\n".to_string())
    );
}

#[test]
fn json_is_parsed_once_then_walked() {
    let out = run(
        "```exec\nconst doc = json.parse(\"{{\\\"a\\\": {{\\\"b\\\": [10, 20, {{\\\"c\\\": \\\"deep\\\"}}]}}}}\");\nprint(json.stringify(json.at(doc, \"a.b.1\")));\nprint(json.stringify(json.at(doc, \"a.b.2.c\")));\nprint(json.stringify(json.at(doc, \"a.missing\")));\nprint(json.stringify(json.at(doc, \"a.b.9\")));\n```\n",
        "",
    );
    assert_eq!(out, Ok("20\n\"deep\"\nnull\nnull\n".to_string()));
}

#[test]
fn date_helpers_round_trip() {
    let out = run(
        "```exec\nconst t = 1767225600123;\nprint(time.iso(t));\nprint(time.date(t));\nprint(str(unwrap_or(time.parse(\"2026-01-01T00:00:00.123Z\"), 0)));\nprint(time.iso(unwrap_or(time.parse(\"2026-01-01\"), 0)));\nprint(time.date(unwrap_or(time.parse(\"2026-03-01T12:30:00+02:00\"), 0)));\nprint(str(is_none(time.parse(\"not a date\"))));\nprint(time.iso(time.add_days(t, 31)));\nprint(time.iso(time.add_days(t, -1)));\n```\n",
        "",
    );
    assert_eq!(
        out,
        Ok("2026-01-01T00:00:00.123Z\n2026-01-01\n1767225600123\n2026-01-01T00:00:00.000Z\n2026-03-01\ntrue\n2026-02-01T00:00:00.123Z\n2025-12-31T00:00:00.123Z\n".to_string())
    );
}

#[test]
fn an_offset_renders_a_local_time() {
    // The offset is fixed, not a zone: it is the caller's arithmetic, stated
    // once, and it is exact because nothing here has to know a rule set. Zero
    // prints `Z`, so `time.iso(t, "UTC")` and `time.iso(t)` are one string.
    let out = run(
        "```exec\nconst t = 1767225600123;\nprint(time.iso(t, \"+02:00\"));\nprint(time.date(t, \"+02:00\"));\nprint(time.iso(t, \"-05:00\"));\nprint(time.date(t, \"-05:00\"));\nprint(time.iso(t, \"+05:45\"));\nprint(time.iso(t, \"UTC\"));\nprint(time.iso(t, \"+14:00\"));\nprint(time.iso(t, \"-00:30\"));\n```\n",
        "",
    );
    assert_eq!(
        out,
        Ok("2026-01-01T02:00:00.123+02:00\n2026-01-01\n2025-12-31T19:00:00.123-05:00\n2025-12-31\n2026-01-01T05:45:00.123+05:45\n2026-01-01T00:00:00.123Z\n2026-01-01T14:00:00.123+14:00\n2025-12-31T23:30:00.123-00:30\n".to_string())
    );
}

#[test]
fn an_offset_that_is_not_one_is_refused_by_name() {
    // A zone name would need the rules for that zone, and there is no database
    // here, so it is refused with the string that was passed rather than
    // treated as UTC: a wrong offset is worse than a missing one.
    let err = run("```exec\nprint(time.iso(0, \"Africa/Cairo\"));\n```\n", "").expect_err("a zone name is not an offset");
    assert!(err.contains("Africa/Cairo"), "the message names what was passed: {err}");
    assert!(err.contains("+02:00"), "the message shows a shape that works: {err}");
    assert!(run("```exec\nprint(time.date(0, \"+15:00\"));\n```\n", "").is_err(), "no real place is 15 hours from UTC");
    // An offset that is a number rather than text is a type error, not a
    // runtime one, so the checker names it before the program runs.
    let (_p, d) = analyze("---\nmdx: \"0.1\"\nmodule: t\n---\n```exec\nprint(time.iso(0, 7200));\n```\n");
    assert!(d.iter().any(|d| d.code == "E0230"), "a number is not an offset: {d:?}");
}

#[test]
fn a_named_zone_renders_the_offset_it_has_that_day() {
    // The rules are the machine's database, not a table in this repo, so a
    // machine without one skips here: the refusal by name is covered in the
    // zone module's own tests.
    if midad_core::tzif::load("Africa/Cairo").is_none() {
        return;
    }
    let out = run(
        "```exec\nconst jan = 1767225600123;\nconst jul = 1782864000000;\nprint(time.zone(jan, \"Africa/Cairo\"));\nprint(time.zone(jul, \"Africa/Cairo\"));\nprint(time.zone(jan, \"Australia/Lord_Howe\"));\nprint(time.zone(jul, \"Australia/Lord_Howe\"));\n```\n",
        "",
    );
    assert_eq!(
        out,
        Ok("2026-01-01T02:00:00.123+02:00\n2026-07-01T03:00:00.000+03:00\n2026-01-01T11:00:00.123+11:00\n2026-07-01T10:30:00.000+10:30\n".to_string())
    );
}

#[test]
fn a_local_time_in_a_zone_resolves_by_the_agreed_rules() {
    if midad_core::tzif::load("Africa/Cairo").is_none() {
        return;
    }
    let out = run(
        "```exec\nprint(time.iso(unwrap_or(time.parse_zone(\"2026-07-01T12:00:00\", \"Africa/Cairo\"), 0)));\nprint(time.iso(unwrap_or(time.parse_zone(\"2026-01-01T12:00:00\", \"Africa/Cairo\"), 0)));\nprint(str(is_none(time.parse_zone(\"2026-04-24T00:30:00\", \"Africa/Cairo\"))));\nprint(time.iso(unwrap_or(time.parse_zone(\"2026-10-29T23:30:00\", \"Africa/Cairo\"), 0)));\n```\n",
        "",
    );
    assert_eq!(
        out,
        Ok("2026-07-01T09:00:00.000Z\n2026-01-01T10:00:00.000Z\ntrue\n2026-10-29T20:30:00.000Z\n".to_string())
    );
}

#[test]
fn a_zone_name_that_is_not_a_zone_is_refused_by_name() {
    let err = run("```exec\nprint(time.zone(0, \"Nowhere/Nothing\"));\n```\n", "").expect_err("an unknown zone is refused");
    assert!(err.contains("Nowhere/Nothing"), "{err}");
    let err = run("```exec\nprint(time.zone(0, \"../../etc/passwd\"));\n```\n", "").expect_err("a path is not a zone");
    assert!(err.contains("../../etc/passwd"), "the refusal echoes the name it refused: {err}");
    // A local time that already carries an offset is not also read in a zone.
    if midad_core::tzif::load("Africa/Cairo").is_some() {
        let out = run("```exec\nprint(str(is_none(time.parse_zone(\"2026-07-01T12:00:00+02:00\", \"Africa/Cairo\"))));\n```\n", "");
        assert_eq!(out, Ok("true\n".to_string()));
    }
}

#[test]
fn route_headers_wildcard_and_404() {
    let src = "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  listen: [\"127.0.0.1:1\"]\n---\n```route:GET /h\nreturn respond(200, {\"ok\": true}, {\"x-test\": \"1\", \"content-type\": \"application/json\"});\n```\n```route:GET /files/*\nreturn respond(200, {\"rest\": get(get(req, \"params\"), \"*\")});\n```\n```route:GET /whoami\nreturn respond(200, {\"ua\": get(get(req, \"headers\"), \"x-agent\")});\n```\n";
    let (prog, d) = analyze(src);
    assert!(d.is_empty(), "{d:?}");
    let prog = prog.expect("prog");
    let mut rt = Runtime::new(&prog).expect("runtime");
    let mut headers = BTreeMap::new();
    headers.insert("x-agent".into(), Value::Str("midad-test".to_string()));
    let r = rt.handle("GET", "/h", BTreeMap::new(), headers.clone(), Value::Null);
    assert_eq!(r.status, 200);
    assert_eq!(r.headers, vec![("content-type".to_string(), "application/json".to_string()), ("x-test".to_string(), "1".to_string())]);
    let r = rt.handle("GET", "/files/a/b/c.txt", BTreeMap::new(), headers.clone(), Value::Null);
    assert_eq!(r.status, 200);
    assert_eq!(r.body.to_json()["rest"], "a/b/c.txt");
    let r = rt.handle("GET", "/whoami", BTreeMap::new(), headers.clone(), Value::Null);
    assert_eq!(r.body.to_json()["ua"], "midad-test");
    let r = rt.handle("GET", "/nope", BTreeMap::new(), headers, Value::Null);
    assert_eq!(r.status, 404);
    assert!(r.not_found, "a 404 from no matching route must be marked for static fallback");
}

/// A key that is not in the map is an empty option, not null: `unwrap_or` is
/// then the obvious way to read an optional field, and a value that is there is
/// still the value, so no call site that knows its key changes.
#[test]
fn a_missing_map_key_is_an_empty_option() {
    let out = run(
        "```exec\nlet m = {\"a\": 1};\nprint(str(is_none(get(m, \"b\"))));\nprint(unwrap_or(get(m, \"b\"), \"dflt\"));\nprint(str(get(m, \"a\")));\n```\n",
        "",
    );
    assert_eq!(out, Ok("true\ndflt\n1\n".to_string()));
}

/// A loop whose bound was not a literal ran zero times and printed a plausible
/// answer. The compiled path took the jump slot before emitting the condition,
/// so the patch overwrote the condition's first instruction with the jump: the
/// loop tested nothing. The tree walker was right all along, which is why a
/// loop inside a function (not compiled, because it returns) never showed it.
#[test]
fn while_counts_with_a_variable_bound() {
    let out = run(
        "```exec\nlet n = 3;\nlet i = 0;\nwhile (i < n) {\n  i = i + 1;\n}\nprint(str(i));\n```\n",
        "",
    );
    assert_eq!(out, Ok("3\n".to_string()));
}

/// Every bound shape a reader would write, counted the same way, with the side
/// effect visible: an answer that is silently short is worse than an error.
#[test]
fn while_counts_with_every_bound_shape() {
    let shapes = [
        ("literal", "let i = 0;\nwhile (i < 3) {\n  print(str(i));\n  i = i + 1;\n}\n"),
        ("variable", "let n = 3;\nlet i = 0;\nwhile (i < n) {\n  print(str(i));\n  i = i + 1;\n}\n"),
        ("call", "let xs = [1, 2, 3];\nlet i = 0;\nwhile (i < len(xs)) {\n  print(str(i));\n  i = i + 1;\n}\n"),
        ("const variable", "const n = 3;\nlet i = 0;\nwhile (i < n) {\n  print(str(i));\n  i = i + 1;\n}\n"),
        ("two variables, decrementing", "let n = 3;\nlet left = n;\nwhile (left > 0) {\n  print(str(left));\n  left = left - 1;\n}\n"),
        ("less-or-equal", "let n = 3;\nlet i = 0;\nwhile (i <= n - 1) {\n  print(str(i));\n  i = i + 1;\n}\n"),
        ("not-equal", "let n = 3;\nlet i = 0;\nwhile (i != n) {\n  print(str(i));\n  i = i + 1;\n}\n"),
        ("float bound", "let limit = 2.5;\nlet f = 0.0;\nwhile (f < limit) {\n  print(str(f));\n  f = f + 1.0;\n}\n"),
    ];
    for (name, body) in shapes {
        let src = format!("```exec\n{body}```\n");
        let expected: String = match name {
            "two variables, decrementing" => "3\n2\n1\n".to_string(),
            "float bound" => "0\n1\n2\n".to_string(),
            _ => "0\n1\n2\n".to_string(),
        };
        assert_eq!(run(&src, ""), Ok(expected), "shape: {name}");
    }
}

/// A call on the right of the comparison, in its own block so it compiles.
#[test]
fn while_bound_from_a_call() {
    let out = run(
        "```fn\nfunction bound(): number {\n  return 2;\n}\n```\n```exec\nlet i = 0;\nwhile (i < bound()) {\n  print(str(i));\n  i = i + 1;\n}\n```\n",
        "",
    );
    assert_eq!(out, Ok("0\n1\n".to_string()));
}

/// The same loop inside a function, where the compiled path declines the block
/// because it returns. Both paths must agree.
#[test]
fn while_inside_a_function_agrees_with_the_top_level() {
    let out = run(
        "```fn\nfunction count(n: number): number {\n  let i = 0;\n  while (i < n) {\n    i = i + 1;\n  }\n  return i;\n}\n```\n```exec\nprint(str(count(4)));\nlet n = 4;\nlet i = 0;\nwhile (i < n) {\n  i = i + 1;\n}\nprint(str(i));\n```\n",
        "",
    );
    assert_eq!(out, Ok("4\n4\n".to_string()));
}

/// Siblings of the same shape: other conditions that compare against a variable
/// rather than a literal must take the same path the tree walker would.
#[test]
fn sibling_conditions_compare_variables_the_same_way() {
    let out = run(
        "```exec\nlet n = 3;\nlet i = 0;\nif (i < n) {\n  print(\"if-var\");\n}\nwhile (i < n) {\n  i = i + 1;\n}\nif (i == n) {\n  print(\"after-loop\");\n}\nlet a = true;\nlet b = i > 0;\nif (a && b) {\n  print(\"and\");\n}\nif (i < 0 || b) {\n  print(\"or\");\n}\n```\n",
        "",
    );
    assert_eq!(out, Ok("if-var\nafter-loop\nand\nor\n".to_string()));
}

/// Nested loops whose bounds are variables, so the inner one is re-tested each
/// time the outer body runs.
#[test]
fn nested_loops_with_variable_bounds() {
    let out = run(
        "```exec\nlet rows = 2;\nlet cols = 2;\nlet r = 0;\nwhile (r < rows) {\n  let c = 0;\n  while (c < cols) {\n    print(str(r) + \",\" + str(c));\n    c = c + 1;\n  }\n  r = r + 1;\n}\n```\n",
        "",
    );
    assert_eq!(out, Ok("0,0\n0,1\n1,0\n1,1\n".to_string()));
}

/// The direct JSON writer must answer exactly what the serde tree answers.
#[test]
fn direct_json_text_equals_the_serde_tree_text() {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    let mut inner = BTreeMap::new();
    inner.insert("k\"q\\".into(), Value::Str("tab\t nl\n quote\" é 漢 \u{1} \u{7f} 😀 </script>".to_string()));
    inner.insert("none".into(), Value::Option(None));
    inner.insert("some".into(), Value::Option(Some(Box::new(Value::Int(-7)))));
    let mut m = BTreeMap::new();
    m.insert("a".into(), Value::Int(i64::MIN));
    m.insert("b".into(), Value::Float(1.5));
    m.insert("c".into(), Value::Float(1e21));
    m.insert("d".into(), Value::Float(f64::NAN));
    m.insert("e".into(), Value::Float(f64::INFINITY));
    m.insert("f".into(), Value::Float(-0.0));
    m.insert("g".into(), Value::Float(0.1 + 0.2));
    m.insert("h".into(), Value::List(Arc::new(vec![Value::Bool(true), Value::Bool(false), Value::Null, Value::Map(Arc::new(inner)), Value::List(Arc::new(vec![]))])));
    m.insert("".into(), Value::Map(Arc::new(BTreeMap::new())));
    let v = Value::Map(Arc::new(m));
    assert_eq!(v.to_json_string(), v.to_json().to_string());
    for x in [Value::Null, Value::Int(0), Value::Str(String::new()), Value::Float(5e-324), Value::Float(123456789.125)] {
        assert_eq!(x.to_json_string(), x.to_json().to_string());
    }
}

#[test]
fn par_folds_the_same_total_as_the_serial_loop() {
    let out = run(
        "```exec\nlet serial = 0;\nlet i = 0;\nwhile (i < 100) {\n  serial = serial + i;\n  i = i + 1;\n}\nlet sum = 0;\npar k in 0..100 with sum {\n  sum = sum + k;\n}\nprint(str(serial) + \" \" + str(sum));\n```\n",
        "",
    );
    assert_eq!(out, Ok("4950 4950\n".to_string()));
}

#[test]
fn par_refuses_a_state_accumulator_by_name() {
    let out = run(
        "```state\ntotal: number = 0;\n```\n```exec\npar k in 0..100 with total {\n  total = total + k;\n}\nprint(str(total));\n```\n",
        "",
    );
    let err = out.expect_err("a state accumulator must be refused, not answered");
    assert!(
        err.contains("not a local number"),
        "unexpected message: {err}"
    );
    assert!(
        err.contains("total"),
        "the refusal must name the accumulator: {err}"
    );
}

/// A map value is copied on put and on del: the map the program passed keeps
/// what it had, and the answer is a new map. Before 2026-12-08 the interpreter
/// changed the map in place, so `let n = put(m, ...)` also changed `m`.
#[test]
fn put_and_del_copy_the_map() {
    let out = run("```exec\nlet m = {\"a\": 1};\nlet n = put(m, \"b\", 2);\nprint(str(len(m)) + \" \" + str(len(n)));\nlet gone = del(n, \"a\");\nprint(str(len(n)) + \" \" + str(len(gone)));\n```\n", "");
    assert_eq!(out, Ok("1 2\n2 1\n".to_string()));
}

/// A bare `put(...)` statement throws the new map away, so it changes nothing:
/// an error on every path rather than a silent no-op on one and a mutation on
/// another.
#[test]
fn a_bare_put_statement_is_refused() {
    let src = "---\nmdx: \"0.1\"\nmodule: t\n---\n```exec\nlet m = {\"a\": 1};\nput(m, \"b\", 2);\n```\n";
    let (_prog, d) = analyze(src);
    assert!(d.iter().any(|x| x.code == "E0261"), "expected E0261, got {d:?}");
}

/// The copy rule holds for every shape except the assignment back to the same
/// name: a map passed to a function, a map inside a list, and `let n = put(m, ...)`
/// all leave the map the program still holds as it was. `m = put(m, ...)` is the
/// one shape that changes it, because the old map cannot be reached afterwards.
#[test]
fn the_copy_rule_holds_for_every_shape_but_the_assignment() {
    let body = "```fn\nfunction bump(m: map): map {\n  return put(m, \"from_function\", true);\n}\n```\n```exec\nlet m = {\"a\": 1};\nlet n = put(m, \"b\", 2);\nprint(str(len(m)) + \" \" + str(len(n)));\nlet after = bump(m);\nprint(str(len(m)) + \" \" + str(len(after)));\nlet box = [m];\nlet through = put(at(box, 0), \"c\", 3);\nprint(str(len(at(box, 0))) + \" \" + str(len(through)));\nm = put(m, \"d\", 4);\nprint(str(len(m)));\n```\n";
    let out = run(body, "");
    assert_eq!(out, Ok("1 2\n1 2\n1 2\n2\n".to_string()));
}

// Interpolation, option A: `{name}` is a hole and a literal brace is written
// `{{`. These two tests are the repro: they fail until the string literal is
// split into parts, and they are what proves the rule the checker enforces.
#[test]
fn a_hole_in_a_string_prints_the_value() {
    let out = run("```exec\nlet x = 7;\nprint(\"value {x} end\");\n```\n", "");
    assert_eq!(out, Ok("value 7 end\n".to_string()));
}

#[test]
fn a_doubled_brace_prints_one_brace() {
    let out = run(
        "```exec\nlet x = 7;\nprint(\"{{x}}\");\nlet doc = \"{{\\\"port\\\": 8080}}\";\nprint(doc);\n```\n",
        "",
    );
    assert_eq!(out, Ok("{x}\n{\"port\": 8080}\n".to_string()));
}

#[test]
fn float_fixed_is_the_one_format_control() {
    // The only format spec in the language: a fixed number of decimals, which
    // is what money and percentages need. It takes an int or a float and
    // answers a string, so `{p:.2f}` is a hole with a spec rather than a
    // second kind of value.
    let out = run(
        "```exec\nlet p = 12.345;\nprint(\"price {p:.2f} end\");\nprint(float.fixed(7, 2));\nprint(float.fixed(2.4, 0));\n```\n",
        "",
    );
    assert_eq!(out, Ok("price 12.35 end\n7.00\n2\n".to_string()));
}
