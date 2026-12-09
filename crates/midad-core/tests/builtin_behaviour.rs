//! Behaviour for the builtins no other test names: `respond_html`,
//! `eval_source`, `crypto.pbkdf2_sha256`, `env.get`, and the refusals
//! `url_decode` makes on input that is not an escape it can answer for. Each test drives the
//! builtin through the runtime and asserts what it does, not that the name
//! exists, so a change that breaks one of them fails here.
#![allow(clippy::expect_used)]
use midad_core::analyze;
use midad_core::runtime::Runtime;

fn run(body: &str, head_extra: &str) -> Result<String, String> {
    let src = format!("---\nmidad: \"0.1\"\nmodule: t\n{head_extra}---\n{body}");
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
fn respond_html_marks_the_body_as_html() {
    let out = run(
        "```exec\nlet r = respond_html(200, \"<b>hi</b>\");\nprint(json.stringify(r));\n```\n",
        "",
    )
    .expect("respond_html runs");
    assert!(out.contains("\"content_type\":\"text/html; charset=utf-8\""), "{out}");
    assert!(out.contains("\"body\":\"<b>hi</b>\""), "{out}");
    assert!(out.contains("\"status\":200"), "{out}");
}

#[test]
fn respond_html_refuses_a_status_outside_the_http_range() {
    let err = run(
        "```exec\nlet r = respond_html(99, \"x\");\nprint(\"unreachable\");\n```\n",
        "",
    )
    .expect_err("status 99 is refused");
    assert!(err.contains("status must be an int from 100 to 599"), "{err}");
}

#[test]
fn eval_source_is_refused_without_the_eval_grant() {
    // The refusal is static: the checker sees the call and refuses the program
    // before anything runs, so the grant cannot be discovered at run time.
    let src = "---\nmidad: \"0.1\"\nmodule: t\n---\n```exec\nlet r = eval_source(\"print(1);\");\n```\n";
    let (prog, d) = analyze(src);
    let _ = prog; // analyze still returns a program; the error is what stops it
    let err = d.iter().find(|d| !d.is_warning()).expect("a static error");
    assert_eq!(err.code, "E0300");
    assert!(err.message.contains("eval: true"), "{}", err.message);
}

#[test]
fn eval_source_runs_the_source_when_the_grant_is_there() {
    // eval_source takes a whole midad source, so the string carries an exec
    // block of its own and the sandbox runs it.
    let out = run(
        r#"```exec
let inner = "```exec\nprint(7);\n```\n";
let r = eval_source(inner);
print(json.stringify(r));
```"#,
        "permissions:\n  eval: true\n",
    )
    .expect("runs with eval");
    assert!(out.contains("\"ok\":true"), "{out}");
    assert!(out.contains("7"), "{out}");
}

#[test]
fn pbkdf2_is_deterministic_and_depends_on_the_salt() {
    let out = run(
        "```exec\nlet a = crypto.pbkdf2_sha256(\"password\", \"salt\", 1000, 32);\nlet b = crypto.pbkdf2_sha256(\"password\", \"salt\", 1000, 32);\nlet c = crypto.pbkdf2_sha256(\"password\", \"pepper\", 1000, 32);\nprint(a);\nprint(str(len(a)));\nprint(str(a == b));\nprint(str(a == c));\n```\n",
        "",
    )
    .expect("pbkdf2 runs");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{out}");
    assert!(lines[0].chars().all(|c| c.is_ascii_hexdigit()), "{}", lines[0]);
    assert_eq!(lines[1], "64");
    assert_eq!(lines[2], "true");
    assert_eq!(lines[3], "false");
}

#[test]
fn pbkdf2_refuses_iterations_over_the_cap() {
    let err = run(
        "```exec\nprint(crypto.pbkdf2_sha256(\"p\", \"s\", 5000001, 32));\n```\n",
        "",
    )
    .expect_err("over the cap");
    assert!(err.contains("iterations must be 1 to 5000000"), "{err}");
}

#[test]
fn env_get_reads_a_granted_variable_and_returns_empty_for_a_missing_one() {
    let out = run(
        "```exec\nprint(str(len(env.get(\"PATH\")) > 0));\nprint(str(len(env.get(\"MIDAD_TEST_MISSING\"))));\n```\n",
        "permissions:\n  env: [\"PATH\", \"MIDAD_TEST_MISSING\"]\n",
    )
    .expect("env.get runs");
    assert_eq!(out, "true\n0\n");
}

/// `abs`, `min` and `max` keep the type they were given, and the language has no
/// implicit numeric conversion, so a mixed call is refused instead of widened.
/// A widening here would make `min(1, 2.0)` a float while `min(1, 2)` is an int,
/// which is the kind of quiet type change a program finds out about later.
#[test]
fn min_and_max_refuse_an_int_with_a_float() {
    for name in ["min", "max"] {
        let err = run(
            &format!("```exec\nprint(str({name}(1, 2.0)));\n```\n"),
            "",
        )
        .expect_err("mixed call is refused");
        assert!(
            err.contains("needs two ints or two floats"),
            "{name}: {err}"
        );
    }
}

/// The three rounding calls answer a whole number or nothing: a value that is
/// not finite, or one outside the i64 range, is refused with the words `int`
/// uses rather than wrapped into a plausible-looking id or amount.
#[test]
fn rounding_refuses_a_value_it_cannot_make_whole() {
    let err = run(
        "```exec\nlet big = float(\"inf\");\nprint(str(round(big)));\n```\n",
        "",
    )
    .expect_err("inf has no whole value");
    assert!(err.contains("`round`: cannot convert to int"), "{err}");

    let err = run(
        "```exec\nprint(str(floor(9300000000000000000.0)));\n```\n",
        "",
    )
    .expect_err("out of range");
    assert!(err.contains("`floor`: out of range"), "{err}");
}

/// Rounding a whole number answers it unchanged, so a program that rounds a
/// value that may or may not have a fraction needs no branch.
#[test]
fn rounding_an_int_answers_the_same_int() {
    let out = run(
        "```exec\nprint(str(round(7)));\nprint(str(floor(7)));\nprint(str(ceil(7)));\n```\n",
        "",
    )
    .expect("rounds an int");
    assert_eq!(out, "7\n7\n7\n");
}

#[test]
fn url_encode_and_decode_round_trip() {
    let out = run(
        "```exec\nprint(url_decode(url_encode(\"a b&c=d/\u{e9}?\")));\n```\n",
        "",
    )
    .expect("round trip");
    assert_eq!(out, "a b&c=d/\u{e9}?\n");
}

#[test]
fn url_decode_refuses_a_percent_without_two_hex_digits() {
    for body in [
        "```exec\nprint(url_decode(\"a%zz\"));\nprint(\"unreachable\");\n```\n",
        "```exec\nprint(url_decode(\"a%2\"));\n```\n",
    ] {
        let err = run(body, "").expect_err("a bad escape is refused");
        assert!(err.contains("needs two hex digits"), "{err}");
    }
}

#[test]
fn url_decode_refuses_escapes_that_are_not_utf8() {
    let err = run("```exec\nprint(url_decode(\"%FF\"));\n```\n", "")
        .expect_err("a lone 0xFF byte is not UTF-8");
    assert!(err.contains("not valid UTF-8"), "{err}");
}

#[test]
fn at_or_answers_the_default_outside_the_list() {
    let out = run(
        "```exec\nlet xs = [\"a\", \"b\"];\nprint(at_or(xs, 0, \"none\"));\nprint(at_or(xs, 2, \"none\"));\nprint(at_or(xs, -1, \"none\"));\n```\n",
        "",
    )
    .expect("at_or runs");
    assert_eq!(out, "a\nnone\nnone\n", "{out}");
}

#[test]
fn at_or_takes_a_default_of_another_type() {
    // The default is the whole point: `at` answers an option, and the checker
    // refuses a program that then uses it as a value.
    let out = run(
        "```exec\nlet xs = [1, 2];\nprint(str(at_or(xs, 1, \"missing\")));\nprint(str(at_or(xs, 5, \"missing\")));\n```\n",
        "",
    )
    .expect("at_or takes any default");
    assert_eq!(out, "2\nmissing\n", "{out}");
}

#[test]
fn sort_by_orders_a_list_of_maps_by_one_field() {
    let out = run(
        "```exec\nlet rows = [{\"n\": \"b\", \"v\": 2}, {\"n\": \"a\", \"v\": 1}];\nsort_by(rows, \"n\");\nprint(json.stringify(rows));\n```\n",
        "",
    )
    .expect("sort_by runs");
    assert_eq!(out, "[{\"n\":\"a\",\"v\":1},{\"n\":\"b\",\"v\":2}]\n", "{out}");
}

#[test]
fn sort_by_orders_numbers_and_floats() {
    let out = run(
        "```exec\nlet rows = [{\"n\": 3}, {\"n\": 1}, {\"n\": 2}];\nsort_by(rows, \"n\");\nprint(json.stringify(rows));\nlet fs = [{\"n\": 2.5}, {\"n\": 1.5}];\nsort_by(fs, \"n\");\nprint(json.stringify(fs));\n```\n",
        "",
    )
    .expect("sort_by runs");
    assert_eq!(out, "[{\"n\":1},{\"n\":2},{\"n\":3}]\n[{\"n\":1.5},{\"n\":2.5}]\n", "{out}");
}

#[test]
fn sort_by_refuses_a_field_it_cannot_compare() {
    let err = run(
        "```exec\nlet rows = [{\"n\": 1}, {\"m\": 2}];\nsort_by(rows, \"n\");\nprint(\"unreachable\");\n```\n",
        "",
    )
    .expect_err("a missing field is refused");
    assert!(err.contains("sort_by") && err.contains("no `n` field"), "{err}");

    let err = run(
        "```exec\nlet rows = [{\"n\": 1}, {\"n\": \"a\"}];\nsort_by(rows, \"n\");\nprint(\"unreachable\");\n```\n",
        "",
    )
    .expect_err("mixed types are refused");
    assert!(err.contains("all ints, all floats or all strings"), "{err}");

    let err = run(
        "```exec\nlet rows = [[1], [2]];\nsort_by(rows, \"n\");\nprint(\"unreachable\");\n```\n",
        "",
    )
    .expect_err("a non-map element is refused");
    assert!(err.contains("every element must be a map"), "{err}");
}
