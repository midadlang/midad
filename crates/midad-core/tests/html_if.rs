#![allow(clippy::expect_used)]
//! `if` and `else` inside an `html:NAME` template.
//!
//! Indentation is the nesting in a template, so the shape is a line `if cond`
//! with its children indented under it, and an optional sibling `else` at the
//! same indentation. Only a boolean is a condition: a template has no silent
//! truthiness, so `if x` on a number is refused with a message that says what to
//! write instead.
use midad_core::analyze;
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

#[test]
fn both_branches_render() {
    let body = "```html:card\ndiv.card\n  if show\n    p yes\n  else\n    p no\n```\n\n```exec\nprint(html(\"card\", {\"show\": true}));\nprint(html(\"card\", {\"show\": false}));\n```\n";
    assert_eq!(
        run(body).as_deref(),
        Ok("<div class=\"card\"><p>yes</p></div>\n<div class=\"card\"><p>no</p></div>\n")
    );
}

#[test]
fn an_if_without_an_else_renders_nothing_when_false() {
    let body = "```html:note\nif show\n  p hi\n```\n\n```exec\nprint(\"[\" + html(\"note\", {\"show\": false}) + \"]\");\nprint(\"[\" + html(\"note\", {\"show\": true}) + \"]\");\n```\n";
    assert_eq!(run(body).as_deref(), Ok("[]\n[<p>hi</p>]\n"));
}

#[test]
fn a_condition_can_be_a_comparison_of_bound_holes() {
    let body = "```html:big\nif n > 10\n  p big\nelse\n  p small\n```\n\n```exec\nprint(html(\"big\", {\"n\": 11}));\nprint(html(\"big\", {\"n\": 2}));\n```\n";
    assert_eq!(run(body).as_deref(), Ok("<p>big</p>\n<p>small</p>\n"));
}

#[test]
fn a_non_boolean_condition_is_refused_and_says_what_to_write() {
    let body = "```html:card\nif show\n  p yes\n```\n\n```exec\nprint(html(\"card\", {\"show\": 1}));\n```\n";
    let err = run(body).expect_err("a number is not a condition");
    assert!(err.contains("must be a boolean"), "{err}");
    assert!(err.contains("if x > 1"), "the message shows the shape to write: {err}");
}

#[test]
fn a_hole_in_the_branch_that_is_not_taken_is_still_checked() {
    // `nope` is not bound by the map, so the checker has to see it even though
    // only the `true` branch runs at render time.
    let body = "```html:card\nif show\n  p yes\nelse\n  p {{ nope }}\n```\n\n```exec\nprint(html(\"card\", {\"show\": true}));\n```\n";
    let src = format!("{HEAD}{body}");
    let (_p, d) = analyze(&src);
    assert!(d.iter().any(|x| x.code == "E0241"), "the untaken branch is checked: {d:?}");
}

#[test]
fn a_template_that_branches_is_refused_by_the_native_plan() {
    let body = "```html:card\nif show\n  p yes\n```\n\n```exec\nprint(html(\"card\", {\"show\": true}));\n```\n";
    let src = format!("{HEAD}{body}");
    let (prog, d) = analyze(&src);
    assert!(d.is_empty(), "{d:?}");
    let prog = prog.expect("program");
    let plan = midad_core::html::plan(&prog.html[0].nodes);
    let err = plan.expect_err("the flat plan cannot express a branch");
    assert_eq!(
        err,
        "a template with `if` or `for` runs in the interpreter: the native backends do not emit the branch or the loop yet"
    );
}
