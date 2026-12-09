#![allow(clippy::expect_used)]

//! The properties every message midad prints has to hold, checked over the whole
//! set rather than one message at a time.
//!
//! A diagnostic is what a person reads when the tool says no, so three defects
//! that keep coming back are held here as properties:
//!
//! 1. a layer prefix in front of a message that already names that layer
//!    ("the C backend does not cover it (the C backend does not cover this yet: ...)");
//! 2. an internal symbol in text a reader is meant to act on (`midad_cmd_remote`,
//!    `midad_program_main`, a Rust type);
//! 3. two clauses welded into one sentence ("... has the wrong type is not
//!    supported there", "unsupported in native subset: ... in native subset").
//!
//! This file holds the table of diagnostics. The messages the CLI and the native
//! backends compose are held in `cli_message_properties.rs`.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// One row of `docs/DIAGNOSTICS.md`: `| code | severity | message | fix |`.
struct Row {
    code: String,
    message: String,
    fix: String,
}

fn rows() -> Vec<Row> {
    let path = root().join("docs/DIAGNOSTICS.md");
    let document = std::fs::read_to_string(&path).expect("docs/DIAGNOSTICS.md is readable");
    let mut out = Vec::new();
    for line in document.lines() {
        let Some(rest) = line.strip_prefix("| `") else { continue };
        let Some((code, rest)) = rest.split_once("` |") else { continue };
        let cells: Vec<&str> = rest.split('|').map(str::trim).collect();
        if cells.len() < 3 {
            continue;
        }
        out.push(Row {
            code: code.to_string(),
            message: cells[1].to_string(),
            fix: cells[2].to_string(),
        });
    }
    out
}

/// A symbol a reader cannot look up: a compiled name, a file path, a Rust type.
fn internal_symbol(message: &str) -> Option<String> {
    for needle in ["midad_", "::", ".rs", "crates/", "ExprKind", "NativeError", "Unsupported("] {
        if let Some(at) = message.find(needle) {
            let end = (at + needle.len() + 24).min(message.len());
            return Some(message[at..end].to_string());
        }
    }
    None
}

/// A message that opens by naming the layer that prints it. The caller names the
/// layer; a reason that repeats it is how a message came to say it twice.
fn names_its_layer(message: &str) -> Option<&'static str> {
    for layer in ["the C backend", "Cranelift", "native backend", "the interpreter"] {
        if message.starts_with(layer) {
            return Some(layer);
        }
    }
    None
}

/// The shape of a welded sentence: a suffix appended to a clause that is already
/// complete, or a parenthesis opened inside another one.
fn weld(message: &str) -> Option<&'static str> {
    for marker in ["is not supported there", "in native subset: ", ") ("] {
        if message.contains(marker) {
            return Some(marker);
        }
    }
    None
}

#[test]
fn every_diagnostic_message_carries_no_internal_symbol() {
    let mut bad = Vec::new();
    for row in rows() {
        if let Some(symbol) = internal_symbol(&row.message) {
            bad.push(format!("{}: {symbol}", row.code));
        }
    }
    assert!(bad.is_empty(), "a diagnostic names something a reader cannot look up:\n{}", bad.join("\n"));
}

#[test]
fn no_diagnostic_names_the_layer_that_prints_it() {
    let mut bad = Vec::new();
    for row in rows() {
        if let Some(layer) = names_its_layer(&row.message) {
            bad.push(format!("{}: opens with {layer}", row.code));
        }
    }
    assert!(bad.is_empty(), "a diagnostic opens by naming the layer the CLI already names:\n{}", bad.join("\n"));
}

#[test]
fn no_diagnostic_welds_two_sentences_together() {
    let mut bad = Vec::new();
    for row in rows() {
        if let Some(marker) = weld(&row.message) {
            bad.push(format!("{}: {marker}", row.code));
        }
    }
    assert!(bad.is_empty(), "a diagnostic welds two sentences into one:\n{}", bad.join("\n"));
}

/// The table is what `midad explain` answers from, so a row without a fix is a
/// code that names a problem and stops there.
#[test]
fn every_diagnostic_says_what_to_do() {
    let mut bad = Vec::new();
    for row in rows() {
        let fix = row.fix.trim();
        if fix.is_empty() || fix == "-" {
            bad.push(row.code.clone());
        }
    }
    assert!(bad.is_empty(), "a diagnostic carries no fix:\n{}", bad.join("\n"));
}

/// A style the table already keeps, held so a new row does not break it: a
/// message is a phrase, not a sentence, so it carries no full stop.
#[test]
fn no_diagnostic_message_ends_with_a_full_stop() {
    let mut bad = Vec::new();
    for row in rows() {
        if row.message.trim_end().ends_with('.') {
            bad.push(row.code.clone());
        }
    }
    assert!(bad.is_empty(), "a diagnostic message ends with a full stop:\n{}", bad.join("\n"));
}
