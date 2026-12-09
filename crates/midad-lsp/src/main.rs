//! `midad-lsp`: the midad language server, speaking LSP over stdio.
//!
//! One job in this pass: the diagnostics `midad check` already computes,
//! published for the file the editor is looking at. On `initialize` the server
//! advertises full-document sync; on `didOpen` and `didChange` it checks the
//! buffer the editor holds and publishes the diagnostics; on `didClose` it
//! clears them. Nothing else: no completion, no hover, no code actions, no
//! formatting.
//!
//! The checker is the library, not the binary. `diagnose` calls the same three
//! functions `midad check` calls, so the server publishes what the command
//! reports without spawning a process on every keystroke and without a second
//! implementation of the checker that could drift from the first.
#![deny(clippy::unwrap_used, clippy::expect_used)]

mod diagnose;

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

/// One file the editor has open, as the editor last sent it.
struct Open {
    path: PathBuf,
    text: String,
}

fn main() -> io::Result<()> {
    let stdin = io::stdin();
    let mut input = BufReader::new(stdin.lock());
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut open: HashMap<String, Open> = HashMap::new();
    let mut asked_to_shutdown = false;
    while let Some(body) = read_frame(&mut input)? {
        // A body that is not JSON cannot be answered: the protocol gives no id
        // to answer it with. Dropping it is what the specification asks for.
        let Ok(msg) = serde_json::from_str::<Value>(&body) else { continue };
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or_default().to_string();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        match method.as_str() {
            "initialize" => reply(&mut out, id, initialize())?,
            // The client's acknowledgement, and three notifications this server
            // has nothing to do with. A notification is never answered.
            "initialized" | "$/cancelRequest" | "workspace/didChangeConfiguration" | "workspace/didChangeWatchedFiles" => {}
            "shutdown" => {
                asked_to_shutdown = true;
                reply(&mut out, id, Value::Null)?;
            }
            "exit" => break,
            "textDocument/didOpen" => {
                let Some(doc) = params.get("textDocument") else { continue };
                let uri = text_of(doc, "uri");
                let text = text_of(doc, "text");
                let version = doc.get("version").and_then(Value::as_i64);
                if let Some(path) = path_from_uri(&uri) {
                    open.insert(uri.clone(), Open { path: path.clone(), text: text.clone() });
                    publish(&mut out, &uri, version, &path, &text)?;
                }
            }
            "textDocument/didChange" => {
                let Some(doc) = params.get("textDocument") else { continue };
                let uri = text_of(doc, "uri");
                let version = doc.get("version").and_then(Value::as_i64);
                // Full-document sync: the editor sends the whole buffer, and the
                // last change is the text to check. A range edit would have to
                // be applied to a copy before the checker could read it, and the
                // checker reads the whole program anyway.
                let Some(text) = params
                    .get("contentChanges")
                    .and_then(Value::as_array)
                    .and_then(|changes| changes.iter().filter_map(|c| c.get("text")).filter_map(Value::as_str).next_back())
                    .map(str::to_string)
                else {
                    continue;
                };
                if let Some(doc) = open.get_mut(&uri) {
                    doc.text = text;
                    let path = doc.path.clone();
                    let text = doc.text.clone();
                    publish(&mut out, &uri, version, &path, &text)?;
                }
            }
            "textDocument/didClose" => {
                let uri = params.get("textDocument").map(|d| text_of(d, "uri")).unwrap_or_default();
                open.remove(&uri);
                // An empty list is how a diagnostic stops being shown: nothing
                // else clears one, so a closed file keeps its errors on screen
                // until this is sent.
                write_frame(
                    &mut out,
                    &json!({
                        "jsonrpc": "2.0",
                        "method": "textDocument/publishDiagnostics",
                        "params": { "uri": uri, "diagnostics": [] },
                    }),
                )?;
            }
            // A request this server does not implement is answered as such, so
            // the client is not left waiting; an unknown notification is dropped.
            _ => {
                if id.is_some() {
                    reply_error(&mut out, id, -32601, &format!("midad-lsp does not implement `{method}`"))?;
                }
            }
        }
    }
    // The specification asks for a zero exit after `shutdown`, and a non-zero
    // one when the client leaves without it.
    std::process::exit(if asked_to_shutdown { 0 } else { 1 });
}

/// What the server can do, said once, at `initialize`.
fn initialize() -> Value {
    json!({
        "capabilities": {
            // `1` is full sync: every change carries the whole document.
            "textDocumentSync": { "openClose": true, "change": 1 },
            // Positions in the diagnostics are UTF-16 code units, which is the
            // protocol's default and the one every editor assumes.
            "positionEncoding": "utf-16"
        },
        "serverInfo": { "name": "midad-lsp", "version": env!("CARGO_PKG_VERSION") }
    })
}

fn publish(out: &mut impl Write, uri: &str, version: Option<i64>, path: &Path, text: &str) -> io::Result<()> {
    let diagnostics = diagnose::diagnostics(path, text);
    let mut params = json!({ "uri": uri, "diagnostics": diagnostics });
    if let Some(v) = version {
        if let Some(map) = params.as_object_mut() {
            map.insert("version".to_string(), json!(v));
        }
    }
    write_frame(
        out,
        &json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": params }),
    )
}

fn reply(out: &mut impl Write, id: Option<Value>, result: Value) -> io::Result<()> {
    let Some(id) = id else { return Ok(()) };
    write_frame(out, &json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn reply_error(out: &mut impl Write, id: Option<Value>, code: i64, message: &str) -> io::Result<()> {
    let Some(id) = id else { return Ok(()) };
    write_frame(out, &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }))
}

fn text_of(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// One `Content-Length`-framed message, or `None` at end of input.
fn read_frame(input: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut len: Option<usize> = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                len = value.trim().parse::<usize>().ok();
            }
        }
    }
    let Some(len) = len else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "a message with no Content-Length header"));
    };
    let mut body = vec![0u8; len];
    input.read_exact(&mut body)?;
    match String::from_utf8(body) {
        Ok(text) => Ok(Some(text)),
        Err(e) => Err(io::Error::new(io::ErrorKind::InvalidData, e)),
    }
}

fn write_frame(out: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = message.to_string();
    write!(out, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    out.flush()
}

/// The path an editor's `file://` URI names. A URI carries percent-encoded
/// bytes, and a path with a space in it is a path the editor will send one for.
fn path_from_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // `file:///home/you/app.md` leaves `/home/you/app.md`; `file://localhost/`
    // is the same file as `file:///`.
    let path = match rest.strip_prefix("localhost/") {
        Some(tail) => format!("/{tail}"),
        None => rest.to_string(),
    };
    Some(PathBuf::from(percent_decode(&path)))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
