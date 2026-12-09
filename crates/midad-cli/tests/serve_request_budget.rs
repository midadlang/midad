#![allow(clippy::expect_used)]
//! What one request may spend. The default is 2000 ms and 50,000,000 steps, and
//! a program that needs longer asks once at startup: `--request-budget <ms>` or
//! `request_budget_ms` under `[serve]` in `midad.toml`.
//!
//! The handler here is a loop long enough to pass the default budget and short
//! enough to finish well inside a raised one, so the three cases are the same
//! program: refused by default, completed with the flag, completed with the
//! manifest key and no flag.
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_midad")
}

struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The address the server actually bound, read back from the line it prints.
/// The child is given port 0 so the operating system picks the port, and the
/// child reports the one it got; asking for a free port first and handing the
/// number to a child leaves a window where another process takes it.
fn bound_addr(stderr_log: &std::path::Path) -> SocketAddr {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15) {
        if let Ok(text) = std::fs::read_to_string(stderr_log) {
            if let Some(rest) = text.split("listening on http://").nth(1) {
                if let Some(word) = rest.split_whitespace().next() {
                    if let Ok(addr) = word.parse::<SocketAddr>() {
                        return addr;
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!(
        "the server never said which address it bound; its stderr was: {}",
        std::fs::read_to_string(stderr_log).unwrap_or_default()
    );
}

fn wait_ready(addr: SocketAddr, within: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < within {
        if TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// Long enough to pass the default 50,000,000 steps whatever the profile:
/// a release build runs these iterations well inside two seconds, so the
/// length has to be chosen against the step budget, not the clock. With the
/// budget raised to 60 s (1,500,000,000 steps) it finishes either way.
const SLOW: u64 = 20_000_000;

fn program() -> String {
    format!(
        "---\nmidad: \"0.1\"\nmodule: t\npermissions:\n  listen: [\"127.0.0.1:0\"]\n---\n\n\
         ```route:GET /slow\nlet i = 0;\nlet s = 0;\nwhile (i < {SLOW}) {{\n  s = s + i;\n  i = i + 1;\n}}\n\
         return respond(200, {{\"s\": s}});\n```\n"
    )
}

/// Start the server on a program directory. `manifest` is written as
/// `midad.toml` when given, and `args` go on the command line after the path.
fn start(tag: &str, args: &[&str], manifest: Option<&str>) -> (Guard, SocketAddr) {
    let d: PathBuf = std::env::temp_dir().join(format!("midad-budget-{}-{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("temp dir");
    std::fs::write(d.join("main.md"), program()).expect("write program");
    if let Some(m) = manifest {
        std::fs::write(d.join("midad.toml"), m).expect("write manifest");
    }
    let errlog = d.join("stderr.log");
    let mut cmd = Command::new(bin());
    cmd.arg("run").arg(&d).args(args);
    let child = cmd
        .stdout(Stdio::null())
        .stderr(Stdio::from(std::fs::File::create(&errlog).expect("log file")))
        .spawn()
        .expect("spawn");
    let guard = Guard(child);
    let addr = bound_addr(&errlog);
    assert!(wait_ready(addr, Duration::from_secs(15)), "the server never accepted a connection");
    (guard, addr)
}

fn get(addr: SocketAddr, path: &str, wait: Duration) -> String {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("connect");
    s.set_read_timeout(Some(wait)).expect("timeout");
    let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).expect("write");
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

/// The default is unchanged: a handler this long is stopped, and the answer
/// says which budget ran out. Which one that is depends on the build: a debug
/// build reaches the two seconds first, a release build runs the same loop fast
/// enough to hit the 50,000,000 steps first, and both are the default working.
#[test]
fn the_default_budget_still_stops_a_slow_handler() {
    let (_g, addr) = start("default", &[], None);
    let out = get(addr, "/slow", Duration::from_secs(20));
    assert!(out.starts_with("HTTP/1.1 500"), "{out}");
    assert!(out.contains("budget exhausted"), "{out}");
}

/// The flag raises the clock, and the steps go up with it: the same handler
/// finishes and answers with the value it computed.
#[test]
fn the_flag_lets_the_same_handler_finish() {
    let (_g, addr) = start("flag", &["--request-budget", "60000"], None);
    let out = get(addr, "/slow", Duration::from_secs(60));
    assert!(out.starts_with("HTTP/1.1 200"), "{out}");
    let sum = SLOW * (SLOW - 1) / 2;
    assert!(out.contains(&format!("{sum}")), "{out}");
}

/// The manifest key does the same with no flag, which is what a served program
/// needs: the budget belongs to the program, not to the command someone typed.
#[test]
fn the_manifest_key_raises_it_without_a_flag() {
    let (_g, addr) = start("manifest", &[], Some("[project]\nentry = \"main.md\"\n\n[serve]\nrequest_budget_ms = 60000\n"));
    let out = get(addr, "/slow", Duration::from_secs(60));
    assert!(out.starts_with("HTTP/1.1 200"), "{out}");
    let sum = SLOW * (SLOW - 1) / 2;
    assert!(out.contains(&format!("{sum}")), "{out}");
}
