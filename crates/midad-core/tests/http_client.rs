#![allow(clippy::expect_used)]
//! `http_get` talks to a local server in-process: status handling, redirects,
//! the `net` grant on every hop, and the body cap.
use midad_core::analyze;
use midad_core::runtime::Runtime;
use std::io::{Read, Write};
use std::net::TcpListener;

/// Serves `n` connections, answering by request path.
fn serve(n: usize) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = l.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for _ in 0..n {
            let Ok((mut s, _)) = l.accept() else { return };
            let mut buf = [0u8; 2048];
            let k = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..k]).to_string();
            let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
            let reply = match path.as_str() {
                "/ok" => "HTTP/1.1 200 OK\r\ncontent-length: 5\r\nconnection: close\r\n\r\nhello".to_string(),
                "/missing" => "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string(),
                "/rel" => "HTTP/1.1 302 Found\r\nlocation: /ok\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string(),
                "/out" => "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:1/x\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string(),
                _ => "HTTP/1.1 500 Oops\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string(),
            };
            let _ = s.write_all(reply.as_bytes());
        }
    });
    port
}

fn run(url: &str, net: &str) -> Result<String, String> {
    let src = format!("---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  net: [\"{net}\"]\n---\n```exec\nprint(unwrap_or(http_get(\"{url}\"), \"none\"));\n```\n");
    let (prog, d) = analyze(&src);
    assert!(d.iter().all(|d| d.is_warning()), "static errors: {d:?}");
    let prog = prog.ok_or("no program")?;
    let mut rt = Runtime::new(&prog).map_err(|e| e.message)?;
    rt.capture = Some(String::new());
    rt.fuel = 1_000_000;
    rt.run_main().map_err(|e| e.message)?;
    Ok(rt.capture.unwrap_or_default())
}

#[test]
fn a_200_returns_the_body_and_a_404_answers_none() {
    let port = serve(2);
    let net = format!("http://127.0.0.1:{port}");
    assert_eq!(run(&format!("{net}/ok"), &net), Ok("hello\n".to_string()));
    assert_eq!(run(&format!("{net}/missing"), &net), Ok("none\n".to_string()));
}

#[test]
fn a_root_relative_redirect_is_followed_inside_the_grant() {
    let port = serve(2);
    let net = format!("http://127.0.0.1:{port}");
    assert_eq!(run(&format!("{net}/rel"), &net), Ok("hello\n".to_string()));
}

#[test]
fn a_redirect_to_a_host_outside_the_grant_is_denied() {
    let port = serve(1);
    let net = format!("http://127.0.0.1:{port}");
    let out = run(&format!("{net}/out"), &net);
    assert!(out.is_err(), "{out:?}");
    assert!(out.err().unwrap_or_default().contains("denied"));
}

#[test]
fn a_dead_port_answers_none() {
    let net = "http://127.0.0.1:1";
    assert_eq!(run("http://127.0.0.1:1/x", net), Ok("none\n".to_string()));
}

/// Serves one connection, hands back the raw request it saw, and answers with
/// `reply`. The reader waits for the body the headers declare, so a POST's body
/// is in the capture and not just its first packet.
fn serve_capture(reply: &'static str) -> (u16, std::sync::mpsc::Receiver<String>) {
    let l = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = l.local_addr().expect("addr").port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let Ok((mut s, _)) = l.accept() else { return };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            let k = s.read(&mut chunk).unwrap_or(0);
            if k == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..k]);
            let text = String::from_utf8_lossy(&buf).to_string();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let want = head
                    .lines()
                    .find_map(|line| {
                        let lower = line.to_ascii_lowercase();
                        lower.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))
                    })
                    .unwrap_or(0);
                if body.len() >= want {
                    break;
                }
            }
        }
        let _ = tx.send(String::from_utf8_lossy(&buf).to_string());
        let _ = s.write_all(reply.as_bytes());
    });
    (port, rx)
}

