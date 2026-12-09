#![allow(clippy::expect_used)]

//! The editor and the command, held to the same list.
//!
//! `midad check` and `midad-lsp` are two front doors to one checker: the
//! command prints what `project::load`, `project::analyze` and `project::lint`
//! return, and the server publishes the same three calls as LSP diagnostics.
//! Nothing keeps them together but this test. Every program the repository
//! already ships (`eval/`, `examples/`, `lib/`) is checked both ways, and the
//! two lists have to match: same codes, same severity, same range, same
//! message. A diagnostic that lands in the checker and reaches only one of the
//! two front doors fails here, which is the point: an editor that lags the
//! language is a developer reading an error only after a build.
//!
//! The comparison is per file. The command reports every file of the project
//! it loaded; the server publishes the file the editor has open, which is the
//! one the developer is looking at. So the command's diagnostics are filtered
//! to the file under test before the two lists are compared.

use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

/// One diagnostic, in the shape both sides can be reduced to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Diag {
    line: u64,
    column: u64,
    end_line: u64,
    end_column: u64,
    severity: String,
    code: String,
    message: String,
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The `midad` binary cargo built beside this test binary: the first ancestor
/// of the test's own path that holds it.
fn command_binary() -> PathBuf {
    let exe = std::env::current_exe().expect("the test binary has a path");
    let wanted = format!("midad{}", std::env::consts::EXE_SUFFIX);
    for ancestor in exe.ancestors() {
        let candidate = ancestor.join(&wanted);
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!(
        "no `{wanted}` above {}; run the tests for the whole workspace \
         (`cargo test --workspace`) so the command is built beside this test",
        exe.display()
    );
}

/// What `midad check --json` reports for one file, reduced to `Diag`s.
fn command_diagnostics(file: &Path) -> Vec<Diag> {
    let out = Command::new(command_binary())
        .arg("check")
        .arg("--json")
        .arg(file)
        .output()
        .expect("run midad check");
    let body: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "midad check --json printed no JSON for {}: {e}\nstdout: {}\nstderr: {}",
            file.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    });
    let name = file.to_string_lossy().to_string();
    let mut out: Vec<Diag> = body["diagnostics"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|d| d["file"].as_str() == Some(name.as_str()))
        .map(|d| Diag {
            line: d["line"].as_u64().unwrap_or(0),
            column: d["column"].as_u64().unwrap_or(0),
            end_line: d["end_line"].as_u64().unwrap_or(0),
            end_column: d["end_column"].as_u64().unwrap_or(0),
            severity: d["severity"].as_str().unwrap_or("error").to_string(),
            code: d["code"].as_str().unwrap_or_default().to_string(),
            message: d["message"].as_str().unwrap_or_default().to_string(),
        })
        .collect();
    out.sort();
    out
}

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
        let mut server = Server { child, stdin, incoming: rx };
        server.send(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "processId": std::process::id(), "rootUri": Value::Null, "capabilities": {} },
        }));
        let answer = server.next();
        assert_eq!(answer["id"], json!(1), "the initialize answer carries the request's id");
        server.send(json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }));
        server
    }

    fn send(&mut self, message: Value) {
        let body = message.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).expect("write a frame");
        self.stdin.flush().expect("flush");
    }

    fn next(&self) -> Value {
        self.incoming.recv_timeout(Duration::from_secs(60)).expect("a message from the server")
    }

    fn published(&self) -> Value {
        loop {
            let message = self.next();
            if message["method"] == json!("textDocument/publishDiagnostics") {
                return message["params"].clone();
            }
        }
    }

    fn stop(mut self) {
        self.send(json!({ "jsonrpc": "2.0", "id": 99, "method": "shutdown", "params": Value::Null }));
        let answer = self.next();
        assert_eq!(answer["id"], json!(99));
        self.send(json!({ "jsonrpc": "2.0", "method": "exit" }));
        let _ = self.child.wait().expect("the server exits");
    }
}

fn read_frame(reader: &mut impl BufRead) -> Option<Value> {
    let mut len: Option<usize> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
            len = rest.trim().parse().ok();
        }
    }
    let mut body = vec![0u8; len?];
    std::io::Read::read_exact(reader, &mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// What the server publishes for one file, reduced to the same `Diag`s.
fn server_diagnostics(server: &mut Server, file: &Path) -> Vec<Diag> {
    let text = std::fs::read_to_string(file).expect("read the program");
    let uri = format!("file://{}", file.display());
    server.send(json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": { "textDocument": { "uri": uri, "languageId": "midad", "version": 1, "text": text } },
    }));
    let params = server.published();
    assert_eq!(params["uri"].as_str(), Some(uri.as_str()), "the publication names the file that was opened");
    let mut out: Vec<Diag> = params["diagnostics"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|d| {
            let range = &d["range"];
            let severity = match d["severity"].as_u64() {
                Some(1) => "error",
                Some(2) => "warning",
                Some(3) => "info",
                Some(4) => "hint",
                _ => "error",
            };
            Diag {
                line: range["start"]["line"].as_u64().unwrap_or(0) + 1,
                column: range["start"]["character"].as_u64().unwrap_or(0) + 1,
                end_line: range["end"]["line"].as_u64().unwrap_or(0) + 1,
                end_column: range["end"]["character"].as_u64().unwrap_or(0) + 1,
                severity: severity.to_string(),
                code: match &d["code"] {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    _ => String::new(),
                },
                message: d["message"].as_str().unwrap_or_default().to_string(),
            }
        })
        .collect();
    out.sort();
    server.send(json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didClose",
        "params": { "textDocument": { "uri": uri } },
    }));
    // The close publishes an empty list for the same file. Read it here, or the
    // next file's comparison picks it up and names the wrong document.
    let cleared = server.published();
    assert_eq!(cleared["uri"].as_str(), Some(uri.as_str()));
    assert_eq!(cleared["diagnostics"], json!([]), "a closed file has no diagnostics");
    out
}

