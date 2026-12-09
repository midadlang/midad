#![allow(clippy::expect_used)]

//! The server, started the way an editor starts it: a process, a pipe, and the
//! messages the protocol defines. Every assertion is made against what the
//! server actually wrote on stdout.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

struct Server {
    child: Child,
    stdin: ChildStdin,
    incoming: Receiver<Value>,
}

impl Server {
    fn start() -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_midad-lsp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("start midad-lsp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Some(message) = read_frame(&mut reader) {
                if tx.send(message).is_err() {
                    return;
                }
            }
        });
        Server { child, stdin, incoming: rx }
    }

    fn send(&mut self, message: Value) {
        let body = message.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).expect("write a frame");
        self.stdin.flush().expect("flush");
    }

    fn next(&self) -> Value {
        self.incoming.recv_timeout(Duration::from_secs(60)).expect("a message from the server")
    }

    /// The next publication of diagnostics, whatever file it is for.
    fn published(&self) -> Value {
        loop {
            let message = self.next();
            if message["method"] == json!("textDocument/publishDiagnostics") {
                return message["params"].clone();
            }
        }
    }

    fn initialize(&mut self) -> Value {
        self.send(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "processId": std::process::id(), "rootUri": Value::Null, "capabilities": {} },
        }));
        let answer = self.next();
        assert_eq!(answer["id"], json!(1), "the initialize answer carries the request's id");
        self.send(json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }));
        answer["result"].clone()
    }

    fn open(&mut self, uri: &str, text: &str) {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": { "textDocument": { "uri": uri, "languageId": "midad", "version": 1, "text": text } },
        }));
    }

    fn change(&mut self, uri: &str, version: i64, text: &str) {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri, "version": version },
                "contentChanges": [{ "text": text }],
            },
        }));
    }

    fn close(&mut self, uri: &str) {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didClose",
            "params": { "textDocument": { "uri": uri } },
        }));
    }

    /// `shutdown` then `exit`, and the exit status the specification asks for.
    fn stop(mut self) {
        self.send(json!({ "jsonrpc": "2.0", "id": 99, "method": "shutdown", "params": Value::Null }));
        let answer = self.next();
        assert_eq!(answer["id"], json!(99));
        assert_eq!(answer["result"], Value::Null, "shutdown answers null");
        self.send(json!({ "jsonrpc": "2.0", "method": "exit" }));
        let status = self.child.wait().expect("the server exits");
        assert!(status.success(), "exit after shutdown is 0, got {status:?}");
    }
}

fn read_frame(reader: &mut impl BufRead) -> Option<Value> {
    let mut len: Option<usize> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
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
    let mut body = vec![0u8; len?];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn uri_of(path: &Path) -> String {
    format!("file://{}", path.display())
}

/// A directory of this test's own, so two tests cannot see each other's files.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("midad-lsp-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

fn write(dir: &Path, rel: &str, body: &str) -> PathBuf {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("a directory for the file");
    }
    std::fs::write(&path, body).expect("write the file");
    path
}

/// Line 9 is `let c = a + b;`, and the checker points at `a + b`: columns 9 to
/// 14 of the file, one-based.
const BAD: &str = "---\nmidad: \"0.1\"\nmodule: app\n---\n\n```exec\nlet a = 1;\nlet b = \"two\";\nlet c = a + b;\nprint(str(c));\n```\n";
const GOOD: &str = "---\nmidad: \"0.1\"\nmodule: app\n---\n\n```exec\nlet a = 1;\nlet b = \"two\";\nlet c = str(a) + b;\nprint(c);\n```\n";

#[test]
fn initialize_advertises_what_the_server_does_and_nothing_else() {
    let mut server = Server::start();
    let result = server.initialize();
    assert_eq!(result["capabilities"]["textDocumentSync"]["change"], json!(1), "full document sync");
    assert_eq!(result["capabilities"]["textDocumentSync"]["openClose"], json!(true));
    assert_eq!(result["capabilities"]["positionEncoding"], json!("utf-16"));
    assert_eq!(result["serverInfo"]["name"], json!("midad-lsp"));
    assert_eq!(result["capabilities"]["completionProvider"], Value::Null, "no completion yet");
    assert_eq!(result["capabilities"]["hoverProvider"], Value::Null, "no hover yet");
    server.stop();
}

