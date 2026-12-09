//! The checker, as an editor reads it.
//!
//! `midad check` makes three calls on the file it is given: `project::load`
//! (which resolves `imports:` and reads every file), `project::analyze` (which
//! parses and type-checks the merged program) and `project::lint` (the
//! structural advice: a module name that does not match its file, a handler
//! outside `routes/`). This module makes the same three calls and turns the
//! result into LSP diagnostics, so an editor shows what the command prints.
//!
//! Two things it does that the command does not have to:
//!
//! 1. The editor's buffer is what gets checked, not the bytes on disk. The
//!    project is loaded from disk (that is what resolves the imports) and the
//!    entry file's bytes are then replaced with the buffer, so an unsaved edit
//!    is checked against the real import graph instead of against a file that
//!    imports nothing. Without that step every `helper.add(x)` in a multi-file
//!    project would be reported as an unknown name.
//! 2. Positions are UTF-16 code units, which is what LSP means by `character`.
//!    The checker counts bytes, so a line holding Arabic is one column shorter
//!    per letter in its count than it is in an editor's.

use midad_core::project::{self, Sources};
use midad_core::Diagnostic;
use serde_json::{json, Value};
use std::path::Path;

/// Every diagnostic the checker reports for `path`, with the editor's `text` as
/// that file's contents. Diagnostics that belong to another file of the same
/// project are left out: the editor asked about one file, and publishes one
/// file's list.
pub fn diagnostics(path: &Path, text: &str) -> Vec<Value> {
    let (sources, found) = collect(path, text);
    let mut out = Vec::new();
    for d in &found {
        let (file, local) = sources.localize(d);
        let Some(entry) = sources.files.get(file) else { continue };
        if !same_file(&entry.path, path) {
            continue;
        }
        // The entry file's text is the buffer; every other file's text is the
        // bytes the loader read, which is what its spans point into.
        let file_text = if file == sources.entry { text } else { sources.text(file) };
        out.push(to_lsp(&sources, &local, file_text));
    }
    out
}

/// The project as the checker sees it, and everything it has to say.
fn collect(path: &Path, text: &str) -> (Sources, Vec<Diagnostic>) {
    // A file the editor has not saved yet has no imports to resolve and no
    // bytes on disk, so it is checked on its own.
    if !path.is_file() {
        let sources = Sources::from_single(path, text);
        let found = {
            let (_program, diags) = project::analyze(&sources);
            diags
        };
        return (sources, found);
    }
    let (sources, import_diags) = with_buffer(path, text);
    // An import that cannot be read stops the program before it is checked, and
    // `midad check` reports exactly those diagnostics and nothing else.
    if !import_diags.is_empty() {
        return (sources, import_diags);
    }
    let mut found = {
        let (_program, diags) = project::analyze(&sources);
        diags
    };
    found.extend(project::lint(&sources, &project::root_of(path)));
    (sources, found)
}

/// The project on disk with the entry file's bytes replaced by the buffer.
fn with_buffer(path: &Path, text: &str) -> (Sources, Vec<Diagnostic>) {
    let (mut sources, diags) = project::load(path);
    let Some(entry) = sources.files.get(sources.entry).map(|f| (f.start, f.end)) else {
        return (sources, diags);
    };
    let (start, end) = entry;
    let mut buffer = text.to_string();
    // The loader ends every file with a newline so one file's last line cannot
    // run into the next file's first. A buffer that does not end with one would
    // do exactly that once it is spliced in.
    if !buffer.ends_with('\n') {
        buffer.push('\n');
    }
    let shift = buffer.len() as isize - (end.saturating_sub(start)) as isize;
    sources.buf.replace_range(start..end, &buffer);
    let new_end = start + buffer.len();
    let entry_index = sources.entry;
    for (i, file) in sources.files.iter_mut().enumerate() {
        if i == entry_index {
            file.end = new_end;
        } else if file.start >= end {
            file.start = (file.start as isize + shift) as usize;
            file.end = (file.end as isize + shift) as usize;
        }
    }
    (sources, diags)
}

fn to_lsp(sources: &Sources, d: &Diagnostic, text: &str) -> Value {
    let (start_line, start_char) = position(text, d.start);
    let (end_line, end_char) = position(text, d.start.saturating_add(d.len));
    json!({
        "range": {
            "start": { "line": start_line, "character": start_char },
            "end": { "line": end_line, "character": end_char },
        },
        // 1 is an error, 2 a warning: the protocol's own order, and the same
        // split the checker makes.
        "severity": if d.is_warning() { 2 } else { 1 },
        "code": d.code,
        "source": "midad",
        // The message the checker wrote, with a module alias shown as the user
        // wrote it (`store.add`, not `store__add`).
        "message": sources.display(&d.message),
    })
}

/// A byte offset as LSP's zero-based line and UTF-16 `character`.
fn position(text: &str, offset: usize) -> (usize, usize) {
    let mut at = offset.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    let head = &text.as_bytes()[..at];
    let line = head.iter().filter(|b| **b == b'\n').count();
    let line_start = head.iter().rposition(|b| *b == b'\n').map(|p| p + 1).unwrap_or(0);
    let character = text.get(line_start..at).unwrap_or("").chars().map(char::len_utf16).sum();
    (line, character)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}
