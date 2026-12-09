use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header;
use hyper::service::service_fn;
use hyper::StatusCode;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use midad_core::runtime::{Key, Runtime, Value};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The interpreters that answer requests. A program with no `state:` keeps
/// nothing between requests, so any number of identical interpreters can
/// answer at once (one per core); a program with state has exactly one, which
/// is the only way every request sees the same state.
pub struct Pool {
    slots: Vec<tokio::sync::Mutex<Runtime<'static>>>,
    next: std::sync::atomic::AtomicUsize,
}

impl Pool {
    fn try_lock(&self) -> Option<tokio::sync::MutexGuard<'_, Runtime<'static>>> {
        let n = self.slots.len();
        let start = self.next.fetch_add(1, Ordering::Relaxed);
        (0..n).find_map(|i| self.slots[(start + i) % n].try_lock().ok())
    }
}

type Shared = Arc<Pool>;
type Reply = Response<Full<Bytes>>;

use midad_core::runtime::REQUEST_FUEL;
/// What one request gets by default, in milliseconds. A program that needs
/// longer asks once, at startup: `--request-budget <ms>` or
/// `request_budget_ms` under `[serve]` in `midad.toml`. The default is
/// deliberate: a route that runs for two seconds is a route that should have
/// been a job, and nothing changes for a program that does not ask.
pub(crate) const REQUEST_BUDGET_MS: u64 = 2000;

/// What one request may spend: a wall clock and the step allowance that goes
/// with it. The interpreter's guard and a compiled handler's own budget are
/// handed the same pair, so the two paths stop on the same rule.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RequestBudget {
    pub(crate) ms: u64,
    pub(crate) fuel: u64,
}

impl Default for RequestBudget {
    fn default() -> Self {
        Self { ms: REQUEST_BUDGET_MS, fuel: REQUEST_FUEL }
    }
}

impl RequestBudget {
    /// A budget of `ms` milliseconds and the steps that go with it. The default
    /// pair is 2000 ms and 50,000,000 steps, which is 25,000 steps per
    /// millisecond; raising the clock raises the steps in the same proportion,
    /// because a handler allowed ten seconds and stopped at fifty million steps
    /// would hit exactly the wall it asked to have lifted. The floor of one
    /// million steps keeps a tiny budget from failing a handler before it starts.
    pub(crate) fn from_ms(ms: u64) -> Self {
        let ms = ms.max(1);
        let fuel = ms.saturating_mul(REQUEST_FUEL / REQUEST_BUDGET_MS).max(1_000_000);
        Self { ms, fuel }
    }
    fn duration(self) -> Duration {
        Duration::from_millis(self.ms)
    }
}
/// How long a request may wait for the runtime before it is refused.
const QUEUE_WAIT: Duration = Duration::from_secs(5);
/// A handler slower than this means the program does real work, so requests go
/// back through the blocking pool: a slow route must not hold the only worker.
const SLOW_HANDLER: Duration = Duration::from_millis(1);
/// How many requests keep using the pool after a slow handler was seen.
const SLOW_COOLDOWN: u32 = 1000;

/// Limits on a query string and on a form body. A request over them is a 400,
/// not a slow parse: the names and values end up as map keys and strings.
const MAX_QUERY_BYTES: usize = 8192;
const MAX_QUERY_PAIRS: usize = 128;
const MAX_FORM_PAIRS: usize = 1024;
const MAX_FIELD_NAME: usize = 256;
const MAX_QUERY_VALUE: usize = 4096;

/// Decodes `+` and `%XX`. A `%` that is not followed by two hex digits, or a
/// result that is not UTF-8, is an error: guessing what the client meant is how
/// two layers end up reading one request two ways.
fn pct_decode(s: &str) -> Result<String, &'static str> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let h = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()));
                match h.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(v) => {
                        out.push(v);
                        i += 2;
                    }
                    None => return Err("malformed percent escape"),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).map_err(|_| "percent escapes are not valid UTF-8")
}

/// `a=1&b=2` as a map. A repeated name keeps the last value, a name with no
/// `=` is an empty string.
fn parse_pairs(text: &str, max_pairs: usize, max_value: usize) -> Result<BTreeMap<Key, Value>, &'static str> {
    let mut m = BTreeMap::new();
    let mut n = 0;
    for kv in text.split('&').filter(|s| !s.is_empty()) {
        n += 1;
        if n > max_pairs {
            return Err("too many fields");
        }
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        if k.len() > MAX_FIELD_NAME * 3 || v.len() > max_value * 3 {
            return Err("field too long");
        }
        let (k, v) = (pct_decode(k)?, pct_decode(v)?);
        if k.len() > MAX_FIELD_NAME || v.len() > max_value {
            return Err("field too long");
        }
        m.insert(Key::from(k), Value::Str(v));
    }
    Ok(m)
}