#[test]
fn a_type_error_is_published_with_its_code_range_and_severity() {
    let dir = scratch("type-error");
    let file = write(&dir, "app.md", BAD);
    let mut server = Server::start();
    server.initialize();

    server.open(&uri_of(&file), BAD);
    let published = server.published();
    assert_eq!(published["uri"], json!(uri_of(&file)));
    assert_eq!(published["version"], json!(1));
    let diagnostics = published["diagnostics"].as_array().expect("a list of diagnostics").clone();
    assert_eq!(diagnostics.len(), 1, "one error, and nothing else: {diagnostics:?}");
    let d = &diagnostics[0];
    assert_eq!(d["code"], json!("E0230"));
    assert_eq!(d["severity"], json!(1), "an error, not a warning");
    assert_eq!(d["source"], json!("midad"));
    let message = d["message"].as_str().expect("a message");
    assert!(message.contains("cannot combine number and string"), "the checker's own message: {message}");
    assert_eq!(d["range"]["start"], json!({ "line": 8, "character": 8 }));
    assert_eq!(d["range"]["end"], json!({ "line": 8, "character": 13 }));

    // The edit that fixes it clears the diagnostic: a list of none.
    server.change(&uri_of(&file), 2, GOOD);
    let published = server.published();
    assert_eq!(published["diagnostics"], json!([]));
    assert_eq!(published["version"], json!(2));

    // Closing the file clears it too, so a closed file keeps nothing on screen.
    server.open(&uri_of(&file), BAD);
    assert_eq!(server.published()["diagnostics"].as_array().map(Vec::len), Some(1));
    server.close(&uri_of(&file));
    let published = server.published();
    assert_eq!(published["uri"], json!(uri_of(&file)));
    assert_eq!(published["diagnostics"], json!([]));
    server.stop();
}

#[test]
fn an_unsaved_edit_is_checked_against_the_project_it_imports() {
    let dir = scratch("imports");
    write(
        &dir,
        "lib/helper.md",
        "---\nmidad: \"0.1\"\nmodule: helper\n---\n\n```fn\nfunction add(a: number, b: number): number {\n  return a + b;\n}\n```\n",
    );
    let entry = write(
        &dir,
        "main.md",
        "---\nmidad: \"0.1\"\nmodule: app\nimports:\n  - lib/helper.md\n---\n\n```exec\nlet total: number = helper.add(1, 2);\nprint(str(total));\n```\n",
    );
    // The buffer the editor holds calls the imported function and adds one type
    // error. The import must still resolve: a server that checked this buffer on
    // its own would report `helper` as an unknown name as well.
    let buffer = "---\nmidad: \"0.1\"\nmodule: app\nimports:\n  - lib/helper.md\n---\n\n```exec\nlet total: number = helper.add(1, 2);\nlet c = total + \"x\";\nprint(str(c));\n```\n";
    let mut server = Server::start();
    server.initialize();
    server.open(&uri_of(&entry), buffer);
    let published = server.published();
    let diagnostics = published["diagnostics"].as_array().expect("a list").clone();
    assert_eq!(diagnostics.len(), 1, "only the type error: {diagnostics:?}");
    assert_eq!(diagnostics[0]["code"], json!("E0230"));
    assert_eq!(diagnostics[0]["range"]["start"], json!({ "line": 9, "character": 8 }));
    assert_eq!(diagnostics[0]["range"]["end"], json!({ "line": 9, "character": 19 }));
    server.stop();
}

#[test]
fn a_position_is_counted_in_utf16_code_units_not_bytes() {
    let dir = scratch("utf16");
    // The four Arabic letters are 8 bytes and 4 UTF-16 units, so a byte column
    // would put the end of this range four columns too far right in an editor.
    let source = "---\nmidad: \"0.1\"\nmodule: app\n---\n\n```exec\nlet c = \"مداد\" + 1;\nprint(str(c));\n```\n";
    let file = write(&dir, "app.md", source);
    let mut server = Server::start();
    server.initialize();
    server.open(&uri_of(&file), source);
    let published = server.published();
    let diagnostics = published["diagnostics"].as_array().expect("a list").clone();
    assert_eq!(diagnostics.len(), 1, "one error: {diagnostics:?}");
    assert_eq!(diagnostics[0]["code"], json!("E0230"));
    // The checker's own columns are 9 to 23 in bytes; in UTF-16 units the same
    // span ends at 18.
    assert_eq!(diagnostics[0]["range"]["start"], json!({ "line": 6, "character": 8 }));
    assert_eq!(diagnostics[0]["range"]["end"], json!({ "line": 6, "character": 18 }));
    server.stop();
}