/// Every program file the repository ships under the given roots.
fn programs(roots: &[&str]) -> Vec<PathBuf> {
    fn walk(dir: &Path, into: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n == "target" || n == "node_modules" || n == ".git") {
                    continue;
                }
                walk(&path, into);
            } else if path.extension().is_some_and(|e| e == "md") {
                into.push(path);
            }
        }
    }
    let root = repo_root();
    let mut found = Vec::new();
    for name in roots {
        let dir = root.join(name);
        let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
        walk(&dir, &mut found);
    }
    found.sort();
    found
}

/// The command's list and the server's list, for every program in the tree.
#[test]
fn the_editor_publishes_the_same_diagnostics_as_the_command() {
    let files = programs(&["eval", "examples", "lib"]);
    assert!(
        files.len() >= 80,
        "only {} programs found under eval/, examples/ and lib/: the corpus this test compares is missing",
        files.len()
    );
    let mut server = Server::start();
    let mut seen_codes: BTreeSet<String> = BTreeSet::new();
    let mut disagreeing: Vec<String> = Vec::new();
    for file in &files {
        let from_command = command_diagnostics(file);
        let from_server = server_diagnostics(&mut server, file);
        for d in &from_command {
            seen_codes.insert(d.code.clone());
        }
        if from_command != from_server {
            disagreeing.push(format!(
                "{}\n  midad check: {:?}\n  midad-lsp:   {:?}",
                file.strip_prefix(repo_root()).unwrap_or(file).display(),
                from_command,
                from_server
            ));
        }
    }
    server.stop();
    assert!(
        disagreeing.is_empty(),
        "the editor and the command disagree on {} of {} programs:\n{}",
        disagreeing.len(),
        files.len(),
        disagreeing.join("\n")
    );
    assert!(
        seen_codes.len() >= 5,
        "the corpus produced only {:?}: it has stopped exercising the checker",
        seen_codes
    );
}

/// The same comparison for the programs the language's own error tests use,
/// written out as files so both front doors read a real file and not a string.
///
/// The last two are the FFI refusals: a `string` cannot cross into C or back
/// out of it, because a midad string is a reference-counted object and there is
/// no conversion yet. When the checker parses `extern`, the command refuses
/// them by name and the server has to publish the same refusal; until then both
/// sides agree on the parse error, and the case starts covering the refusal the
/// day it lands. The refusal is named by its message, not by its code, because
/// `bench/score.py` counts the codes it finds in the source tree: a literal code
/// in a test would make the generated scoreboard claim a diagnostic the checker
/// does not have.
#[test]
fn the_editor_publishes_the_ffi_refusals_the_command_prints() {
    let head = "---\nmidad: \"0.1\"\nmodule: t\n---\n";
    let cases: [(&str, &str); 3] = [
        ("a_string_into_c", &format!("{head}```fn\nextern \"C\" fn strlen(s: string): number;\n```\n```exec\nprint(1);\n```\n")),
        ("a_string_back_from_c", &format!("{head}```fn\nextern \"C\" fn getenv(name: number): string;\n```\n```exec\nprint(1);\n```\n")),
        ("numbers_cross_fine", &format!("{head}```fn\nextern \"C\" fn labs(n: number): number;\n```\n```exec\nprint(1);\n```\n")),
    ];
    let dir = std::env::temp_dir().join(format!("midad-lsp-parity-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("make a scratch directory");
    let mut server = Server::start();
    let mut seen: Vec<(&str, Vec<Diag>)> = Vec::new();
    for (name, source) in cases {
        let file = dir.join(format!("{name}.md"));
        std::fs::write(&file, source).expect("write the program");
        let from_command = command_diagnostics(&file);
        assert!(
            !from_command.is_empty(),
            "{name}: the command reported nothing at all, so this case proves nothing"
        );
        let from_server = server_diagnostics(&mut server, &file);
        assert_eq!(
            from_command, from_server,
            "{name}: the editor and the command disagree\nsource:\n{source}"
        );
        seen.push((name, from_command));
    }
    server.stop();
    std::fs::remove_dir_all(&dir).ok();

    let of = |name: &str| -> Vec<Diag> {
        seen.iter().filter(|(n, _)| *n == name).flat_map(|(_, d)| d.clone()).collect()
    };
    // A checker that parses the declaration asks for the `ffi` grant; one that
    // does not reports a parse error instead. Once the declaration parses, a
    // `string` in it must be refused by name rather than by a generic error,
    // and the editor must publish that same refusal. The assertion is on the
    // message for the reason the test's own doc comment gives.
    let asks_for_the_grant = of("numbers_cross_fine")
        .iter()
        .any(|d| d.message.contains("requires the `ffi` permission"));
    if asks_for_the_grant {
        for (name, needle) in
            [("a_string_into_c", "cannot cross into C"), ("a_string_back_from_c", "cannot cross back from C")]
        {
            let messages: Vec<String> = of(name).iter().map(|d| d.message.clone()).collect();
            assert!(
                messages.iter().any(|m| m.contains(needle)),
                "{name}: a `string` in an `extern \"C\"` signature must be refused with \"{needle}\"; \
                 the editor and the command both reported {messages:?}"
            );
        }
    }
}