fn bad_request(why: &str) -> Reply {
    json_response(400, &Value::Map(Arc::new(BTreeMap::from([("error".into(), Value::Str(format!("bad request: {why}")))]))))
}

fn json_response(status: u16, body: &Value) -> Reply {
    json_text_response(status, body.to_json_string())
}

fn json_text_response(status: u16, text: String) -> Reply {
    let mut r = Response::new(Full::new(Bytes::from(text)));
    *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    r.headers_mut().insert(header::CONTENT_TYPE, header::HeaderValue::from_static("application/json"));
    r
}

/// The JSON body for a request the server could not run.
fn error_response(code: u16) -> Reply {
    let msg = if code == 503 { "server busy" } else { "route failed" };
    json_response(code, &Value::Map(Arc::new(BTreeMap::from([("error".into(), Value::Str(msg.to_string()))]))))
}

fn text_response(status: u16, body: Bytes, content_type: &'static str) -> Reply {
    let mut r = Response::new(Full::new(body));
    *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    r.headers_mut().insert(header::CONTENT_TYPE, header::HeaderValue::from_static(content_type));
    r
}

/// A file from the static directory.
///
/// It carries a marker that `harden` removes: the program did not write this
/// document, so a policy that forbids inline script could break a page midad had
/// no part in. Everything midad renders gets the policy; a file it merely hands
/// over does not.
fn static_response(status: u16, body: Bytes, content_type: &'static str) -> Reply {
    let mut r = text_response(status, body, content_type);
    r.headers_mut().insert("x-midad-static", header::HeaderValue::from_static("1"));
    r
}

/// An HTML form's body (`application/x-www-form-urlencoded`) as a map.
///
/// Without this a form submission had nowhere to go: every non-empty body was
/// parsed as JSON, so a plain `<form method="post">` answered 400 "invalid JSON
/// body". A repeated name keeps the last value, the same rule the query string
/// uses, and a name with no `=` is an empty string, as in the query string.
fn form_body(bytes: &[u8]) -> Result<Value, &'static str> {
    let text = std::str::from_utf8(bytes).map_err(|_| "form body is not valid UTF-8")?;
    Ok(Value::Map(Arc::new(parse_pairs(text, MAX_FORM_PAIRS, 1 << 20)?)))
}

