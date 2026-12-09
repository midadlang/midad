#![allow(clippy::expect_used)]

//! The same three properties `message_properties.rs` holds over the diagnostics
//! table, held over the messages the CLI and the native backends compose in code.
//!
//! Those messages are not rows of `docs/DIAGNOSTICS.md`: they are literals at
//! the call sites that refuse, warn and explain, and they are where the wording
//! defects actually came from:
//!
//! 1. a layer prefix in front of a message that already names that layer
//!    ("the C backend does not cover it: state `s` has a type the C backend
//!    cannot emit");
//! 2. an internal symbol in text a reader is meant to act on (`midad_cmd_remote`,
//!    `midad_program_main`, a Rust type);
//! 3. two clauses welded into one sentence, and a sentence broken across lines
//!    by a wrap that kept its indentation.
//!
//! The messages are collected from the source, the way the diagnostics table is
//! collected from the document: one list, then the properties over all of it.
//! A message that is already right is left alone; this file only holds the line.

use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The files that compose a message a person can read.
fn sources() -> Vec<PathBuf> {
    let base = root();
    let mut out = vec![
        base.join("crates/midad-cli/src/main.rs"),
        base.join("crates/midad-native/src/lib.rs"),
        base.join("crates/midad-native/src/c_backend.rs"),
    ];
    let dir = base.join("crates/midad-native/src/c_backend");
    let mut more: Vec<PathBuf> = fs::read_dir(&dir)
        .expect("crates/midad-native/src/c_backend is readable")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "rs"))
        .collect();
    more.sort();
    out.extend(more);
    out
}

/// Where a message begins: the call that carries it.
const CALLS: &[&str] = &[
    "bail!(",
    "NativeError::Unsupported(",
    "NativeError::Backend(",
    "refuse(",
    "r.note(",
    "eprintln!(",
];

