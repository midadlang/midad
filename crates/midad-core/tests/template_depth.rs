//! A template nests by indentation, so its depth is a number the source carries
//! without the source being long, and the template compiler recurses once per
//! level. Before there was a cap, a template nested about 1,644 levels deep
//! overflowed an 8 MiB stack in the parse stage and aborted the process (407
//! levels on a 2 MiB stack), which is what `midad check` does with the file.
//!
//! Each case runs on a thread with a 2 MiB stack, less than the main thread, so
//! a regression fails here instead of passing on a bigger one.
#![allow(clippy::expect_used)]

use midad_core::analyze;
use midad_core::html::MAX_TEMPLATE_DEPTH;

fn program(levels: usize, step: &str) -> String {
    let mut tpl = String::new();
    for level in 0..levels {
        tpl.push_str(&step.repeat(level));
        tpl.push_str("div\n");
    }
    format!("---\nmidad: \"0.1\"\nmodule: t\n---\n\n```html:deep\n{tpl}```\n\n```exec\nprint(\"hi\");\n```\n")
}

fn errors(src: String) -> Vec<String> {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let (_p, d) = analyze(&src);
            d.iter().filter(|x| !x.is_warning()).map(|x| x.message.clone()).collect()
        })
        .expect("spawn")
        .join()
        .expect("the template compiler must not overflow the stack")
}

#[test]
fn a_template_at_the_cap_compiles() {
    let msgs = errors(program(MAX_TEMPLATE_DEPTH, "  "));
    assert!(msgs.is_empty(), "{msgs:?}");
}

#[test]
fn a_template_past_the_cap_is_a_diagnostic() {
    let msgs = errors(program(MAX_TEMPLATE_DEPTH + 1, "  "));
    assert_eq!(msgs.len(), 1, "{msgs:?}");
    assert!(msgs[0].contains("nests at most"), "{msgs:?}");
    assert!(msgs[0].contains("html:deep"), "the diagnostic names the block: {msgs:?}");
}

#[test]
fn a_template_deep_enough_to_have_aborted_is_a_diagnostic() {
    // 500 and 2,000 levels are past the cap and well past the depth that used to
    // take the process down; one space per level keeps the source small.
    for levels in [500, 2_000] {
        let msgs = errors(program(levels, " "));
        assert!(msgs.iter().any(|m| m.contains("nests at most")), "{levels} levels: {msgs:?}");
    }
}

#[test]
fn an_if_nested_past_the_cap_is_a_diagnostic_too() {
    // `if` and `for` bodies are nesting as well: the renderer walks them the
    // same way the compiler builds them.
    let mut tpl = String::new();
    for level in 0..MAX_TEMPLATE_DEPTH + 2 {
        tpl.push_str(&" ".repeat(level));
        tpl.push_str("if true\n");
    }
    tpl.push_str(&" ".repeat(MAX_TEMPLATE_DEPTH + 2));
    tpl.push_str("p deep\n");
    let src = format!("---\nmidad: \"0.1\"\nmodule: t\n---\n\n```html:deep\n{tpl}```\n\n```exec\nprint(\"hi\");\n```\n");
    let msgs = errors(src);
    assert!(msgs.iter().any(|m| m.contains("nests at most")), "{msgs:?}");
}