/// The media type of a `content-type` header, lowercased and without its
/// parameters: `application/x-www-form-urlencoded; charset=utf-8` is a form.
fn media_type(headers: &BTreeMap<Key, Value>) -> String {
    match headers.get("content-type") {
        Some(Value::Str(s)) => s.split(';').next().unwrap_or("").trim().to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// The most a request body may be. Named because it is the number a route's
/// upload cap is really made of: the reader answers 413 past it before a
/// program sees anything, so a part larger than this never reaches `upload`.
const MAX_BODY_BYTES: usize = 1 << 20;

/// A `multipart/form-data` body, split into the fields a form would have sent
/// and the file parts, whose bytes cannot travel as a string.
///
/// A text field lands in the map exactly as a urlencoded field would. A file
/// part lands as its own map: `filename`, `content_type`, `size`, and `part`,
/// the handle `upload` takes. The bytes are stored under `epoch`, which the
/// caller drops once the response is sent, so the handle cannot outlive the
/// request that produced it.
fn multipart_body(bytes: &[u8], headers: &BTreeMap<Key, Value>, epoch: u64) -> Result<Value, &'static str> {
    let content_type = match headers.get("content-type") {
        Some(Value::Str(s)) => s.clone(),
        _ => return Err("multipart body without a content-type"),
    };
    let boundary = match content_type.split(';').find_map(|p| p.trim().strip_prefix("boundary=")) {
        Some(b) => b.trim().trim_matches('"').to_string(),
        None => return Err("multipart/form-data without a boundary"),
    };
    if boundary.is_empty() || boundary.len() > 70 {
        return Err("multipart boundary is empty or longer than 70 bytes");
    }
    let delimiter = format!("--{boundary}");
    let mut fields: BTreeMap<Key, Value> = BTreeMap::new();
    let mut rest = bytes;
    let mut index: u64 = 0;
    let mut seen = false;
    while let Some(at) = find_bytes(rest, delimiter.as_bytes()) {
        seen = true;
        let after = &rest[at + delimiter.len()..];
        // Two dashes right after a delimiter close the body.
        if after.starts_with(b"--") {
            break;
        }
        let after = after.strip_prefix(b"\r\n").unwrap_or(after);
        let head_end = match find_bytes(after, b"\r\n\r\n") {
            Some(i) => i,
            None => return Err("multipart part without a header block"),
        };
        let head = std::str::from_utf8(&after[..head_end]).map_err(|_| "multipart part headers are not UTF-8")?;
        let content = &after[head_end + 4..];
        let next = match find_bytes(content, delimiter.as_bytes()) {
            Some(i) => i,
            None => return Err("multipart part with no closing delimiter"),
        };
        let end = if next >= 2 && &content[next - 2..next] == b"\r\n" { next - 2 } else { next };
        let data = &content[..end];

        let mut name = String::new();
        let mut filename: Option<String> = None;
        let mut part_type = "application/octet-stream".to_string();
        for line in head.split("\r\n") {
            let lower = line.to_ascii_lowercase();
            if let Some(value) = lower.strip_prefix("content-disposition:") {
                // The header is re-read from the original line so the case of a
                // filename survives; the lowercased copy is only for matching.
                let original = &line[line.len() - value.len()..];
                for piece in original.split(';').skip(1) {
                    let piece = piece.trim();
                    if let Some(v) = piece.strip_prefix("name=") {
                        name = v.trim().trim_matches('"').to_string();
                    } else if let Some(v) = piece.strip_prefix("filename=") {
                        filename = Some(v.trim().trim_matches('"').to_string());
                    }
                }
            } else if let Some(value) = lower.strip_prefix("content-type:") {
                let original = &line[line.len() - value.len()..];
                part_type = original.trim().to_string();
            }
        }
        if name.is_empty() {
            return Err("multipart part without a name");
        }
        match filename {
            None => {
                let text = std::str::from_utf8(data).map_err(|_| "multipart field is not valid UTF-8")?;
                fields.insert(Key::from(name.as_str()), Value::Str(text.to_string()));
            }
            Some(file) => {
                let handle = midad_core::uploads::put(epoch, index, data.to_vec());
                index += 1;
                let mut part: BTreeMap<Key, Value> = BTreeMap::new();
                part.insert(Key::from("filename"), Value::Str(file));
                part.insert(Key::from("content_type"), Value::Str(part_type));
                part.insert(Key::from("size"), Value::Int(data.len() as i64));
                part.insert(Key::from("part"), Value::Int(handle));
                fields.insert(Key::from(name.as_str()), Value::Map(Arc::new(part)));
            }
        }
        rest = &content[next..];
    }
    if !seen {
        return Err("multipart body has no part delimited by the boundary in its header");
    }
    Ok(Value::Map(Arc::new(fields)))
}

/// The first offset of `needle` in `hay`, or None.
fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

async fn handler(state: AppState, req: Request<Incoming>) -> Reply {
    let rt: Shared = state.rt.clone();
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    // HEAD runs a GET route (hyper drops the body of the reply) unless the
    // program declares its own HEAD route.
    let method = if method == "HEAD" && !state.routes.matches("HEAD", &path) && state.routes.matches("GET", &path) { "GET".to_string() } else { method };
    let query = match req.uri().query() {
        None => BTreeMap::new(),
        Some(q) if q.len() > MAX_QUERY_BYTES => return bad_request("query string too long"),
        Some(q) => match parse_pairs(q, MAX_QUERY_PAIRS, MAX_QUERY_VALUE) {
            Ok(m) => m,
            Err(why) => return bad_request(why),
        },
    };
    let mut headers = BTreeMap::new();
    for (k, v) in req.headers().iter() {
        if let Ok(v) = v.to_str() {
            headers.insert(Key::from(k.as_str()), Value::Str(v.to_string()));
        }
    }
    // A request that no route claims and that names a file is answered from
    // disk without touching the interpreter, so static files do not queue
    // behind a route that is busy.
    if state.static_root.is_some() && matches!(method.as_str(), "GET" | "HEAD") && !state.routes.matches(&method, &path) {
        if let Some(root) = state.static_root.as_deref() {
            if let Some((bytes, ct)) = read_static(root, &path) {
                let body = if method == "HEAD" { Bytes::new() } else { Bytes::from(bytes) };
                return static_response(200, body, ct);
            }
        }
    }
    let timing = std::env::var_os("MX_TIMING").is_some();
    let t_read = Instant::now();
    let bytes = match Limited::new(req.into_body(), MAX_BODY_BYTES).collect().await {
        Ok(c) => c.to_bytes(),
        Err(_) => return error_response(413),
    };
    if timing {
        eprintln!("mx-timing: read {} bytes in {:?}", bytes.len(), t_read.elapsed());
    }
    // A compiled handler reads the body's bytes itself, so the parse here is
    // skipped for it. If the compiled path declines, `handle_raw` parses the
    // bytes before the interpreter sees the request, so nothing is lost.
    let body_deferred = !bytes.is_empty()
        && state.routes.native_matches(&method, &path)
        && matches!(media_type(&headers).as_str(), "" | "application/json");
    // Set when the body carried file parts: the epoch those parts live under,
    // dropped as soon as the response exists.
    let mut upload_epoch: Option<u64> = None;
    let body = if bytes.is_empty() || body_deferred {
        Value::Null
    } else if media_type(&headers) == "application/x-www-form-urlencoded" {
        // An HTML form posts this, with no JavaScript involved.
        match form_body(&bytes) {
            Ok(v) => v,
            Err(why) => return bad_request(why),
        }
    } else if media_type(&headers) == "multipart/form-data" {
        // A form with a file in it. The parts go into the upload table under
        // this request's epoch, and the epoch is dropped once the response is
        // built, so a handle cannot outlive the request that carried it.
        let epoch = midad_core::uploads::new_epoch();
        match multipart_body(&bytes, &headers, epoch) {
            Ok(v) => {
                upload_epoch = Some(epoch);
                v
            }
            Err(why) => {
                midad_core::uploads::drop_epoch(epoch);
                return bad_request(why);
            }
        }
    } else {
        match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(j) => Value::from_json(&j),
            Err(_) => {
                return json_response(
                    400,
                    &Value::Map(Arc::new(BTreeMap::from([("error".into(),
                        Value::Str(if media_type(&headers) == "application/json" {
                            "invalid JSON body".to_string()
                        } else {
                            // Naming the types is the point: a client that sent
                            // `multipart/form-data` or `text/plain` learns what
                            // the server does read.
                            "invalid JSON body: send `content-type: application/json` or `application/x-www-form-urlencoded`".to_string()
                        }),
                    )]))),
                )
            }
        }
    };
    // A route body is synchronous and CPU-bound, and one shared interpreter
    // means handlers run one at a time. There are two ways to get there:
    //
    //   inline  the interpreter is free, so the handler runs on this task.
    //           That saves the thread hop, which measured 4.2 to 5.0 us of CPU
    //           per request here - 28% of the whole request.
    //   pool    the interpreter is busy, or the program has already shown a
    //           handler slower than SLOW_HANDLER. The wait and the call go to
    //           the blocking pool, so the runtime keeps accepting connections
    //           and serving static files. Before that, one slow route stopped
    //           the whole server on a one-core box: a static file took 433 ms
    //           behind a 481 ms route, because the only worker thread was
    //           inside the interpreter.
    let t_disp = Instant::now();
    let resp = if state.slow.load(Ordering::Relaxed) == 0 {
        match rt.try_lock() {
            Some(mut guard) => {
                let started = Instant::now();
                guard.fuel = state.budget.fuel;
                guard.deadline = Some(started + state.budget.duration());
                let r = guard.handle_raw(&method, &path, query, headers, body, &bytes);
                drop(guard);
                if started.elapsed() > SLOW_HANDLER {
                    state.slow.store(SLOW_COOLDOWN, Ordering::Relaxed);
                }
                r
            }
            None => match in_pool(rt.clone(), PoolRequest { method: method.clone(), path: path.clone(), query, headers, body, raw: bytes.clone() }, Arc::clone(&state.slow), state.budget).await {
                Ok(r) => r,
                Err(code) => return error_response(code),
            },
        }
    } else {
        state.slow.fetch_sub(1, Ordering::Relaxed);
        match in_pool(rt.clone(), PoolRequest { method: method.clone(), path: path.clone(), query, headers, body, raw: bytes.clone() }, Arc::clone(&state.slow), state.budget).await {
            Ok(r) => r,
            Err(code) => return error_response(code),
        }
    };
    if timing {
        eprintln!("mx-timing: dispatch {:?}", t_disp.elapsed());
    }
    // The response exists, so the parts it may have written are done with: a
    // handle from this request names nothing from here on.
    if let Some(epoch) = upload_epoch {
        midad_core::uploads::drop_epoch(epoch);
    }
    // a route can ask for a non-JSON body (respond_html sets this);
    // everything else stays JSON
    let extra_headers = resp.headers.clone();
    if let Some(ct) = resp.content_type.clone() {
        let text = match (&resp.body_json, &resp.body) {
            (Some(j), _) => j.clone(),
            (None, Value::Str(s)) => s.clone(),
            (None, other) => other.to_json_string(),
        };
        let mut r = Response::new(Full::new(Bytes::from(text)));
        *r.status_mut() = StatusCode::from_u16(u16::try_from(resp.status).unwrap_or(500))
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        if let Ok(v) = header::HeaderValue::from_str(&ct) {
            r.headers_mut().insert(header::CONTENT_TYPE, v);
        }
        for (k, v) in &extra_headers {
            if k.eq_ignore_ascii_case("content-type") {
                continue;
            }
            if let (Ok(name), Ok(val)) = (header::HeaderName::from_bytes(k.as_bytes()), header::HeaderValue::from_str(v)) {
                r.headers_mut().insert(name, val);
            }
        }
        return r;
    }
    // nothing matched: serve a static file if the program declared a directory
    if resp.not_found {
        if let (Some(root), "GET" | "HEAD") = (state.static_root.as_deref(), method.as_str()) {
            if let Some((bytes, ct)) = read_static(root, &path) {
                let body = if method == "HEAD" { Bytes::new() } else { Bytes::from(bytes) };
                return static_response(200, body, ct);
            }
        }
    }
    let status = u16::try_from(resp.status).unwrap_or(500);
    let mut r = match resp.body_json {
        Some(j) => json_text_response(status, j),
        None => json_response(status, &resp.body),
    };
    for (k, v) in &resp.headers {
        if k.eq_ignore_ascii_case("content-type") {
            continue;
        }
        if let (Ok(name), Ok(val)) = (header::HeaderName::from_bytes(k.as_bytes()), header::HeaderValue::from_str(v)) {
            r.headers_mut().insert(name, val);
        }
    }
    r
}