/// Replace comments and character literals with spaces, keeping every string
/// literal and every byte offset where it was. A `//` inside a string is a `//`
/// in a string, not a comment, so this walks the file instead of splitting it.
fn strip(src: &str) -> String {
    let bytes: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let mut in_line = false;
    let mut in_block = false;
    let mut in_str = false;
    let mut in_raw: Option<usize> = None; // number of `#` in `r#"..."#`
    let mut in_char = false;
    while i < bytes.len() {
        let c = bytes[i];
        if in_line {
            out.push(if c == '\n' { '\n' } else { ' ' });
            if c == '\n' {
                in_line = false;
            }
            i += 1;
            continue;
        }
        if in_block {
            if c == '*' && bytes.get(i + 1) == Some(&'/') {
                in_block = false;
                out.push_str("  ");
                i += 2;
                continue;
            }
            out.push(if c == '\n' { '\n' } else { ' ' });
            i += 1;
            continue;
        }
        if let Some(hashes) = in_raw {
            if c == '"' && bytes[i + 1..].iter().take(hashes).filter(|ch| **ch == '#').count() == hashes
            {
                out.push(c);
                for _ in 0..hashes {
                    out.push('#');
                }
                i += 1 + hashes;
                in_raw = None;
                continue;
            }
            out.push(c);
            i += 1;
            continue;
        }
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some(next) = bytes.get(i + 1) {
                    out.push(*next);
                }
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if in_char {
            out.push(' ');
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == '\'' {
                in_char = false;
            }
            i += 1;
            continue;
        }
        if c == '/' && bytes.get(i + 1) == Some(&'/') {
            in_line = true;
            out.push_str("  ");
            i += 2;
            continue;
        }
        if c == '/' && bytes.get(i + 1) == Some(&'*') {
            in_block = true;
            out.push_str("  ");
            i += 2;
            continue;
        }
        // a raw string: r"..." or r#"..."#
        if c == 'r' && !bytes.get(i.wrapping_sub(1)).is_some_and(|p| p.is_alphanumeric() || *p == '_')
        {
            let mut j = i + 1;
            let mut hashes = 0;
            while bytes.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            if bytes.get(j) == Some(&'"') {
                out.push_str(&"r".repeat(1));
                for _ in 0..hashes {
                    out.push('#');
                }
                i = j + 1;
                in_raw = Some(hashes);
                continue;
            }
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == '\'' {
            // a lifetime (`'a`) is not a character literal: a char literal has
            // a closing quote within the next two characters
            let closes = bytes.get(i + 1) == Some(&'\\') || bytes.get(i + 2) == Some(&'\'');
            if closes {
                in_char = true;
                out.push(' ');
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// One message, with the place it is written.
struct Message {
    file: String,
    line: usize,
    text: String,
}

/// The string literals in a window after `from`, stopping at the end of the
/// statement or at `limit` literals.
fn literals_after(code: &[char], from: usize, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = from;
    let mut depth = 0i32;
    while i < code.len() && out.len() < limit {
        let c = code[i];
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            ';' if depth == 0 => break,
            '"' => {
                let mut j = i + 1;
                let mut buf = String::new();
                while j < code.len() {
                    if code[j] == '\\' {
                        // `\` at the end of a line is a continuation: Rust drops
                        // the newline and the indentation after it, so the
                        // message prints as one line
                        if code.get(j + 1).is_some_and(|n| *n == '\n') {
                            j += 2;
                            while code.get(j).is_some_and(|n| n.is_whitespace()) {
                                j += 1;
                            }
                            continue;
                        }
                        if let Some(next) = code.get(j + 1) {
                            buf.push(*next);
                        }
                        j += 2;
                        continue;
                    }
                    if code[j] == '"' {
                        break;
                    }
                    buf.push(code[j]);
                    j += 1;
                }
                out.push(buf);
                i = j + 1;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

fn collect() -> (Vec<Message>, Vec<String>) {
    let mut messages = Vec::new();
    let mut unreadable = Vec::new();
    for path in sources() {
        let name = path
            .file_name()
            .expect("a file name")
            .to_string_lossy()
            .into_owned();
        let src = fs::read_to_string(&path).expect("a source file is readable");
        let code = strip(&src);
        let chars: Vec<char> = code.chars().collect();
        let mut seen: Vec<usize> = Vec::new();
        for call in CALLS {
            let mut at = 0;
            while let Some(found) = code[at..].find(call) {
                let start = at + found;
                let line = code[..start].matches('\n').count() + 1;
                if seen.contains(&line) {
                    at = start + call.len();
                    continue;
                }
                seen.push(line);
                let found_here = literals_after(&chars, start + call.len(), 3);
                let message = found_here
                    .iter()
                    .find(|lit| lit.len() > 10 && lit.contains(' '))
                    .cloned();
                match message {
                    Some(text) => messages.push(Message {
                        file: name.clone(),
                        line,
                        text,
                    }),
                    // a call whose message is computed (`r.note(&text)`) is not
                    // a literal here; it is listed rather than silently skipped
                    None => unreadable.push(format!("{name}:{line} {call}")),
                }
                at = start + call.len();
            }
        }
    }
    (messages, unreadable)
}

/// A backend may name a backend only when it also names the command that gets
/// there: "`par` is only supported by the C backend; run with `--backend c`".
fn names_a_layer_but_no_way_in(text: &str) -> bool {
    let layer = text.contains("the C backend")
        || text.contains("Cranelift")
        || text.contains("native backend");
    layer && !text.contains("--backend")
}

fn leaks_a_symbol(text: &str) -> bool {
    [
        "midad_cmd_",
        "midad_program_main",
        "midad_state_",
        "ExprKind",
        "NativeError",
        "Unsupported(",
        "Ty::",
    ]
    .iter()
    .any(|needle| text.contains(needle))
}

fn is_welded(text: &str) -> bool {
    text.contains("is not supported there")
        || text.contains("in native subset: ")
        || text.contains(") (")
        || text.contains("\n ")
}

fn report(bad: &[&Message]) -> String {
    bad.iter()
        .map(|m| format!("{}:{}\n  {}", m.file, m.line, m.text))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_collector_reads_the_message_surface() {
    let (messages, unreadable) = collect();
    // A scanner that stops matching collects nothing and every property below
    // passes for the wrong reason, so the size of the set is asserted too.
    assert!(
        messages.len() > 120,
        "collected only {} messages; the collector is broken (unreadable call sites: {:?})",
        messages.len(),
        unreadable
    );
    assert!(
        messages.iter().any(|m| m.file == "main.rs"),
        "no message collected from main.rs"
    );
    assert!(
        messages.iter().any(|m| m.file == "build.rs"),
        "no message collected from c_backend/build.rs"
    );
    println!("collected {} messages, {} computed call sites", messages.len(), unreadable.len());
}

#[test]
fn no_message_names_a_layer_without_the_way_in() {
    let (messages, _) = collect();
    let bad: Vec<&Message> = messages
        .iter()
        .filter(|m| m.file != "main.rs")
        .filter(|m| names_a_layer_but_no_way_in(&m.text))
        .collect();
    assert!(
        bad.is_empty(),
        "a backend message names a backend the caller already named:\n{}",
        report(&bad)
    );
}

#[test]
fn no_message_leaks_an_internal_symbol() {
    let (messages, _) = collect();
    let bad: Vec<&Message> = messages.iter().filter(|m| leaks_a_symbol(&m.text)).collect();
    assert!(bad.is_empty(), "an internal symbol is in a message:\n{}", report(&bad));
}

#[test]
fn no_message_welds_two_clauses_or_keeps_a_line_wrap() {
    let (messages, _) = collect();
    let bad: Vec<&Message> = messages.iter().filter(|m| is_welded(&m.text)).collect();
    assert!(
        bad.is_empty(),
        "a message welds two clauses or carries a wrap:\n{}",
        report(&bad)
    );
}