fn run_post(url: &str, body: &str, ctype: &str, net: &str) -> Result<String, String> {
    let src = format!(
        "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  net: [\"{net}\"]\n---\n```exec\nprint(unwrap_or(http_post(\"{url}\", \"{body}\", \"{ctype}\"), \"none\"));\n```\n"
    );
    let (prog, d) = analyze(&src);
    assert!(d.iter().all(|d| d.is_warning()), "static errors: {d:?}");
    let prog = prog.ok_or("no program")?;
    let mut rt = Runtime::new(&prog).map_err(|e| e.message)?;
    rt.capture = Some(String::new());
    rt.fuel = 1_000_000;
    rt.run_main().map_err(|e| e.message)?;
    Ok(rt.capture.unwrap_or_default())
}

#[test]
fn a_post_carries_its_body_and_its_content_type() {
    let (port, seen) = serve_capture("HTTP/1.1 200 OK\r\ncontent-length: 7\r\nconnection: close\r\n\r\ncreated");
    let net = format!("http://127.0.0.1:{port}");
    let out = run_post(&format!("{net}/x"), "{{\\\"a\\\":1}}", "application/json", &net).expect("ran");
    assert_eq!(out, "created\n");
    let request = seen.recv_timeout(std::time::Duration::from_secs(5)).expect("a request arrived");
    assert!(request.starts_with("POST /x HTTP/1.1\r\n"), "{request}");
    assert!(request.to_ascii_lowercase().contains("content-type: application/json"), "{request}");
    assert!(request.ends_with("{\"a\":1}"), "{request}");
}

#[test]
fn a_redirect_to_a_post_answers_none_and_the_body_is_not_sent_again() {
    let (port, seen) = serve_capture("HTTP/1.1 302 Found\r\nlocation: /ok\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
    let net = format!("http://127.0.0.1:{port}");
    let out = run_post(&format!("{net}/x"), "body", "text/plain", &net).expect("ran");
    assert_eq!(out, "none\n");
    let first = seen.recv_timeout(std::time::Duration::from_secs(5)).expect("one request");
    assert!(first.starts_with("POST /x HTTP/1.1\r\n"), "{first}");
    assert!(seen.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "the redirect must not be followed");
}

#[test]
fn a_post_to_a_host_outside_the_grant_is_a_static_error() {
    // The `net` grant is the same one `http_get` consults, and the checker
    // refuses a literal target it does not cover before the program runs.
    let src = "---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  net: [\"http://127.0.0.1:1\"]\n---\n```exec\nprint(unwrap_or(http_post(\"http://example.com/x\", \"b\", \"text/plain\"), \"none\"));\n```\n";
    let (_prog, d) = analyze(src);
    let e = d.iter().find(|d| d.code == "E0300").expect("E0300");
    assert!(e.message.contains("http_post"), "{}", e.message);
    assert!(e.message.contains("`net`"), "{}", e.message);
}

#[test]
fn a_post_to_a_dead_port_answers_none() {
    assert_eq!(run_post("http://127.0.0.1:1/x", "b", "text/plain", "http://127.0.0.1:1"), Ok("none\n".to_string()));
}

/// A grant that ends in `/` is a prefix, and the checker promises exactly that
/// to a computed target: `"http://h:1/" + path` is accepted because the runtime
/// checks the URL it actually requests against the same grant (#54). Before the
/// fix this file checked green and then failed at run time with "denied".
#[test]
fn a_prefix_grant_covers_a_url_built_by_concatenation() {
    let port = serve(1);
    let net = format!("http://127.0.0.1:{port}/");
    let src = format!("---\nmdx: \"0.1\"\nmodule: t\npermissions:\n  net: [\"{net}\"]\n---\n```exec\nconst p = \"ok\";\nprint(unwrap_or(http_get(\"{net}\" + p), \"none\"));\n```\n");
    let (prog, d) = analyze(&src);
    assert!(d.iter().all(|d| d.is_warning()), "static errors: {d:?}");
    let prog = prog.expect("program");
    let mut rt = Runtime::new(&prog).expect("runtime");
    rt.capture = Some(String::new());
    rt.fuel = 1_000_000;
    if let Err(e) = rt.run_main() {
        panic!("run failed: {}", e.message);
    }
    assert_eq!(rt.capture.unwrap_or_default(), "hello\n");
}