/// Run one request through the blocking pool: wait for the interpreter there,
/// then call it. Used when the interpreter is busy or when the program does
/// slow work, so a long handler never holds an async worker.
struct PoolRequest {
    method: String,
    path: String,
    query: BTreeMap<Key, Value>,
    headers: BTreeMap<Key, Value>,
    body: Value,
    raw: Bytes,
}

async fn in_pool(rt: Shared, req: PoolRequest, slow: Arc<AtomicU32>, budget: RequestBudget) -> Result<midad_core::runtime::Response, u16> {
    let PoolRequest { method, path, query, headers, body, raw } = req;
    let job = tokio::task::spawn_blocking(move || {
        let queued = Instant::now();
        let mut guard = loop {
            match rt.try_lock() {
                Some(g) => break g,
                None if queued.elapsed() >= QUEUE_WAIT => return None,
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        };
        let started = Instant::now();
        guard.fuel = budget.fuel;
        guard.deadline = Some(started + budget.duration());
        let r = guard.handle_raw(&method, &path, query, headers, body, &raw);
        // A program that is slow in the pool stays in the pool: re-arming here
        // is what keeps a slow route from coming back inline every so often to
        // stall the only worker again.
        Some((r, started.elapsed() > SLOW_HANDLER))
    });
    match job.await {
        Ok(Some((r, was_slow))) => {
            if was_slow {
                slow.store(SLOW_COOLDOWN, Ordering::Relaxed);
            }
            Ok(r)
        }
        Ok(None) => Err(503),
        Err(_) => Err(500),
    }
}

/// Does a route in the program claim this method and path? Cheap enough to run
/// before the interpreter is touched, so a request that no route claims can be
/// answered from disk without waiting for the runtime lock.
#[derive(Clone)]
struct Routes {
    /// (method, segments, answered by a compiled handler); a segment starting
    /// with ':' matches any one segment
    rules: Vec<(String, Vec<String>, bool)>,
}

impl Routes {
    fn from_program(prog: &midad_core::ast::Program<'_>, native_loaded: bool) -> Self {
        // A route is answered by compiled code when it names a handler and no
        // `before` block has to see `req` as a value first. With
        // `--native-handlers` every handler is compiled or the server refuses
        // to start, so the name is enough here.
        let before_empty = native_loaded && prog.before.is_empty();
        let rules = prog
            .routes
            .iter()
            .map(|r| {
                (
                    r.method.to_string(),
                    r.path.split('/').filter(|s| !s.is_empty()).map(str::to_string).collect(),
                    before_empty && r.handler.is_some(),
                )
            })
            .collect();
        Routes { rules }
    }

    /// Whether a compiled handler answers this request. The body's bytes then
    /// go to the runtime unparsed: the server's own parse would be work the
    /// handler never reads.
    fn native_matches(&self, method: &str, path: &str) -> bool {
        let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        self.rules.iter().any(|(m, rule, native)| {
            *native
                && m == method
                && rule.len() == segs.len()
                && rule.iter().zip(&segs).all(|(r, s)| r.starts_with(':') || r == s)
        })
    }

    fn matches(&self, method: &str, path: &str) -> bool {
        let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        self.rules.iter().any(|(m, rule, _)| {
            m == method
                && rule.len() == segs.len()
                && rule.iter().zip(&segs).all(|(r, s)| r.starts_with(':') || r == s)
        })
    }
}

fn content_type_of(p: &std::path::Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        // A web app manifest has its own type; served as octet-stream a browser
        // will not treat it as a manifest and the install prompt never appears
        // (#48).
        Some("webmanifest") => "application/manifest+json",
        Some("map") => "application/json",
        Some("xml") => "application/xml",
        Some("csv") => "text/csv; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("txt") | Some("md") => "text/plain; charset=utf-8",
        Some("pdf") => "application/pdf",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// Serve one file from the static root. Returns None for anything that is not a
/// regular file inside the root, so `..`, symlinks out of the tree and missing
/// files all fall through to the 404.
fn read_static(root: &std::path::Path, url_path: &str) -> Option<(Vec<u8>, &'static str)> {
    let rel = url_path.trim_start_matches('/');
    let mut p = root.to_path_buf();
    for seg in rel.split('/').filter(|s| !s.is_empty()) {
        if seg == ".." || seg == "." || seg.contains('\\') || seg.contains('\0') {
            return None;
        }
        p.push(seg);
    }
    if rel.is_empty() || url_path.ends_with('/') {
        p.push("index.html");
    }
    let canon = std::fs::canonicalize(&p).ok()?;
    if !canon.starts_with(root) || !canon.is_file() {
        return None;
    }
    let bytes = std::fs::read(&canon).ok()?;
    let ct = content_type_of(&canon);
    Some((bytes, ct))
}

#[derive(Clone)]
struct AppState {
    rt: Shared,
    static_root: Option<Arc<std::path::PathBuf>>,
    routes: Routes,
    /// requests left to route through the blocking pool after a slow handler
    slow: Arc<AtomicU32>,
    /// `MIDAD_REQUEST_LOG` was set at startup: one stderr line per request.
    /// Read once here, not per request, and off by default because a write per
    /// request costs throughput on a small box.
    log: bool,
    /// What one request may spend, decided at startup.
    budget: RequestBudget,
}

/// Headers every response carries unless the route set its own. A browser given
/// no `content-type` guess can sniff a JSON or text body into HTML, and a link
/// followed from a midad page would send the full URL as the referrer.
fn harden(r: &mut Reply) {
    let h = r.headers_mut();
    if !h.contains_key("x-content-type-options") {
        h.insert("x-content-type-options", header::HeaderValue::from_static("nosniff"));
    }
    if !h.contains_key(header::REFERRER_POLICY) {
        h.insert(header::REFERRER_POLICY, header::HeaderValue::from_static("no-referrer"));
    }
    // The marker the static path sets, removed here so it never reaches a
    // client: a served file is not a page midad rendered.
    let from_static = h.remove("x-midad-static").is_some();
    // A midad page is built from templates and user data, and a browser will run
    // an inline script that came from either unless the page says not to. The
    // policy allows the page's own origin and nothing else; a route that needs
    // more sets its own `content-security-policy` and this leaves it alone.
    if !from_static && !h.contains_key("content-security-policy") {
        h.insert(
            "content-security-policy",
            header::HeaderValue::from_static(
                "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; object-src 'none'; base-uri 'self'; frame-ancestors 'none'",
            ),
        );
    }
}

/// An id for one request: the caller's `x-request-id` when it is short and made
/// of safe characters (so a log line cannot be forged with a newline), else a
/// fresh one from a counter.
fn request_id(incoming: Option<&header::HeaderValue>, seq: u64) -> String {
    if let Some(v) = incoming.and_then(|v| v.to_str().ok()) {
        if !v.is_empty() && v.len() <= 64 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.') {
            return v.to_string();
        }
    }
    format!("mid-{:x}-{seq:x}", std::process::id())
}

/// A connection that has not finished sending its request headers within this
/// long is closed. A client that sends one byte a second holds a socket, a task
/// and a file descriptor; this is the ceiling on that. `MIDAD_HEADER_TIMEOUT_MS`
/// overrides it, which the tests use.
fn header_timeout() -> Duration {
    match std::env::var("MIDAD_HEADER_TIMEOUT_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
        Some(ms) if ms > 0 => Duration::from_millis(ms),
        _ => Duration::from_secs(10),
    }
}

/// The most connections served at once. Past this a connection is answered 503
/// and closed immediately rather than queued, so the 503 path is the ceiling
/// and not a slow path to the same unbounded state. `MIDAD_MAX_CONNECTIONS`
/// overrides it.
fn max_connections() -> usize {
    match std::env::var("MIDAD_MAX_CONNECTIONS").ok().and_then(|v| v.parse::<usize>().ok()) {
        Some(n) if n > 0 => n,
        _ => 4096,
    }
}

pub fn serve(rt: Runtime<'static>, extra: Vec<Runtime<'static>>, addr: &str, static_dir: Option<&str>, budget: RequestBudget) -> Result<(), String> {
    let static_root = match static_dir {
        Some(d) => {
            let p = std::fs::canonicalize(d).map_err(|e| format!("static: cannot use {d}: {e}"))?;
            if !p.is_dir() {
                return Err(format!("static: {d} is not a directory"));
            }
            Some(Arc::new(p))
        }
        None => None,
    };
    let routes = Routes::from_program(rt.prog, rt.route_backend.is_some());
    let mut slots = vec![tokio::sync::Mutex::new(rt)];
    slots.extend(extra.into_iter().map(tokio::sync::Mutex::new));
    let shared: Shared = Arc::new(Pool { slots, next: std::sync::atomic::AtomicUsize::new(0) });
    // The interpreter recurses on the worker's stack, and a request runs on a
    // worker: the stack has to hold the depth limit there too, or a recursive
    // handler aborts the server instead of answering with a diagnostic.
    let stack = crate::interpreter_stack(crate::max_depth());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(stack)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| format!("cannot bind {addr}: {e}"))?;
        // The address that was asked for is not always the one that is bound:
        // port 0 asks the operating system to choose. Say the address a client
        // can reach, so a caller that asked for 0 can find the server and a
        // caller that named a port sees the one it named.
        let bound = listener.local_addr().map(|a| a.to_string()).unwrap_or_else(|_| addr.to_string());
        eprintln!("midad: listening on http://{bound}");
        let state = AppState {
            rt: shared,
            static_root,
            routes,
            slow: Arc::new(AtomicU32::new(0)),
            log: std::env::var_os("MIDAD_REQUEST_LOG").is_some_and(|v| v != "0" && !v.is_empty()),
            budget,
        };
        let seq = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let conns = Arc::new(tokio::sync::Semaphore::new(max_connections()));
        let read_headers = header_timeout();
        loop {
            let (mut stream, _) = match listener.accept().await {
                Ok(s) => s,
                Err(_) => continue,
            };
            // One permit per connection, held for the life of the connection.
            // Past the ceiling the client is told 503 and the socket is closed,
            // which is the only answer that does not add work.
            let permit = match conns.clone().try_acquire_owned() {
                Ok(p) => p,
                Err(_) => {
                    use tokio::io::AsyncWriteExt;
                    let _ = stream
                        .write_all(b"HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                        .await;
                    let _ = stream.shutdown().await;
                    continue;
                }
            };
            // Responses are small and keep-alive is the common case, so a
            // request's bytes should leave as soon as the handler returns.
            let _ = stream.set_nodelay(true);
            let state = state.clone();
            let seq = seq.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let io = TokioIo::new(stream);
                let svc = service_fn(move |req: Request<Incoming>| {
                    let state = state.clone();
                    let seq = seq.clone();
                    async move {
                        // The path is logged without its query string: a query
                        // often carries tokens or personal data.
                        let meta = state.log.then(|| {
                            let id = request_id(req.headers().get("x-request-id"), seq.fetch_add(1, Ordering::Relaxed) + 1);
                            (req.method().as_str().to_string(), req.uri().path().to_string(), id, Instant::now())
                        });
                        let mut reply = handler(state, req).await;
                        harden(&mut reply);
                        if let Some((method, path, id, started)) = meta {
                            if let Ok(v) = header::HeaderValue::from_str(&id) {
                                reply.headers_mut().insert("x-request-id", v);
                            }
                            eprintln!("midad: {method} {path} {} {}ms id={id}", reply.status().as_u16(), started.elapsed().as_millis());
                        }
                        Ok::<Reply, Infallible>(reply)
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .timer(hyper_util::rt::TokioTimer::new())
                    .header_read_timeout(read_headers)
                    .serve_connection(io, svc)
                    .await;
            });
        }
        #[allow(unreachable_code)]
        Ok::<(), String>(())
    })
}

