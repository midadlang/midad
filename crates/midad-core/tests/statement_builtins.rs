//! Every builtin that changes its first argument in place has to work as a bare
//! statement call on the runtime, and has to appear in `midad spec`.
//!
//! `sort_by` shipped with the checker and the interpreter both ready and still
//! answered "unknown function" when it was called as a statement: the
//! interpreter takes a fast path that edits a list in place, and the name list
//! behind that path did not have it, so the call fell through to the dispatcher
//! for calls it does not cover. The same name list existed in four places. They
//! all read `check::IN_PLACE` now, and this test walks that table so the next
//! name cannot be forgotten in one of them.
#![allow(clippy::expect_used)]
use midad_core::analyze;
use midad_core::check::{builtin, InPlace, BUILTIN_NAMES, IN_PLACE};
use midad_core::runtime::Runtime;

/// A program whose only statement is the call, with arguments the call accepts.
/// `None` means the table gained a name and this test has no case for it, which
/// is the failure this file exists to raise.
fn statement(e: &InPlace) -> Option<String> {
    let body = match e.name {
        "push" => "let xs = [1];\npush(xs, 2);\n",
        "set_at" => "let xs = [1];\nset_at(xs, 0, 2);\n",
        "remove_at" => "let xs = [1];\nremove_at(xs, 0);\n",
        "sort" => "let xs = [2, 1];\nsort(xs);\n",
        "sort_by" => "let rows = [{\"n\": 2}, {\"n\": 1}];\nsort_by(rows, \"n\");\n",
        _ => return None,
    };
    Some(format!("---\nmidad: \"0.1\"\nmodule: t\n---\n```exec\n{body}```\n"))
}

#[test]
fn every_in_place_builtin_is_a_statement_the_runtime_runs() {
    for e in IN_PLACE {
        let src = statement(e).unwrap_or_else(|| {
            panic!(
                "`{}` is in check::IN_PLACE but this test has no statement case for it: add one, \
                 or the name is in the table and nowhere that proves it runs",
                e.name
            )
        });
        let (prog, diags) = analyze(&src);
        let bad: Vec<_> = diags.iter().filter(|d| !d.is_warning()).collect();
        assert!(bad.is_empty(), "`{}` is refused as a statement: {bad:?}", e.name);
        let prog = prog.expect("a program");
        let mut rt = Runtime::new(&prog).expect("runtime");
        rt.capture = Some(String::new());
        rt.fuel = 100_000;
        rt.run_main().unwrap_or_else(|err| panic!("`{}` does not run as a statement: {}", e.name, err.message));
    }
}

#[test]
fn every_in_place_builtin_is_in_the_spec() {
    for e in IN_PLACE {
        assert!(
            BUILTIN_NAMES.contains(&e.name),
            "`{}` is in check::IN_PLACE but not in BUILTIN_NAMES, so `midad spec` omits it",
            e.name
        );
        assert!(builtin(e.name).is_some(), "`{}` has no signature", e.name);
    }
}

#[test]
fn the_ones_that_answer_nothing_refuse_a_value() {
    for e in IN_PLACE.iter().filter(|e| e.only_statement) {
        let src = format!(
            "---\nmidad: \"0.1\"\nmodule: t\n---\n```exec\nlet xs = [1];\nlet v = {}(xs, {});\n```\n",
            e.name,
            if e.name == "set_at" {
                "0, 2"
            } else if e.name == "sort_by" {
                "\"n\""
            } else if e.name == "sort" {
                ""
            } else {
                "2"
            }
        );
        let (_prog, diags) = analyze(&src);
        assert!(
            diags.iter().any(|d| !d.is_warning()),
            "`{}` answers nothing, so binding its result has to be refused",
            e.name
        );
    }
}
