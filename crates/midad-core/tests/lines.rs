#![allow(clippy::expect_used)]
//! Statements written across lines, and blocks written on one line.
//!
//! A statement used to end at the end of its line, so `let xs = [` followed by
//! one item per line was three parse errors, and `if (c) { a(); } else { b(); }`
//! ran the then-branch and then complained about the `else`. Both are ordinary
//! ways to write the language; these rows are the shape each one produces, and
//! the shape the formatter leaves behind.
use midad_core::analyze;
use midad_core::fmt::format_source;
use midad_core::runtime::Runtime;

const HEAD: &str = "---\nmidad: \"0.1\"\nmodule: t\n---\n";

fn run(body: &str) -> Result<String, String> {
    let src = format!("{HEAD}{body}");
    let (prog, d) = analyze(&src);
    assert!(d.is_empty(), "static errors: {d:?}");
    let prog = prog.ok_or("no program")?;
    let mut rt = Runtime::new(&prog).map_err(|e| e.message)?;
    rt.capture = Some(String::new());
    rt.fuel = 1_000_000;
    rt.run_main().map_err(|e| e.message)?;
    Ok(rt.capture.unwrap_or_default())
}

fn codes(body: &str) -> Vec<&'static str> {
    let src = format!("{HEAD}{body}");
    let (_p, d) = analyze(&src);
    d.iter().map(|d| d.code).collect()
}

macro_rules! prints {
    ($( $name:ident : $src:expr => $want:expr ; )*) => {
        $(
            #[test]
            fn $name() {
                match run($src) {
                    Ok(got) => assert_eq!(got, $want, "output of:\n{}", $src),
                    Err(e) => panic!("expected output {:?}, got error {:?} for:\n{}", $want, e, $src),
                }
            }
        )*
    };
}

prints! {
    list_across_lines: "```exec\nlet xs = [\n  1,\n  2,\n  3,\n];\nprint(str(len(xs)));\nprint(str(int(at(xs, 2))));\n```\n" => "3\n3\n";
    map_across_lines: "```exec\nlet m = {\n  \"a\": 1,\n  \"b\": 2,\n};\nprint(str(len(m)));\nprint(str(int(unwrap_or(get(m, \"b\"), 0))));\n```\n" => "2\n2\n";
    call_across_lines: "```exec\nlet xs = [1, 2];\nprint(str(\n  int(at(xs, 0))\n  +\n  int(at(xs, 1)),\n));\n```\n" => "3\n";
    list_without_trailing_comma: "```exec\nlet xs = [\n  7,\n  8\n];\nprint(str(len(xs)));\n```\n" => "2\n";
    list_with_comment_inside: "```exec\nlet xs = [\n  1, // one\n  2,\n];\nprint(str(len(xs)));\n```\n" => "2\n";
    blank_line_inside: "```exec\nlet xs = [\n  1,\n\n  2,\n];\nprint(str(len(xs)));\n```\n" => "2\n";
    if_else_one_line: "```exec\nlet n = 2;\nif (n > 1) { print(\"big\"); } else { print(\"small\"); }\n```\n" => "big\n";
    if_else_one_line_takes_the_else: "```exec\nlet n = 0;\nif (n > 1) { print(\"big\"); } else { print(\"small\"); }\n```\n" => "small\n";
    else_if_chain_one_line: "```exec\nlet n = 2;\nif (n > 2) { print(\"big\"); } else if (n == 2) { print(\"two\"); } else { print(\"small\"); }\n```\n" => "two\n";
    one_line_body_with_several_statements: "```exec\nlet n = 2;\nif (n > 1) { print(\"a\"); print(\"b\"); } else { print(\"c\"); }\n```\n" => "a\nb\n";
    one_line_if_inside_a_function: "```fn\nfunction label(n: number): string {\n  if (n > 1) { return \"big\"; } else { return \"small\"; }\n}\n```\n\n```exec\nprint(label(2));\nprint(label(0));\n```\n" => "big\nsmall\n";
    string_with_braces_one_line: "```exec\nlet n = 1;\nif (n == 1) { print(\"{{ not a block }}\"); } else { print(\"no\"); }\n```\n" => "{ not a block }\n";
}

#[test]
fn an_unclosed_bracket_says_which_bracket() {
    let body = "```exec\nlet xs = [\n  1,\n  2,\nprint(str(1));\n```\n";
    let src = format!("{HEAD}{body}");
    let (_p, d) = analyze(&src);
    let d: Vec<_> = d.iter().filter(|d| !d.is_warning()).collect();
    assert_eq!(d.len(), 1, "one diagnostic, no cascade: {d:?}");
    assert_eq!(d[0].code, "E0101");
    assert!(d[0].message.contains('['), "names the bracket: {}", d[0].message);
    assert!(d[0].help.as_deref().is_some_and(|h| h.contains(']')), "says what closes it: {:?}", d[0].help);
}

#[test]
fn a_closing_brace_still_closes_a_block() {
    // The join must never swallow a line that closes a block, or `if` bodies
    // written across lines would break.
    let body = "```exec\nlet n = 2;\nif (n > 1) {\n  print(\"big\");\n} else {\n  print(\"small\");\n}\n```\n";
    assert_eq!(run(body).as_deref(), Ok("big\n"));
}

#[test]
fn the_formatter_keeps_a_list_where_it_was() {
    let body = "```exec\nlet xs = [\n  1,\n  2,\n  3,\n];\nprint(str(len(xs)));\n```\n";
    let src = format!("{HEAD}{body}");
    assert_eq!(format_source(&src), src, "already formatted");
}

#[test]
fn the_formatter_keeps_a_call_where_it_was() {
    let body = "```exec\nprint(str(\n  1\n  +\n  2,\n));\n```\n";
    let src = format!("{HEAD}{body}");
    assert_eq!(format_source(&src), src, "already formatted");
}

#[test]
fn the_formatter_indents_a_list_that_was_written_flush_left() {
    let body = "```exec\nlet xs = [\n1,\n2,\n];\nprint(str(len(xs)));\n```\n";
    let src = format!("{HEAD}{body}");
    let want = format!("{HEAD}```exec\nlet xs = [\n  1,\n  2,\n];\nprint(str(len(xs)));\n```\n");
    assert_eq!(format_source(&src), want);
}

#[test]
fn the_formatter_indents_a_nested_call_by_one_level() {
    let body = "```exec\nprint(str(add3(add3(1, 2, 3),\n4,\n5,\n)));\n```\n";
    let src = format!("{HEAD}{body}");
    let want = format!("{HEAD}```exec\nprint(str(add3(add3(1, 2, 3),\n  4,\n  5,\n)));\n```\n");
    assert_eq!(format_source(&src), want);
}

#[test]
fn a_trailing_comma_is_allowed_in_a_list_a_map_and_a_call() {
    // `[1, 2,]`, `{"a": 1,}` and `f(1,)` are the shapes a multi-line literal
    // ends with, and they are allowed on one line too.
    assert!(codes("```exec\nlet xs = [1, 2,];\nlet m = {\"a\": 1,};\nprint(str(len(xs)));\nprint(str(len(m)));\n```\n").is_empty());
    assert_eq!(run("```exec\nlet xs = [1, 2,];\nlet m = {\"a\": 1,};\nprint(str(len(xs)));\nprint(str(len(m)));\n```\n").as_deref(), Ok("2\n1\n"));
}