#[cfg(test)]
mod form_tests {
    use super::*;

    fn as_json(bytes: &str) -> String {
        form_body(bytes.as_bytes()).map(|v| v.to_json().to_string()).unwrap_or_else(|e| format!("ERR {e}"))
    }

    #[test]
    fn a_form_body_becomes_a_map_of_fields() {
        assert_eq!(as_json("title=buy+ink&count=2"), "{\"count\":\"2\",\"title\":\"buy ink\"}");
    }

    #[test]
    fn percent_escapes_decode_in_both_the_name_and_the_value() {
        assert_eq!(as_json("na%6De=Ada%40example.com"), "{\"name\":\"Ada@example.com\"}");
    }

    #[test]
    fn a_name_without_an_equals_is_an_empty_string() {
        assert_eq!(as_json("remember"), "{\"remember\":\"\"}");
    }

    #[test]
    fn a_repeated_name_keeps_the_last_value() {
        assert_eq!(as_json("a=1&a=2"), "{\"a\":\"2\"}");
    }

    #[test]
    fn an_empty_body_is_an_empty_map() {
        assert_eq!(as_json(""), "{}");
    }

    #[test]
    fn a_broken_escape_is_refused() {
        assert_eq!(as_json("a=100%"), "ERR malformed percent escape");
        assert_eq!(as_json("a=%zz"), "ERR malformed percent escape");
        assert_eq!(as_json("a=%4"), "ERR malformed percent escape");
        assert_eq!(as_json("a=%41"), "{\"a\":\"A\"}");
    }

    #[test]
    fn escapes_that_are_not_utf8_are_refused() {
        assert_eq!(as_json("a=%ff%fe"), "ERR percent escapes are not valid UTF-8");
    }

    #[test]
    fn field_count_and_length_are_capped() {
        let many: String = (0..=MAX_QUERY_PAIRS).map(|i| format!("k{i}=1")).collect::<Vec<_>>().join("&");
        assert_eq!(parse_pairs(&many, MAX_QUERY_PAIRS, 10).err(), Some("too many fields"));
        let ok: String = (0..MAX_QUERY_PAIRS).map(|i| format!("k{i}=1")).collect::<Vec<_>>().join("&");
        assert!(parse_pairs(&ok, MAX_QUERY_PAIRS, 10).is_ok());
        let long = format!("{}=1", "k".repeat(MAX_FIELD_NAME + 1));
        assert_eq!(parse_pairs(&long, 10, 10).err(), Some("field too long"));
        let longv = format!("k={}", "v".repeat(MAX_QUERY_VALUE + 1));
        assert_eq!(parse_pairs(&longv, 10, MAX_QUERY_VALUE).err(), Some("field too long"));
        let enc = format!("k={}", "%41".repeat(MAX_QUERY_VALUE + 1));
        assert_eq!(parse_pairs(&enc, 10, MAX_QUERY_VALUE).err(), Some("field too long"));
    }

    #[test]
    fn the_media_type_ignores_parameters_and_case() {
        let h = BTreeMap::from([(
            Key::from("content-type"),
            Value::Str("Application/X-WWW-Form-Urlencoded; charset=utf-8".to_string()),
        )]);
        assert_eq!(media_type(&h), "application/x-www-form-urlencoded");
    }

    #[test]
    fn a_missing_content_type_is_not_a_form() {
        assert_eq!(media_type(&BTreeMap::new()), "");
    }
}

#[cfg(test)]
mod tests {
    use super::content_type_of;
    use std::path::Path;

    /// #48: the extensions a small web app actually ships, including the
    /// manifest, whose type a browser checks before it will install anything.
    #[test]
    fn the_static_table_knows_what_a_web_app_ships() {
        for (name, want) in [
            ("app.webmanifest", "application/manifest+json"),
            ("bundle.js.map", "application/json"),
            ("sitemap.xml", "application/xml"),
            ("report.csv", "text/csv; charset=utf-8"),
            ("a.css", "text/css; charset=utf-8"),
        ] {
            assert_eq!(content_type_of(Path::new(name)), want, "{name}");
        }
    }
}
