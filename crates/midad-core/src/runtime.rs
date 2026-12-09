//! Tree-walking interpreter. The static checker (`check`) must pass first;
//! the runtime still re-checks types dynamically and enforces permissions.
use std::borrow::Cow;
use std::io::Write;
use std::sync::Arc;
use crate::ast::*;
use crate::check::{fs_ok_runtime, has_perm};
#[cfg(feature = "http")]
use crate::check::perm_ok;
use std::collections::{BTreeMap, HashMap};

pub use crate::value::{Key, Value};

#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct RuntimeError {
    pub message: String,
    pub span: Span,
}

type R<T> = Result<T, RuntimeError>;

fn rt<T>(span: Span, msg: impl Into<String>) -> R<T> {
    Err(RuntimeError { message: msg.into(), span })
}

enum Flow {
    Next,
    Return(Value),
    /// `break` reached the enclosing loop.
    Break,
    /// `continue` reached the enclosing loop.
    Continue,
}

/// Internal signal: a `?` operator hit None and is returning None from the
/// enclosing midad function. Caught only by `call_user`.
const PROPAGATE_NONE: &str = "\0propagate-none";

#[derive(Debug, Clone)]
pub struct Response {
    pub status: i64,
    pub body: Value,
    /// Set when a route asked for a non-JSON body (`respond_html`).
    pub content_type: Option<String>,
    /// Extra response headers a route set with `respond(status, body, headers)`.
    pub headers: Vec<(String, String)>,
    /// True only when no route matched the path, so a server can fall through to
    /// static files before answering 404.
    pub not_found: bool,
    /// The body already rendered as JSON text, when a compiled handler's answer
    /// was written straight from its own memory; `body` is then `Null`. The text
    /// is exactly what `body.to_json_string()` would give for the same value.
    pub body_json: Option<String>,
}

/// A second way to answer a route that names a handler: a host that holds a
/// compiled version of it. `call` returns `None` when the host does not take
/// this request (the interpreter answers it, since the interpreter defines the
/// language), `Some(Err(message))` when the handler failed at run time, and the
/// handler's return value otherwise.
pub trait RouteBackend: Send {
    fn call(&mut self, handler: &str, req: &Value) -> Option<std::result::Result<Value, String>>;

    /// The same, for a request that has not been turned into a `Value` yet. The
    /// server calls this when the program has no `before` blocks, so a host can
    /// read the pieces of the request directly and skip building the request map
    /// and the response map as interpreter values. `None` falls back to the
    /// interpreter exactly as `call` does.
    fn call_request(&mut self, _handler: &str, _req: &RouteRequest<'_>) -> Option<std::result::Result<RouteReply, String>> {
        None
    }
}

/// A matched request, borrowed from the server: what `req` holds, before it is
/// a `Value`. `params` includes the `*` rest of a prefix route.
pub struct RouteRequest<'r> {
    pub method: &'r str,
    pub path: &'r str,
    pub params: &'r [(&'r str, &'r str)],
    pub query: &'r BTreeMap<Key, Value>,
    pub headers: &'r BTreeMap<Key, Value>,
    pub body: &'r Value,
    /// The body's bytes as they arrived, for a compiled handler that parses
    /// them itself instead of taking the value above. Empty when there is no
    /// body, and never a body that is not what `body` was built from.
    pub body_raw: &'r [u8],
}

/// What a handler answered, before the response rules apply: the `status`,
/// `body`, `headers` and `content_type` entries of the map it returned.
/// `headers` is in the key order the interpreter's map would have produced.
pub struct RouteReply {
    pub status: i64,
    pub body: Value,
    pub headers: Vec<(String, String)>,
    pub content_type: Option<String>,
    /// See `Response::body_json`.
    pub body_json: Option<String>,
}

/// The steps one request may spend, whether it runs in the interpreter or in
/// compiled code. The server sets this before every handler call; the compiled
/// path spends one step per loop iteration, the interpreter one per instruction.
pub const REQUEST_FUEL: u64 = 50_000_000;

pub struct Runtime<'a> {
    pub prog: &'a Program<'a>,
    pub state: HashMap<&'a str, Value>,
    /// Remaining step budget; each statement and call costs one.
    pub fuel: u64,
    /// When set, `print` appends here instead of writing to stdout.
    pub capture: Option<String>,
    /// Set once stdout stops accepting bytes, which is what a closed pipe does.
    /// Later prints are dropped instead of panicking: a program whose consumer
    /// exited early (`midad run prog.md | head`) ends quietly, the way `cat` and
    /// `grep` do, and any state the program still has to flush at exit is not
    /// lost to an abort.
    out_closed: bool,
    dirty: bool,
    /// Payload for a `?` propagation in flight (None value or Err value).
    pending: Option<Value>,
    /// Deepest call stack allowed; a runaway recursion errors instead of
    /// overflowing the Rust stack. The default is what 8 MiB of stack holds in
    /// a debug build, because the interpreter recurses on the caller's stack: a
    /// limit the stack cannot reach is a limit that never fires, and the
    /// process aborts instead. A caller with a bigger stack raises it, and
    /// sizes the stack from the same number.
    pub max_depth: u32,
    /// What a depth refusal tells the reader to do about it. The limit and the
    /// stack are one number, so the way to raise one is the caller's to name.
    pub depth_hint: Option<String>,
    /// Compiled blocks for the fast path, keyed by the statement list's address
    /// and length. `None` means the block is outside the subset.
    frame_pool: Vec<Scope<'a>>,
    /// True when nothing in the program is called `push`, so the compiled
    /// `push(xs, v)` may append directly instead of going through the call
    /// dispatch (which looks for a user function, a native and an intent first).
    plain_push: bool,
    /// Function name to index in `prog.functions`, built once. A recursive call
    /// otherwise scans every function name and compares strings, which for
    /// `fib` is a string compare per call.
    fn_index: HashMap<&'a str, usize, std::hash::BuildHasherDefault<FastHash>>,
    /// Each function body compiled once, indexed like `prog.functions`, so a
    /// call does not go through the block cache's hash lookup to find the code
    /// it is about to run. `None` means the body is outside the subset and the
    /// tree walker runs it.
    fn_prog: Vec<Option<std::sync::Arc<crate::vm::Program<'a>>>>,
    vm_cache: HashMap<(usize, usize), Option<std::sync::Arc<crate::vm::Program<'a>>>, std::hash::BuildHasherDefault<FastHash>>,
    depth: u32,
    /// Wall-clock deadline; `None` means no limit.
    pub deadline: Option<crate::clock::Instant>,
    /// What a budget refusal tells the reader to do about it. The CLI and the
    /// server set different budgets, so the way to raise one is theirs to name.
    pub budget_hint: Option<String>,
    /// Run every block through the tree walker even when the bytecode compiler
    /// would accept it. Exists so a test can compare the two paths on the same
    /// program: the compiled path is an optimization and must agree with the
    /// tree walker, which defines the language.
    pub vm_disabled: bool,
    /// Whether the program has any `html:NAME` block. Checked before the
    /// `html` dispatch so programs without templates pay one boolean test per
    /// call and nothing else.
    has_html: bool,
    /// Answers routes that name a handler from compiled code, when a host sets
    /// one. `before` blocks and the response rules stay here either way.
    pub route_backend: Option<Box<dyn RouteBackend>>,
}

/// A cheap hasher for the block cache key. The default hasher spends more time
/// hashing a `(ptr, len)` pair than the lookup saves, and the fast path runs on
/// every block entry, including blocks that fall back to the tree walker.
#[derive(Default)]
struct FastHash(u64);

impl std::hash::Hasher for FastHash {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(*b)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }
    fn write_usize(&mut self, i: usize) {
        self.0 = (self.0 ^ i as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

type Scopes<'a> = Vec<Scope<'a>>;

/// One lexical scope: a short association list, newest binding last.
///
/// Programs keep a handful of variables per scope, so scanning a `Vec` beats
/// hashing a short string, and an empty scope costs no allocation. This is the
/// interpreter's hottest path: a loop body reads and writes its variables once
/// per iteration.
#[derive(Default)]
struct Scope<'a> {
    /// Names borrow from the program, except the ones a template call binds
    /// from a map, which are owned because the map lives only for the call.
    vars: Vec<(Cow<'a, str>, Value)>,
}

impl<'a> Scope<'a> {
    fn new() -> Self {
        Scope { vars: Vec::new() }
    }

    fn from_pair(name: &'a str, value: Value) -> Self {
        Scope { vars: vec![(Cow::Borrowed(name), value)] }
    }

    fn get(&self, name: &str) -> Option<&Value> {
        self.vars.iter().rev().find(|(k, _)| k.as_ref() == name).map(|(_, v)| v)
    }

    fn get_mut(&mut self, name: &str) -> Option<&mut Value> {
        self.vars.iter_mut().rev().find(|(k, _)| k.as_ref() == name).map(|(_, v)| v)
    }

    fn contains_key(&self, name: &str) -> bool {
        self.vars.iter().any(|(k, _)| k.as_ref() == name)
    }

    fn insert(&mut self, name: &'a str, value: Value) {
        match self.get_mut(name) {
            Some(slot) => *slot = value,
            None => self.vars.push((Cow::Borrowed(name), value)),
        }
    }

    /// Bind a name the program does not own, such as a template argument.
    fn insert_owned(&mut self, name: String, value: Value) {
        match self.get_mut(&name) {
            Some(slot) => *slot = value,
            None => self.vars.push((Cow::Owned(name), value)),
        }
    }
}

/// The names a `before` block declared, as the map `req["ctx"]` carries.
///
/// Every scope is read, innermost last, and `req` itself is skipped: the point
/// is the middleware's own state, not the request it already has.
fn middleware_state(scopes: &Scopes<'_>) -> BTreeMap<Key, Value> {
    let mut out = BTreeMap::new();
    for s in scopes {
        for (k, v) in s.vars.iter() {
            if k.as_ref() != "req" {
                out.insert(Key::from(k.to_string()), v.clone());
            }
        }
    }
    out
}

impl<'a> Runtime<'a> {
    pub fn new(prog: &'a Program<'a>) -> R<Self> {
        let mut rt_ = Runtime {
            prog,
            state: HashMap::new(),
            fuel: u64::MAX,
            capture: None,
            out_closed: false,
            dirty: false,
            pending: None,
            max_depth: 128,
            depth_hint: None,
            frame_pool: Vec::new(),
            plain_push: !prog.functions.iter().any(|f| f.name == "push") && !prog.natives.iter().any(|n| n.name == "push") && !prog.intents.iter().any(|i| i.name == "push"),
            fn_index: prog.functions.iter().enumerate().map(|(i, f)| (f.name, i)).collect(),
            fn_prog: prog
                .functions
                .iter()
                .map(|f| {
                    let params: Vec<&str> = f.params.iter().map(|(n, _)| *n).collect();
                    crate::vm::compile_fn(&params, &f.body).map(std::sync::Arc::new)
                })
                .collect(),
            vm_cache: HashMap::default(),
            depth: 0,
            deadline: None,
            budget_hint: None,
            vm_disabled: false,
            has_html: !prog.html.is_empty(),
            route_backend: None,
        };
        for s in &prog.states {
            let v = rt_.eval(&s.init, &mut vec![Scope::new()])?;
            rt_.state.insert(s.name, v);
        }
        if let Some(p) = &prog.front.persist {
            let persisted = crate::check::anchored(&prog.dir, p);
            // The grant is a slot, not a string, and the same rule the `fs.read`
            // path uses decides it here: a symlink standing at the persisted
            // name is not the file the grant names, so it is refused instead of
            // followed.
            let shown = persisted.to_string_lossy().into_owned();
            if !crate::check::fs_ok_runtime(&prog.front.permissions.fs_read, &shown, &prog.dir) {
                return Err(RuntimeError {
                    message: format!("`persist: {p}` denied: missing `fs_read` permission for \"{shown}\""),
                    span: prog.front_span,
                });
            }
            if let Ok(text) = std::fs::read_to_string(&persisted) {
                let j: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|e| RuntimeError { message: format!("cannot parse persisted state `{p}`: {e}"), span: prog.front_span })?;
                if let Some(obj) = j.as_object() {
                    for s in &prog.states {
                        if let Some(v) = obj.get(s.name) {
                            let v = Value::from_json(v);
                            if type_ok(s.ty.clone(), &v) {
                                rt_.state.insert(s.name, v);
                            }
                        }
                    }
                }
            }
        }
        rt_.dirty = false;
        Ok(rt_)
    }

    /// Write state to the `persist:` file (atomic rename). No-op without `persist`.
    pub fn persist(&mut self) -> R<()> {
        let Some(p) = &self.prog.front.persist else { return Ok(()) };
        let persisted = crate::check::anchored(&self.prog.dir, p);
        let shown = persisted.to_string_lossy().into_owned();
        if !crate::check::fs_ok_runtime(&self.prog.front.permissions.fs_write, &shown, &self.prog.dir) {
            return Err(RuntimeError {
                message: format!("cannot persist state to `{p}`: denied, missing `fs_write` permission for \"{shown}\""),
                span: self.prog.front_span,
            });
        }
        let obj: serde_json::Map<String, serde_json::Value> = self.prog.states.iter().filter_map(|s| self.state.get(s.name).map(|v| (s.name.to_string(), v.to_json()))).collect();
        let tmp = format!("{}.tmp", persisted.display());
        // The temporary name is one the grant never names, so it is not covered
        // by the check above: a symlink standing there would carry the write
        // wherever it points, and the rename would then replace the target with
        // it. It is refused the same way a symlink at the target is.
        if std::fs::symlink_metadata(&tmp).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            return Err(RuntimeError {
                message: format!("cannot persist state to `{p}`: \"{tmp}\" is a symlink"),
                span: self.prog.front_span,
            });
        }
        let text = serde_json::to_string_pretty(&serde_json::Value::Object(obj)).map_err(|e| RuntimeError { message: e.to_string(), span: self.prog.front_span })?;
        std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &persisted)).map_err(|e| RuntimeError { message: format!("cannot persist state to `{p}`: {e}"), span: self.prog.front_span })?;
        self.dirty = false;
        Ok(())
    }

    /// Run exec blocks, then the entry function (`entry:` or `main`).
    pub fn run_main(&mut self) -> R<()> {
        let prog = self.prog;
        let mut scopes = vec![Scope::new()];
        self.block(&prog.exec, &mut scopes)?;
        let entry = prog.front.entry.as_deref().unwrap_or("main");
        if prog.functions.iter().any(|f| f.name == entry) {
            self.call_user(entry, vec![], prog.front_span)?;
        }
        if self.dirty {
            self.persist()?;
        }
        Ok(())
    }

    pub fn run_command(&mut self, name: &str, args: Vec<String>) -> R<bool> {
        let prog = self.prog;
        let Some(c) = prog.commands.iter().find(|c| c.name == name) else { return Ok(false) };
        let mut scopes = vec![Scope::from_pair("args", Value::List(Arc::new(args.into_iter().map(Value::Str).collect())))];
        self.block(&c.body, &mut scopes)?;
        if self.dirty {
            self.persist()?;
        }
        Ok(true)
    }

    /// Run one `test` block's body, in a scope of its own.
    ///
    /// A test is a statement about the program, so it never runs the `exec`
    /// block first and it never writes persisted state: what it changes stays
    /// in this runtime, and `midad test` gives every test a new one.
    pub fn run_test(&mut self, body: &'a [Stmt<'a>]) -> R<()> {
        let mut scopes = vec![Scope::new()];
        // A `return` in a test body ends that test, the way it ends a command:
        // what it returns is the test's answer, and the answer is pass/fail.
        self.block(body, &mut scopes)?;
        Ok(())
    }

    /// Dispatch an HTTP request to the first matching route.
    /// Turn the map a route (or a `before` block) returned into a response,
    /// flushing persisted state first: a handler that wrote state and then
    /// answered must not lose the write.
    fn response(&mut self, m: Arc<BTreeMap<Key, Value>>) -> Response {
        let status = match m.get("status") {
            Some(Value::Int(s)) => *s,
            _ => 200,
        };
        let mut headers = Vec::new();
        if let Some(Value::Map(hs)) = m.get("headers") {
            for (k, v) in hs.iter() {
                if let Value::Str(v) = v {
                    headers.push((k.to_string(), v.clone()));
                }
            }
        }
        let content_type = match m.get("content_type") {
            Some(Value::Str(s)) => Some(s.clone()),
            _ => None,
        };
        self.reply(RouteReply { status, body: m.get("body").cloned().unwrap_or(Value::Null), headers, content_type, body_json: None })
    }

    /// The response rules, for a reply however it was produced: persisted state
    /// is flushed first, and a `content-type` header wins over `content_type`.
    fn reply(&mut self, r: RouteReply) -> Response {
        if let Err(e) = self.persist_if_dirty() {
            return err_response(500, &e.message);
        }
        let content_type = r
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.clone())
            .or(r.content_type);
        Response { status: r.status, body: r.body, content_type, headers: r.headers, not_found: false, body_json: r.body_json }
    }

    pub fn handle(&mut self, method: &str, path: &str, query: BTreeMap<Key, Value>, headers: BTreeMap<Key, Value>, body: Value) -> Response {
        self.handle_raw(method, path, query, headers, body, b"")
    }

    /// The same, with the body's own bytes. A compiled handler parses those
    /// itself, which is what keeps a large body from being rebuilt value by
    /// value; the interpreter reads `body` and ignores them.
    pub fn handle_raw(&mut self, method: &str, path: &str, query: BTreeMap<Key, Value>, headers: BTreeMap<Key, Value>, mut body: Value, body_raw: &[u8]) -> Response {
        let prog = self.prog;
        let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let mut path_matched = false;
        for r in &prog.routes {
            let mut rsegs: Vec<&str> = r.path.split('/').filter(|s| !s.is_empty()).collect();
            // a trailing `*` matches the rest of the path, so `route:GET /files/*`
            // is a prefix route and `route:GET /*` is a catch-all
            let star = rsegs.last() == Some(&"*");
            if star {
                rsegs.pop();
            }
            if (!star && rsegs.len() != segs.len()) || (star && segs.len() < rsegs.len()) {
                continue;
            }
            let mut params: Vec<(&str, &str)> = Vec::new();
            let ok = rsegs.iter().zip(&segs).all(|(rs, s)| match rs.strip_prefix(':') {
                Some(n) => {
                    params.push((n, *s));
                    true
                }
                None => rs == s,
            });
            if !ok {
                continue;
            }
            let rest = if star { segs[rsegs.len()..].join("/") } else { String::new() };
            if star {
                params.push(("*", rest.as_str()));
            }
            path_matched = true;
            if r.method != method {
                continue;
            }
            // A host that holds compiled handlers reads the request pieces
            // directly, when nothing needs `req` as a value first.
            if let (Some(h), true) = (r.handler, prog.before.is_empty()) {
                if let Some(backend) = self.route_backend.as_mut() {
                    let rr = RouteRequest { method, path, params: &params, query: &query, headers: &headers, body: &body, body_raw };
                    match backend.call_request(h, &rr) {
                        Some(Ok(rep)) => return self.reply(rep),
                        Some(Err(msg)) => return err_response(500, &msg),
                        // The compiled path declined: the interpreter answers,
                        // and it needs the body the server left unparsed.
                        None => {
                            if matches!(body, Value::Null) && !body_raw.is_empty() {
                                match serde_json::from_slice::<serde_json::Value>(body_raw) {
                                    Ok(j) => body = Value::from_json(&j),
                                    Err(_) => return err_response(400, "invalid JSON body"),
                                }
                            }
                        }
                    }
                }
            }
            let params: BTreeMap<Key, Value> = params.into_iter().map(|(k, v)| (Key::from(k), Value::Str(v.to_string()))).collect();
            // `ctx` is the request's middleware state: empty to start, filled
            // with the names each `before` block declares. A route body sees
            // those names directly, but a route answered by a handler only gets
            // the request, so `ctx` is how middleware state reaches it.
            let req = Value::Map(Arc::new(BTreeMap::from([
                ("method".into(), Value::Str(method.to_string())),
                ("path".into(), Value::Str(path.to_string())),
                ("params".into(), Value::Map(Arc::new(params))),
                ("query".into(), Value::Map(Arc::new(query))),
                ("headers".into(), Value::Map(Arc::new(headers))),
                ("body".into(), body),
                // The body's size as it arrived, without parsing it. A route
                // that only measures or forwards a body reads this.
                ("body_len".into(), Value::Int(body_raw.len() as i64)),
                ("ctx".into(), Value::Map(Arc::new(BTreeMap::new()))),
            ])));
            // `before` blocks run on every matched request, in source order, in
            // the same scope the route body then runs in: what they declare is
            // the request's state, visible to the route without passing it
            // through parameters. A `return respond(...)` in one answers the
            // request and the route never runs.
            let mut scopes = vec![Scope::from_pair("req", req)];
            for b in &prog.before {
                match self.block(&b.body, &mut scopes) {
                    Ok(Flow::Return(Value::Map(m))) => return self.response(m),
                    Ok(_) => {}
                    Err(e) => return err_response(500, &e.message),
                }
                // What the block declared is the request's state. Fold it into
                // `req["ctx"]` after every block, so a handler sees it and a
                // later block sees the earlier ones through `req` too.
                let ctx = middleware_state(&scopes);
                if let Some(slot) = scopes.first_mut().and_then(|s| s.get_mut("req")) {
                    if let Value::Map(m) = &*slot {
                        let mut m = (**m).clone();
                        m.insert("ctx".into(), Value::Map(Arc::new(ctx)));
                        *slot = Value::Map(Arc::new(m));
                    }
                }
            }
            if let Some(h) = r.handler {
                // The handler answers the request: same contract as a body,
                // written somewhere a library can hold it.
                let req = scopes.first().and_then(|s| s.get("req")).cloned().unwrap_or(Value::Null);
                if let Some(backend) = self.route_backend.as_mut() {
                    match backend.call(h, &req) {
                        Some(Ok(Value::Map(m))) => return self.response(m),
                        Some(Ok(_)) => return err_response(500, "route handler did not return a response"),
                        Some(Err(msg)) => return err_response(500, &msg),
                        None => {}
                    }
                }
                return match self.call_user(h, vec![req], r.span) {
                    Ok(Value::Map(m)) => self.response(m),
                    Ok(_) => err_response(500, "route handler did not return a response"),
                    Err(e) => err_response(500, &e.message),
                };
            }
            return match self.block(&r.body, &mut scopes) {
                Ok(Flow::Return(Value::Map(m))) => self.response(m),
                Ok(_) => err_response(500, "route did not return a response"),
                Err(e) => err_response(500, &e.message),
            };
        }
        if path_matched {
            err_response(405, "method not allowed")
        } else {
            let mut r = err_response(404, "not found");
            r.not_found = true;
            r
        }
    }

    fn persist_if_dirty(&mut self) -> R<()> {
        if self.dirty {
            self.persist()
        } else {
            Ok(())
        }
    }

    fn tick(&mut self, span: Span) -> R<()> {
        if self.fuel == 0 {
            return rt(span, self.budget_message("step budget exhausted (possible infinite loop)"));
        }
        self.fuel -= 1;
        if let Some(d) = self.deadline {
            if self.fuel.is_multiple_of(512) && crate::clock::Instant::now() > d {
                return rt(span, self.budget_message("time budget exhausted"));
            }
        }
        Ok(())
    }

    /// A budget refusal, with the way to raise it when the caller named one.
    /// A message that says what happened but not what to do about it leaves the
    /// reader to guess, and the guess is usually "midad is broken".
    fn budget_message(&self, what: &str) -> String {
        match &self.budget_hint {
            Some(hint) => format!("{what}: {hint}"),
            None => what.to_string(),
        }
    }


/// Take one value off the compiled path's stack. An empty stack means the
/// compiler emitted an instruction that reads a value it never pushed, which is
/// a bug in this crate rather than in the program: refuse loudly instead of
/// inventing a value, because an invented value is how a mis-compiled loop once
/// exited without running and printed a plausible answer.
fn pop_value(stack: &mut Vec<Value>, span: Span) -> R<Value> {
    match stack.pop() {
        Some(v) => Ok(v),
        None => rt(span, "internal: the compiled block read a value it never pushed (compiler bug)"),
    }
}

    /// Run a block that the compiler accepted. The tree walker defines the
    /// language; this produces the same values faster.
    fn run_compiled(
        &mut self,
        p: &crate::vm::Program<'a>,
        scopes: &mut Scopes<'a>,
    ) -> R<Flow> {
        use crate::vm::Instr;
        let mut slots: Vec<Value> = p
            .slots
            .iter()
            .map(|n| self.lookup(scopes, n).unwrap_or(Value::Null))
            .collect();
        let mut stack: Vec<Value> = Vec::with_capacity(16);
        let mut ip = 0usize;
        // Errors from the fast path report the enclosing statement's span.
        let mut span = Span { start: 0, len: 0 };
        while ip < p.code.len() {
            let at = ip;
            ip += 1;
            match p.code[at] {
                Instr::Tick(si) => {
                    span = p.spans[si as usize];
                    self.tick(span)?;
                }
                Instr::Return => {
                    let v = Self::pop_value(&mut stack, span)?;
                    return Ok(Flow::Return(v));
                }
                Instr::PushK(k) => stack.push(p.consts[k as usize].clone()),
                Instr::Load(i) => stack.push(slots[i as usize].clone()),
                Instr::Store(i) => {
                    let v = Self::pop_value(&mut stack, span)?;
                    slots[i as usize] = v;
                }
                Instr::CmpJump { cmp, slot, k, to } => {
                    // Integer comparison first: it is the loop condition in
                    // every counter loop, and the generic path below pays a
                    // match over every (operator, type) pair to reach it.
                    if let (Value::Int(x), Value::Int(y)) = (&slots[slot as usize], &p.consts[k as usize]) {
                        let hit = match cmp {
                            crate::vm::Cmp::Lt => x < y,
                            crate::vm::Cmp::Le => x <= y,
                            crate::vm::Cmp::Gt => x > y,
                            crate::vm::Cmp::Ge => x >= y,
                            crate::vm::Cmp::Eq => x == y,
                            crate::vm::Cmp::Ne => x != y,
                        };
                        if hit {
                            continue;
                        }
                        ip = to as usize;
                        continue;
                    }
                    let bin = match cmp {
                        crate::vm::Cmp::Lt => BinOp::Lt,
                        crate::vm::Cmp::Le => BinOp::Le,
                        crate::vm::Cmp::Gt => BinOp::Gt,
                        crate::vm::Cmp::Ge => BinOp::Ge,
                        crate::vm::Cmp::Eq => BinOp::Eq,
                        crate::vm::Cmp::Ne => BinOp::Ne,
                    };
                    let out = binop(&bin, slots[slot as usize].clone(), p.consts[k as usize].clone(), span)?;
                    match out {
                        Value::Bool(true) => {}
                        Value::Bool(false) => ip = to as usize,
                        other => return rt(span, format!("condition must be bool, found {}", other.type_name())),
                    }
                }
                Instr::AddConst(i, k) => {
                    // `n = n + 1` on integers, without the generic dispatch.
                    // Overflow falls through to binop, which reports it.
                    if let (Value::Int(x), Value::Int(y)) = (&slots[i as usize], &p.consts[k as usize]) {
                        if let Some(v) = x.checked_add(*y) {
                            slots[i as usize] = Value::Int(v);
                            continue;
                        }
                    }
                    let cur = slots[i as usize].clone();
                    slots[i as usize] = binop(&BinOp::Add, cur, p.consts[k as usize].clone(), span)?;
                }
                Instr::RemCmpJump { src, kmod, kcmp, cmp, to } => {
                    // `if (i % 7 == 0)` on integers. A zero divisor, an
                    // overflow or a non-integer operand falls through to
                    // binop, so the value and the error stay identical to the
                    // tree walker's.
                    let ints = match (&slots[src as usize], &p.consts[kmod as usize], &p.consts[kcmp as usize]) {
                        (Value::Int(x), Value::Int(m), Value::Int(y)) => Some((*x, *m, *y)),
                        _ => None,
                    };
                    if let Some((x, m, y)) = ints {
                        if let Some(r) = x.checked_rem(m) {
                            let hit = match cmp {
                                crate::vm::Cmp::Lt => r < y,
                                crate::vm::Cmp::Le => r <= y,
                                crate::vm::Cmp::Gt => r > y,
                                crate::vm::Cmp::Ge => r >= y,
                                crate::vm::Cmp::Eq => r == y,
                                crate::vm::Cmp::Ne => r != y,
                            };
                            if hit {
                                continue;
                            }
                            ip = to as usize;
                            continue;
                        }
                    }
                    let left = binop(&BinOp::Rem, slots[src as usize].clone(), p.consts[kmod as usize].clone(), span)?;
                    let out = binop(&crate::vm::cmp_binop(cmp), left, p.consts[kcmp as usize].clone(), span)?;
                    match out {
                        Value::Bool(true) => {}
                        Value::Bool(false) => ip = to as usize,
                        other => return rt(span, format!("condition must be bool, found {}", other.type_name())),
                    }
                }
                Instr::AddRem { dst, src, k } => {
                    // `total = total + i % 13` on integers, with the same
                    // fallback as above.
                    let ints = match (&slots[dst as usize], &slots[src as usize], &p.consts[k as usize]) {
                        (Value::Int(d), Value::Int(x), Value::Int(m)) => Some((*d, *x, *m)),
                        _ => None,
                    };
                    if let Some((d, x, m)) = ints {
                        if let Some(r) = x.checked_rem(m) {
                            if let Some(sum) = d.checked_add(r) {
                                slots[dst as usize] = Value::Int(sum);
                                continue;
                            }
                        }
                    }
                    let rem = binop(&BinOp::Rem, slots[src as usize].clone(), p.consts[k as usize].clone(), span)?;
                    let cur = slots[dst as usize].clone();
                    slots[dst as usize] = binop(&BinOp::Add, cur, rem, span)?;
                }
                Instr::AddSlot { dst, src } => {
                    // `sum = sum + i` on integers, with the same fallback.
                    let ints = match (&slots[dst as usize], &slots[src as usize]) {
                        (Value::Int(d), Value::Int(x)) => Some((*d, *x)),
                        _ => None,
                    };
                    if let Some((d, x)) = ints {
                        if let Some(sum) = d.checked_add(x) {
                            slots[dst as usize] = Value::Int(sum);
                            continue;
                        }
                    }
                    let cur = slots[dst as usize].clone();
                    slots[dst as usize] = binop(&BinOp::Add, cur, slots[src as usize].clone(), span)?;
                }
                Instr::Pop => {
                    stack.pop();
                }
                Instr::Jump(to) => ip = to as usize,
                Instr::JumpIfFalse(to) => {
                    let v = Self::pop_value(&mut stack, span)?;
                    if !matches!(v, Value::Bool(true)) {
                        if !matches!(v, Value::Bool(false)) {
                            return rt(span, format!("condition must be bool, found {}", v.type_name()));
                        }
                        ip = to as usize;
                    }
                }
                Instr::JumpIfTrue(to) => {
                    let v = Self::pop_value(&mut stack, span)?;
                    if matches!(v, Value::Bool(true)) {
                        ip = to as usize;
                    } else if !matches!(v, Value::Bool(false)) {
                        return rt(span, format!("condition must be bool, found {}", v.type_name()));
                    }
                }
                Instr::Neg => {
                    let v = Self::pop_value(&mut stack, span)?;
                    match v {
                        Value::Int(i) => match i.checked_neg() {
                            Some(n) => stack.push(Value::Int(n)),
                            None => return rt(span, "integer overflow"),
                        },
                        Value::Float(f) => stack.push(Value::Float(-f)),
                        other => return rt(span, format!("operator cannot be applied to {}", other.type_name())),
                    }
                }
                Instr::Not => {
                    let v = Self::pop_value(&mut stack, span)?;
                    match v {
                        Value::Bool(b) => stack.push(Value::Bool(!b)),
                        other => return rt(span, format!("operator cannot be applied to {}", other.type_name())),
                    }
                }
                Instr::AddKL(k) => {
                    let b = stack.pop().unwrap_or(Value::Null);
                    let Value::Str(x) = &p.consts[k as usize] else { return rt(span, "internal: bad constant") };
                    if let Value::Str(y) = &b {
                        let mut out = String::with_capacity(x.len() + y.len());
                        out.push_str(x);
                        out.push_str(y);
                        stack.push(Value::Str(out));
                    } else {
                        stack.push(binop(&BinOp::Add, Value::Str(x.clone()), b, span)?);
                    }
                }
                Instr::AddKLStr(k) => {
                    let b = stack.pop().unwrap_or(Value::Null);
                    let Value::Str(x) = &p.consts[k as usize] else { return rt(span, "internal: bad constant") };
                    let out = match &b {
                        Value::Int(n) => {
                            use std::fmt::Write;
                            let mut out = String::with_capacity(x.len() + 20);
                            out.push_str(x);
                            let _ = write!(out, "{n}");
                            out
                        }
                        other => {
                            let y = other.display();
                            let mut out = String::with_capacity(x.len() + y.len());
                            out.push_str(x);
                            out.push_str(&y);
                            out
                        }
                    };
                    stack.push(Value::Str(out));
                }
                Instr::MakeList(n) => {
                    let items = stack.split_off(stack.len().saturating_sub(n as usize));
                    stack.push(Value::List(Arc::new(items)));
                }
                Instr::MakeMap(i) => {
                    let keys = &p.keysets[i as usize];
                    // drain the values straight into the map: no vector for them
                    let base = stack.len().saturating_sub(keys.len());
                    let mut m = BTreeMap::new();
                    for (k, v) in keys.iter().zip(stack.drain(base..)) {
                        m.insert(k.clone(), v);
                    }
                    stack.push(Value::Map(Arc::new(m)));
                }
                Instr::CallInPlace { call, argc, slot } if argc == 2 && self.plain_push && p.calls[call as usize] == "push" && matches!(slots[slot as usize], Value::List(_)) => {
                    // `push(xs, v)` on a list in a slot: append in place (a list
                    // nothing else holds is not copied) and store it back
                    let v = stack.pop().unwrap_or(Value::Null);
                    let taken = std::mem::replace(&mut slots[slot as usize], Value::Null);
                    if let Value::List(mut l) = taken {
                        if l.len() >= MAX_LIST_LEN {
                            return rt(span, format!("list would exceed the {MAX_LIST_LEN} element limit"));
                        }
                        Arc::make_mut(&mut l).push(v);
                        slots[slot as usize] = Value::List(Arc::clone(&l));
                        stack.push(Value::Null);
                    }
                }
                Instr::CallInPlace { call, argc, slot } => {
                    let name = p.calls[call as usize];
                    let rest = stack.split_off(stack.len().saturating_sub(argc as usize - 1));
                    let want_list = crate::check::in_place_kind(name) == Some(true);
                    let fits = matches!((want_list, &slots[slot as usize]), (true, Value::List(_)) | (false, Value::Map(_)));
                    let mut vals = Vec::with_capacity(rest.len() + 1);
                    if fits {
                        vals.push(std::mem::replace(&mut slots[slot as usize], Value::Null));
                    } else {
                        vals.push(slots[slot as usize].clone());
                    }
                    vals.extend(rest);
                    let (coll, val) = if want_list && fits {
                        self.list_edit(name, vals.remove(0), vals, span)?
                    } else {
                        let out = self.call(name, vals, span)?;
                        (out.clone(), out)
                    };
                    if fits {
                        slots[slot as usize] = coll;
                    }
                    stack.push(val);
                }
                Instr::Call(idx, argc) => {
                    let n = argc as usize;
                    let args = stack.split_off(stack.len().saturating_sub(n));
                    let out = self.call(p.calls[idx as usize], args, span)?;
                    stack.push(out);
                }
                op => {
                    let b = Self::pop_value(&mut stack, span)?;
                    let a = Self::pop_value(&mut stack, span)?;
                    // Integer arithmetic and comparison on the spot. Anything
                    // else, including an overflow or a division by zero, goes
                    // to binop so the error and the value stay identical.
                    if let (Value::Int(x), Value::Int(y)) = (&a, &b) {
                        let fast = match op {
                            Instr::Add => x.checked_add(*y).map(Value::Int),
                            Instr::Sub => x.checked_sub(*y).map(Value::Int),
                            Instr::Mul => x.checked_mul(*y).map(Value::Int),
                            // A zero denominator is still an error, so it goes
                            // to binop rather than producing an infinity.
                            Instr::Div if *y != 0 => Some(Value::Float(*x as f64 / *y as f64)),
                            Instr::Div => None,
                            Instr::Rem => x.checked_rem(*y).map(Value::Int),
                            Instr::Lt => Some(Value::Bool(x < y)),
                            Instr::Le => Some(Value::Bool(x <= y)),
                            Instr::Gt => Some(Value::Bool(x > y)),
                            Instr::Ge => Some(Value::Bool(x >= y)),
                            Instr::Eq => Some(Value::Bool(x == y)),
                            Instr::Ne => Some(Value::Bool(x != y)),
                            _ => None,
                        };
                        if let Some(v) = fast {
                            stack.push(v);
                            continue;
                        }
                    }
                    let bin = match op {
                        Instr::Add => BinOp::Add,
                        Instr::Sub => BinOp::Sub,
                        Instr::Mul => BinOp::Mul,
                        Instr::Div => BinOp::Div,
                        Instr::Rem => BinOp::Rem,
                        Instr::Eq => BinOp::Eq,
                        Instr::Ne => BinOp::Ne,
                        Instr::Lt => BinOp::Lt,
                        Instr::Le => BinOp::Le,
                        Instr::Gt => BinOp::Gt,
                        Instr::Ge => BinOp::Ge,
                        _ => return rt(span, "internal: bad instruction"),
                    };
                    stack.push(binop(&bin, a, b, span)?);
                }
            }
        }
        if let Some(m) = scopes.last_mut() {
            for (name, value) in p.slots.iter().zip(slots) {
                m.insert(name, value);
            }
        }
        Ok(Flow::Next)
    }

    fn block(&mut self, body: &'a [Stmt<'a>], scopes: &mut Scopes<'a>) -> R<Flow> {
        // Fast path: a block inside the bytecode subset runs compiled. The tree
        // walker below is the definition of the language; this only runs when
        // the compiler accepted the block.
        if body.is_empty() {
            return Ok(Flow::Next);
        }
        if !self.vm_disabled {
            let key = (body.as_ptr() as usize, body.len());
            let compiled = self
                .vm_cache
                .entry(key)
                .or_insert_with(|| crate::vm::compile(body).map(std::sync::Arc::new))
                .clone();
            if let Some(program) = compiled {
                return self.run_compiled(&program, scopes);
            }
        }
        for s in body {
            match s {
                Stmt::Let { name, expr, span, .. } => {
                    self.tick(*span)?;
                    let v = self.eval(expr, scopes)?;
                    if let Some(m) = scopes.last_mut() {
                        m.insert(name, v);
                    }
                }
                Stmt::Set { name, expr, span } => {
                    self.tick(*span)?;
                    // `m = put(m, k, v)` and `m = del(m, k)`: the map in the slot
                    // cannot be reached after this statement, so take it out and
                    // hand it to the builtin, whose `Arc::make_mut` finds the
                    // count at one and changes it in place. Every other shape of
                    // put and del still copies, and this is the only place the
                    // difference is decided.
                    let in_place = match &expr.kind {
                        ExprKind::Call(fname, args) if matches!(*fname, "put" | "del") => {
                            matches!(args.first().map(|a| &a.kind), Some(ExprKind::Ident(n)) if *n == *name)
                        }
                        _ => false,
                    };
                    let v = if in_place {
                        if let ExprKind::Call(fname, args) = &expr.kind {
                            let rest = args[1..].iter().map(|a| self.eval(a, scopes)).collect::<R<Vec<_>>>()?;
                            let mut taken = None;
                            for m in scopes.iter_mut().rev() {
                                if let Some(slot) = m.get_mut(name) {
                                    taken = Some(std::mem::replace(slot, Value::Null));
                                    break;
                                }
                            }
                            if taken.is_none() {
                                if let Some(slot) = self.state.get_mut(name) {
                                    taken = Some(std::mem::replace(slot, Value::Null));
                                }
                            }
                            match taken {
                                Some(t) => {
                                    let mut vals = Vec::with_capacity(rest.len() + 1);
                                    vals.push(t);
                                    vals.extend(rest);
                                    self.call(fname, vals, *span)?
                                }
                                // The name is not in a slot here (a global that has
                                // not been declared yet, say): let the ordinary path
                                // report it the way it always does.
                                None => self.eval(expr, scopes)?,
                            }
                        } else {
                            self.eval(expr, scopes)?
                        }
                    } else {
                        self.eval(expr, scopes)?
                    };
                    if let Some(slot) = scopes.iter_mut().rev().find_map(|m| m.get_mut(name)) {
                        *slot = v;
                    } else if let Some(slot) = self.state.get_mut(name) {
                        let want = self.prog.states.iter().find(|s| s.name == *name).map(|s| s.ty.clone());
                        if let Some(w) = want {
                            if !type_ok(w.clone(), &v) {
                                return rt(*span, format!("state `{name}` is {}, cannot store {}", w.name(), v.type_name()));
                            }
                        }
                        *slot = v;
                        self.dirty = true;
                    } else {
                        if *name == "none" {
                            return rt(*span, "`none` is not a value: use `is_none(x)` to ask whether an option is empty".to_string());
                        }
                        return rt(*span, format!("unknown variable `{name}`"));
                    }
                }
                Stmt::Return { expr, span } => {
                    self.tick(*span)?;
                    let v = match expr {
                        Some(e) => self.eval(e, scopes)?,
                        None => Value::Null,
                    };
                    return Ok(Flow::Return(v));
                }
                Stmt::If { cond, then, els, span } => {
                    self.tick(*span)?;
                    let c = self.truthy(cond, scopes)?;
                    scopes.push(Scope::new());
                    let f = self.block(if c { then } else { els }, scopes);
                    scopes.pop();
                    match f? {
                        Flow::Next => {}
                        other => return Ok(other),
                    }
                }
                Stmt::IfLet { pat, name, expr, then, els, span } => {
                    self.tick(*span)?;
                    let v = self.eval(expr, scopes)?;
                    let unwrapped = match (pat, v) {
                        (IfLetPat::Some, Value::Option(Some(inner))) => Some(*inner),
                        (IfLetPat::Ok, Value::Res(Ok(inner))) => Some(*inner),
                        (IfLetPat::Err, Value::Res(Err(inner))) => Some(*inner),
                        (IfLetPat::Some, Value::Option(None)) => None,
                        (IfLetPat::Ok, Value::Res(Err(_))) => None,
                        (IfLetPat::Err, Value::Res(Ok(_))) => None,
                        (pat, other) => {
                            let want = match pat {
                                IfLetPat::Some => "an option",
                                IfLetPat::Ok | IfLetPat::Err => "a result",
                            };
                            return rt(*span, format!("`if let` needs {want}, found {}", other.type_name()));
                        }
                    };
                    match unwrapped {
                        Some(inner) => {
                            scopes.push(Scope::new());
                            if let Some(m) = scopes.last_mut() {
                                m.insert(name, inner);
                            }
                            let f = self.block(then, scopes);
                            scopes.pop();
                            match f? {
                                Flow::Next => {}
                                other => return Ok(other),
                            }
                        }
                        None => {
                            scopes.push(Scope::new());
                            let f = self.block(els, scopes);
                            scopes.pop();
                            match f? {
                                Flow::Next => {}
                                other => return Ok(other),
                            }
                        }
                    }
                }
                Stmt::While { cond, body, span } => loop {
                    self.tick(*span)?;
                    if !self.truthy(cond, scopes)? {
                        break;
                    }
                    scopes.push(Scope::new());
                    let f = self.block(body, scopes);
                    scopes.pop();
                    match f? {
                        Flow::Next | Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                },
                Stmt::Par { var, lo, hi, acc, body, span } => {
                    // The interpreter runs the iterations in order on this
                    // thread. That is the same answer the native backend gives
                    // for the integer case, and it keeps `par` programs
                    // runnable everywhere; it is not faster here, and it does
                    // not claim to be.
                    self.tick(*span)?;
                    let lo_v = self.eval(lo, scopes)?;
                    let hi_v = self.eval(hi, scopes)?;
                    let (start_i, end_i) = match (lo_v, hi_v) {
                        (Value::Int(a), Value::Int(b)) => (a, b),
                        (a, _) => {
                            return rt(*span, format!("`par` bounds must be numbers, found {}", a.type_name()));
                        }
                    };
                    // The C backend refuses an accumulator that is not a local
                    // (`c_backend/stmt.rs`: "a `par` accumulator that is not a
                    // local number"). The interpreter used to accept a state
                    // variable here and then drop the write-back, so the same
                    // program printed 0 instead of refusing. Both paths now
                    // follow one rule: the accumulator is a local, and a state
                    // variable is refused by name.
                    let local = scopes.iter().rev().find_map(|m| m.get(acc)).cloned();
                    let Some(start) = local else {
                        if self.state.contains_key(acc) {
                            return rt(
                                *span,
                                format!(
                                    "a `par` accumulator that is not a local number: `{acc}` is a state variable, so the loop cannot fold into it"
                                ),
                            );
                        }
                        return rt(*span, format!("the `par` accumulator `{acc}` is not declared"));
                    };
                    let mut inner: Scopes<'a> = vec![Scope::new()];
                    if let Some(m) = inner.last_mut() {
                        m.insert(acc, start);
                    }
                    let mut i = start_i;
                    while i < end_i {
                        self.tick(*span)?;
                        if let Some(m) = inner.last_mut() {
                            m.insert(var, Value::Int(i));
                        }
                        let f = self.block(body, &mut inner)?;
                        if let Flow::Return(_) = f {
                            return rt(*span, "`return` is not allowed inside a `par` body".to_string());
                        }
                        if i == i64::MAX {
                            break;
                        }
                        i += 1;
                    }
                    let done = inner.last().and_then(|m| m.get(acc)).cloned();
                    if let Some(v) = done {
                        if let Some(slot) = scopes.iter_mut().rev().find_map(|m| m.get_mut(acc)) {
                            *slot = v;
                        }
                    }
                }
                Stmt::Break { span } => {
                    self.tick(*span)?;
                    return Ok(Flow::Break);
                }
                Stmt::Continue { span } => {
                    self.tick(*span)?;
                    return Ok(Flow::Continue);
                }
                Stmt::Call { expr, span } => {
                    self.tick(*span)?;
                    self.eval(expr, scopes)?;
                }
            }
        }
        Ok(Flow::Next)
    }

    fn truthy(&mut self, e: &'a Expr<'a>, scopes: &mut Scopes<'a>) -> R<bool> {
        match self.eval(e, scopes)? {
            Value::Bool(b) => Ok(b),
            v => rt(e.span, format!("condition must be bool, found {}", v.type_name())),
        }
    }

    fn lookup(&self, scopes: &Scopes<'a>, n: &str) -> Option<Value> {
        scopes.iter().rev().find_map(|m| m.get(n)).or_else(|| self.state.get(n)).cloned()
    }

    fn eval(&mut self, e: &'a Expr<'a>, scopes: &mut Scopes<'a>) -> R<Value> {
        Ok(match &e.kind {
            ExprKind::Int(i) => Value::Int(*i),
            ExprKind::Float(f) => Value::Float(*f),
            ExprKind::Str(s) => Value::Str(s.clone()),
            ExprKind::Bool(b) => Value::Bool(*b),
            ExprKind::OptNone => Value::Option(None),
            ExprKind::Null => Value::Null,
            // A hole prints the same text `str` would; the checker has already
            // refused one over an option or a result (E0262).
            ExprKind::Hole(inner) => Value::Str(self.eval(inner, scopes)?.display()),
            ExprKind::Try(inner) => match self.eval(inner, scopes)? {
                Value::Option(Some(v)) => *v,
                Value::Option(None) => {
                    self.pending = Some(Value::Option(None));
                    return Err(RuntimeError { message: PROPAGATE_NONE.to_string(), span: e.span });
                }
                Value::Res(Ok(v)) => *v,
                Value::Res(Err(err_v)) => {
                    self.pending = Some(Value::Res(Err(err_v)));
                    return Err(RuntimeError { message: PROPAGATE_NONE.to_string(), span: e.span });
                }
                v => return rt(e.span, format!("`?` needs an option or result value, found {}", v.type_name())),
            },
            ExprKind::Ident(n) => match self.lookup(scopes, n) {
                Some(v) => v,
                None if *n == "none" => {
                    return rt(e.span, "`none` is not a value: use `is_none(x)` to ask whether an option is empty".to_string())
                }
                None => return rt(e.span, format!("unknown variable `{n}`")),
            },
            ExprKind::List(items) => Value::List(Arc::new(items.iter().map(|i| self.eval(i, scopes)).collect::<R<Vec<_>>>()?)),
            ExprKind::Map(pairs) => {
                let mut m = BTreeMap::new();
                for (k, v) in pairs {
                    let k = match self.eval(k, scopes)? {
                        Value::Str(s) => Key::from(s),
                        o => return rt(k.span, format!("map keys must be strings, found {}", o.type_name())),
                    };
                    m.insert(k, self.eval(v, scopes)?);
                }
                Value::Map(Arc::new(m))
            }
            ExprKind::Unary(op, inner) => match (op, self.eval(inner, scopes)?) {
                (UnOp::Neg, Value::Int(i)) => match i.checked_neg() {
                    Some(v) => Value::Int(v),
                    None => return rt(e.span, "integer overflow"),
                },
                (UnOp::Neg, Value::Float(f)) => Value::Float(-f),
                (UnOp::Not, Value::Bool(b)) => Value::Bool(!b),
                (_, v) => return rt(e.span, format!("operator cannot be applied to {}", v.type_name())),
            },
            ExprKind::Binary(op, l, r) => {
                // short-circuit
                if matches!(op, BinOp::And | BinOp::Or) {
                    let lv = self.truthy(l, scopes)?;
                    if (*op == BinOp::And && !lv) || (*op == BinOp::Or && lv) {
                        return Ok(Value::Bool(lv));
                    }
                    return Ok(Value::Bool(self.truthy(r, scopes)?));
                }
                let (a, b) = (self.eval(l, scopes)?, self.eval(r, scopes)?);
                binop(op, a, b, e.span)?
            }
            ExprKind::Call(name, args) => {
                self.tick(e.span)?;
                // `xs = push(xs, v)` and friends: when the collection argument is a
                // bare variable, take it out of its slot and mutate it in place
                // instead of cloning it into the argument vector. Cloning made every
                // push/put O(n) and any loop building a collection O(n^2).
                if let (Some(first), Some(fname)) = (args.first(), Some(*name)) {
                    if let ExprKind::Ident(vn) = first.kind {
                        let want_list = crate::check::in_place_kind(fname) == Some(true);
                        // `put` and `del` used to take this path too, mutating the
                        // map in its slot. Since 2026-12-08 a map value is copied
                        // on put and on del, so the answer is a new map and the
                        // caller's map has to stay as it was: they go through the
                        // builtin below, which clones.
                        let want_map = false;
                        let kind_ok = |v: &Value| {
                            matches!((want_list, want_map, v), (true, _, Value::List(_)) | (_, true, Value::Map(_)))
                        };
                        // A state variable lives outside the scopes, and the rule
                        // says the first argument changes whatever it is, so the
                        // write-back has to reach `self.state` too.
                        let in_scope = scopes.iter().any(|m| m.contains_key(vn));
                        let fits = (want_list || want_map)
                            && if in_scope {
                                scopes.iter().rev().find_map(|m| m.get(vn)).is_some_and(kind_ok)
                            } else {
                                self.state.get(vn).is_some_and(kind_ok)
                            };
                        if fits {
                            // evaluate the other arguments first, so they still see the variable
                            let rest = args[1..].iter().map(|a| self.eval(a, scopes)).collect::<R<Vec<_>>>()?;
                            let mut taken = None;
                            for m in scopes.iter_mut().rev() {
                                if let Some(slot) = m.get_mut(vn) {
                                    taken = Some(std::mem::replace(slot, Value::Null));
                                    break;
                                }
                            }
                            if taken.is_none() {
                                if let Some(slot) = self.state.get_mut(vn) {
                                    taken = Some(std::mem::replace(slot, Value::Null));
                                }
                            }
                            if let Some(t) = taken {
                                let (coll, val) = if want_list {
                                    self.list_edit(fname, t, rest, e.span)?
                                } else {
                                    let mut vals = Vec::with_capacity(rest.len() + 1);
                                    vals.push(t);
                                    vals.extend(rest);
                                    let out = self.call(fname, vals, e.span)?;
                                    (out.clone(), out)
                                };
                                let mut placed = false;
                                let mut coll = coll;
                                for m in scopes.iter_mut().rev() {
                                    if m.contains_key(vn) {
                                        m.insert(vn, std::mem::replace(&mut coll, Value::Null));
                                        placed = true;
                                        break;
                                    }
                                }
                                if !placed {
                                    self.state.insert(vn, coll);
                                }
                                return Ok(val);
                            }
                        }
                    }
                }
                // `html("NAME")` renders a `html:NAME` template. The work is in
                // a separate, never-inlined function on purpose: this arm runs on
                // every call expression, and folding the renderer into `eval`
                // cost about 2% on a call-heavy program (measured, see
                // BENCHMARKS.md). Programs without a template pay one boolean
                // test and one branch.
                if self.has_html && *name == "html" {
                    return self.html_call(args, e.span, scopes);
                }
                let vals = args.iter().map(|a| self.eval(a, scopes)).collect::<R<Vec<_>>>()?;
                self.call(name, vals, e.span)?
            }
        })
    }

    /// Render a `html:NAME` template for `html("NAME")`. Kept out of line so
    /// the hot call path in `eval` stays small.
    #[inline(never)]
    fn html_call(&mut self, args: &'a [Expr<'a>], span: Span, scopes: &mut Scopes<'a>) -> R<Value> {
        if self.prog.functions.iter().any(|f| f.name == "html") {
            // A user-defined `html` wins, as it does for any builtin.
            let vals = args.iter().map(|a| self.eval(a, scopes)).collect::<R<Vec<_>>>()?;
            return self.call("html", vals, span);
        }
        let (tname, binding) = match (args.len(), args.first().map(|a| &a.kind)) {
            (1, Some(ExprKind::Str(t))) => (t.as_str(), None),
            (2, Some(ExprKind::Str(t))) => (t.as_str(), args.get(1)),
            _ => {
                return rt(
                    span,
                    "`html` takes a template name literal and, optionally, a map of names for its holes, e.g. html(\"page\", {\"notes\": xs})",
                )
            }
        };
        let prog = self.prog;
        let Some(t) = prog.html.iter().find(|t| t.name == tname) else {
            return rt(span, format!("no `html:{tname}` block in this file"));
        };
        // A template argument map binds names for the holes. The names are
        // owned: the map lives only for this call, and leaking them would grow
        // with every request a server answers.
        let mut bound = false;
        if let Some(b) = binding {
            match self.eval(b, scopes)? {
                Value::Map(m) => {
                    let mut scope = Scope::new();
                    for (k, v) in m.iter() {
                        scope.insert_owned(k.to_string(), v.clone());
                    }
                    scopes.push(scope);
                    bound = true;
                }
                _ => {
                    return rt(
                        b.span,
                        "the second argument to `html` is a map of names for the template's holes",
                    )
                }
            }
        }
        // A hole inside a template `for` sees the loop variable through a scope
        // pushed for the one expression: the template language binds names, and
        // the interpreter's scopes are the one place a name can live.
        let mut ev = |x: &'a Expr<'a>, _raw: bool, binds: &[(&'a str, Value)]| -> Result<Value, String> {
            if binds.is_empty() {
                return self.eval(x, scopes).map_err(|d| d.message);
            }
            let mut scope = Scope::new();
            for (k, v) in binds {
                scope.insert(k, v.clone());
            }
            scopes.push(scope);
            let out = self.eval(x, scopes).map_err(|d| d.message);
            scopes.pop();
            out
        };
        let out = crate::html::render(&t.nodes, &mut ev);
        if bound {
            scopes.pop();
        }
        match out {
            Ok(s) => Ok(Value::Str(s)),
            Err(m) => rt(span, m),
        }
    }

    fn call_user(&mut self, name: &str, args: Vec<Value>, span: Span) -> R<Value> {
        if self.depth >= self.max_depth {
            let what = format!("call depth limit ({}) exceeded", self.max_depth);
            return rt(span, match &self.depth_hint {
                Some(hint) => format!("{what}: {hint}"),
                None => what,
            });
        }
        self.depth += 1;
        let out = self.call_user_inner(name, args, span);
        self.depth -= 1;
        out
    }

    fn call_user_inner(&mut self, name: &str, args: Vec<Value>, span: Span) -> R<Value> {
        let prog = self.prog;
        let idx = self.fn_index.get(name).copied();
        let Some(f) = idx.and_then(|i| prog.functions.get(i)) else { return self.call_other(name, args, span) };
        if f.params.len() != args.len() {
            return rt(span, format!("`{name}` expects {} argument(s)", f.params.len()));
        }
        // Reuse a frame from the pool: a recursive function otherwise pays two
        // heap allocations (the scope vec and its variable vec) on every call,
        // which for `fib` is most of the call cost.
        let mut frame = self.frame_pool.pop().unwrap_or_default();
        frame.vars.clear();
        for ((pn, pt), v) in f.params.iter().zip(args) {
            if !type_ok(pt.clone(), &v) {
                return rt(span, format!("argument `{pn}` of `{name}` must be {}, found {}", pt.name(), v.type_name()));
            }
            frame.insert(pn, v);
        }
        let mut scopes = vec![frame];
        let compiled = if self.vm_disabled { None } else { idx.and_then(|i| self.fn_prog.get(i)).and_then(|p| p.clone()) };
        let body_out = match compiled {
            Some(p) => self.run_compiled(&p, &mut scopes),
            None => self.block(&f.body, &mut scopes),
        };
        let block_out = match body_out {
            Ok(f) => f,
            Err(err) if err.message == PROPAGATE_NONE => {
                let v = self.pending.take().unwrap_or(Value::Option(None));
                Flow::Return(v)
            }
            Err(err) => return Err(err),
        };
        let out = match block_out {
            Flow::Return(v) => v,
            Flow::Next => Value::Null,
            Flow::Break | Flow::Continue => return rt(span, "`break` and `continue` only work inside a loop"),
        };
        if let Some(mut s) = scopes.pop() {
            s.vars.clear();
            self.frame_pool.push(s);
        }
        if f.ret != Type::Void && !type_ok(f.ret.clone(), &out) {
            return rt(span, format!("`{name}` must return {}, got {}", f.ret.name(), out.type_name()));
        }
        Ok(out)
    }

    /// The four list builtins that change their first argument: `push`,
    /// `set_at`, `remove_at` and `sort`.
    ///
    /// They always change the collection they are given, whatever the argument
    /// looks like, and they answer unit except `remove_at`, which answers the
    /// element it took out. The checker refuses to use the answer of `push`,
    /// `set_at` or `sort`, so a bare `push(xs, 1)` cannot silently discard a new
    /// list and `xs = push(xs, 1)` is a compile error rather than a no-op. The
    /// rationale is in `docs/SPEC.md`: an optimisation that changes what a
    /// program means depending on the shape of an argument is not allowed here.
    ///
    /// Returns the edited collection (which goes back into the variable's slot)
    /// and the expression's own value.
    fn list_edit(&mut self, name: &str, coll: Value, rest: Vec<Value>, span: Span) -> R<(Value, Value)> {
        let Value::List(mut l) = coll else {
            let mut vals = vec![coll];
            vals.extend(rest);
            let out = self.call(name, vals, span)?;
            return Ok((Value::Null, out));
        };
        match name {
            "push" => {
                let v = rest.into_iter().next().unwrap_or(Value::Null);
                if l.len() >= MAX_LIST_LEN {
                    return rt(span, format!("`{name}`: list would exceed the {MAX_LIST_LEN} element limit"));
                }
                Arc::make_mut(&mut l).push(v);
                Ok((Value::List(l), Value::Null))
            }
            "set_at" => {
                let mut it = rest.into_iter();
                let idx = it.next().unwrap_or(Value::Null);
                let v = it.next().unwrap_or(Value::Null);
                let Value::Int(i) = idx else { return rt(span, format!("`{name}`: expected (list, int, any)")) };
                match usize::try_from(i).ok().filter(|i| *i < l.len()) {
                    Some(i) => {
                        Arc::make_mut(&mut l)[i] = v;
                        Ok((Value::List(l), Value::Null))
                    }
                    None => rt(span, format!("`{name}`: index out of range")),
                }
            }
            "remove_at" => {
                let idx = rest.into_iter().next().unwrap_or(Value::Null);
                let Value::Int(i) = idx else { return rt(span, format!("`{name}`: expected (list, int)")) };
                match usize::try_from(i).ok().filter(|i| *i < l.len()) {
                    Some(i) => {
                        let gone = Arc::make_mut(&mut l).remove(i);
                        Ok((Value::List(l), gone))
                    }
                    None => rt(span, format!("`{name}`: index out of range")),
                }
            }
            "sort" => {
                let items = Arc::make_mut(&mut l);
                if items.iter().all(|v| matches!(v, Value::Int(_))) {
                    items.sort_by_key(|v| if let Value::Int(i) = v { *i } else { 0 });
                } else if items.iter().all(|v| matches!(v, Value::Str(_))) {
                    items.sort_by(|x, y| {
                        if let (Value::Str(x), Value::Str(y)) = (x, y) {
                            x.cmp(y)
                        } else {
                            std::cmp::Ordering::Equal
                        }
                    });
                } else {
                    return rt(span, format!("`{name}`: list must hold only ints or only strings"));
                }
                Ok((Value::List(l), Value::Null))
            }
            // Sort by a named field on each map. The language has no closures, so
            // the field is the whole key: it must be there on every element, and
            // the values must be one comparable type, or the program stops.
            "sort_by" => {
                let field = rest.into_iter().next().unwrap_or(Value::Null);
                let Value::Str(field) = field else {
                    return rt(span, format!("`{name}`: expected (list, string)"));
                };
                let items = Arc::make_mut(&mut l);
                let mut all_int = true;
                let mut all_float = true;
                let mut all_str = true;
                for v in items.iter() {
                    let Value::Map(m) = v else {
                        return rt(span, format!("`{name}`: every element must be a map, and one is not"));
                    };
                    match m.get(field.as_str()) {
                        Some(Value::Int(_)) => {
                            all_float = false;
                            all_str = false;
                        }
                        Some(Value::Float(_)) => {
                            all_int = false;
                            all_str = false;
                        }
                        Some(Value::Str(_)) => {
                            all_int = false;
                            all_float = false;
                        }
                        Some(_) => {
                            return rt(span, format!("`{name}`: `{field}` must be all ints, all floats or all strings"));
                        }
                        None => {
                            return rt(span, format!("`{name}`: an element has no `{field}` field"));
                        }
                    }
                }
                if !(all_int || all_float || all_str) {
                    return rt(span, format!("`{name}`: `{field}` must be all ints, all floats or all strings"));
                }
                items.sort_by(|x, y| {
                    let (Value::Map(mx), Value::Map(my)) = (x, y) else {
                        return std::cmp::Ordering::Equal;
                    };
                    match (mx.get(field.as_str()), my.get(field.as_str())) {
                        (Some(Value::Int(a)), Some(Value::Int(b))) => a.cmp(b),
                        (Some(Value::Float(a)), Some(Value::Float(b))) => {
                            a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
                        }
                        (Some(Value::Str(a)), Some(Value::Str(b))) => a.cmp(b),
                        _ => std::cmp::Ordering::Equal,
                    }
                });
                Ok((Value::List(l), Value::Null))
            }
            _ => rt(span, format!("`{name}` is not a list edit")),
        }
    }

    fn call(&mut self, name: &str, args: Vec<Value>, span: Span) -> R<Value> {
        self.call_user(name, args, span)
    }

    fn call_other(&mut self, name: &str, mut a: Vec<Value>, span: Span) -> R<Value> {
        let prog = self.prog;
        let perms = &prog.front.permissions;
        if let Some(n) = prog.natives.iter().find(|n| n.name == name) {
            // The key the checker granted: a `native:` block by its library, an
            // `extern "C"` declaration by the symbol the build links in.
            let key = if n.lib.is_empty() { n.symbol } else { n.lib };
            if !has_perm(&perms.ffi, key) {
                let what = if n.lib.is_empty() { "linked symbol" } else { "native library" };
                return rt(span, format!("{what} `{key}` is not permitted"));
            }
            return crate::runtime::ffi_call(n, &a, span);
        }
        if let Some(i) = prog.intents.iter().find(|i| i.name == name) {
            if !perms.ai {
                return rt(span, "ai permission not granted");
            }
            return match &i.fallback {
                Some(fb) => {
                    let mut sc = vec![{ let mut s = Scope::new(); for ((n, _), v) in i.params.iter().zip(a) { s.insert(n, v); } s }];
                    self.eval(fb, &mut sc)
                }
                None => rt(span, format!("ai:intent `{name}` has no LLM provider configured in this build and no `fallback:`")),
            };
        }
        let need = |n: usize| -> R<()> {
            if a.len() == n { Ok(()) } else { rt(span, format!("`{name}` takes {n} argument(s)")) }
        };
        let bad = |what: &str| -> R<Value> { rt(span, format!("`{name}`: {what}")) };
        match name {
            "idiv" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::Int(_), Value::Int(0)) => rt(span, "division by zero"),
                    (Value::Int(x), Value::Int(y)) => {
                        let Some(q) = x.checked_div(*y) else { return rt(span, "integer overflow") };
                        let Some(r) = x.checked_rem(*y) else { return rt(span, "integer overflow") };
                        // Floor, not truncate: -7 / 2 is -3.5, so -4.
                        if r != 0 && ((r < 0) != (*y < 0)) {
                            match q.checked_sub(1) {
                                Some(f) => Ok(Value::Int(f)),
                                None => rt(span, "integer overflow"),
                            }
                        } else {
                            Ok(Value::Int(q))
                        }
                    }
                    _ => bad("expected two numbers"),
                }
            }
            "len" => {
                need(1)?;
                match &a[0] {
                    Value::List(l) => Ok(Value::Int(l.len() as i64)),
                    Value::Str(s) => Ok(Value::Int(s.chars().count() as i64)),
                    Value::Map(m) => Ok(Value::Int(m.len() as i64)),
                    _ => bad("expected list, string or map"),
                }
            }
            "str" => {
                need(1)?;
                Ok(Value::Str(a[0].display()))
            }
            // `float.fixed(x, 2)` is the only format control in the language: a
            // fixed number of decimals, which is what money and percentages
            // need. It answers a string, so it is a value like any other.
            "float.fixed" => {
                need(2)?;
                let digits = match &a[1] {
                    Value::Int(i) if (0..=20).contains(i) => *i as usize,
                    _ => {
                        return rt(
                            span,
                            "float.fixed needs a whole number of decimals, from 0 to 20".to_string(),
                        )
                    }
                };
                let v = match &a[0] {
                    Value::Int(i) => *i as f64,
                    Value::Float(f) => *f,
                    other => {
                        return rt(
                            span,
                            format!("float.fixed needs a number, got {}", other.type_name()),
                        )
                    }
                };
                Ok(Value::Str(format!("{:.*}", digits, v)))
            }
            "Some" => {
                need(1)?;
                Ok(Value::Option(Some(Box::new(a[0].clone()))))
            }
            "Ok" => {
                need(1)?;
                Ok(Value::Res(Ok(Box::new(a[0].clone()))))
            }
            "Err" => {
                need(1)?;
                Ok(Value::Res(Err(Box::new(a[0].clone()))))
            }
            "is_ok" => {
                need(1)?;
                match &a[0] {
                    Value::Res(r) => Ok(Value::Bool(r.is_ok())),
                    v => bad(&format!("expected a result, found {}", v.type_name())),
                }
            }
            "is_err" => {
                need(1)?;
                match &a[0] {
                    Value::Res(r) => Ok(Value::Bool(r.is_err())),
                    v => bad(&format!("expected a result, found {}", v.type_name())),
                }
            }
            "is_some" => {
                need(1)?;
                match &a[0] {
                    Value::Option(o) => Ok(Value::Bool(o.is_some())),
                    _ => bad("expected option"),
                }
            }
            "is_none" => {
                need(1)?;
                match &a[0] {
                    Value::Option(o) => Ok(Value::Bool(o.is_none())),
                    _ => bad("expected option"),
                }
            }
            "unwrap_or" => {
                need(2)?;
                match &a[0] {
                    Value::Option(Some(v)) => Ok((**v).clone()),
                    Value::Option(None) => Ok(a[1].clone()),
                    Value::Res(Ok(v)) => Ok((**v).clone()),
                    Value::Res(Err(_)) => Ok(a[1].clone()),
                    // A plain value (what `get`, `at` and a dynamically typed
                    // expression produce) is treated as present. Refusing it
                    // made `unwrap_or(get(m, k), d)` a runtime error, which is
                    // the first thing anyone writes.
                    other => Ok(other.clone()),
                }
            }
            // A read that cannot succeed answers None; a write answers Err with
            // the OS message, so the reason survives as a value.
            "read_file" => {
                need(1)?;
                match &a[0] {
                    Value::Str(p) => {
                        if !fs_ok_runtime(&perms.fs_read, p, &self.prog.dir) {
                            return rt(
                                span,
                                match crate::check::missing_parent(&perms.fs_read, p, &self.prog.dir) {
                                    Some(d) => format!(
                                        "`read_file` refused \"{p}\": the directory \"{d}\" does not exist"
                                    ),
                                    None => format!("`read_file` on \"{p}\" denied: missing `fs_read` permission"),
                                },
                            );
                        }
                        let at = crate::check::anchored(&self.prog.dir, p).to_string_lossy().into_owned();
                        Ok(match read_text_capped(&at) {
                            Ok(Some(s)) => Value::Option(Some(Box::new(Value::Str(s)))),
                            Ok(None) => Value::Option(None),
                            Err(e) => return rt(span, e),
                        })
                    }
                    _ => bad("expected string path"),
                }
            }
            "write_file" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::Str(p), Value::Str(c)) => {
                        if !fs_ok_runtime(&perms.fs_write, p, &self.prog.dir) {
                            return rt(
                                span,
                                match crate::check::missing_parent(&perms.fs_write, p, &self.prog.dir) {
                                    Some(d) => format!(
                                        "`write_file` refused \"{p}\": the directory \"{d}\" does not exist"
                                    ),
                                    None => format!("`write_file` on \"{p}\" denied: missing `fs_write` permission"),
                                },
                            );
                        }
                        if c.len() as u64 > MAX_FILE_BYTES {
                            return rt(span, format!("`write_file` refused \"{p}\": {} bytes of contents is over the 16 MiB (16777216 byte) limit", c.len()));
                        }
                        let at = crate::check::anchored(&self.prog.dir, p);
                        Ok(match std::fs::write(&at, c.as_str()) {
                            Ok(()) => Value::Res(Ok(Box::new(Value::Int(c.len() as i64)))),
                            Err(e) => Value::Res(Err(Box::new(Value::Str(format!("{e}: {p}"))))),
                        })
                    }
                    _ => bad("expected (string path, string contents)"),
                }
            }
            "upload" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::Int(handle), Value::Str(p)) => {
                        // The grant is checked before the part is touched, so a
                        // refused write does not consume the handle and the
                        // message is about the permission rather than the part.
                        if !fs_ok_runtime(&perms.fs_write, p, &self.prog.dir) {
                            return rt(
                                span,
                                match crate::check::missing_parent(&perms.fs_write, p, &self.prog.dir) {
                                    Some(d) => format!(
                                        "`upload` refused \"{p}\": the directory \"{d}\" does not exist"
                                    ),
                                    None => format!("`upload` on \"{p}\" denied: missing `fs_write` permission"),
                                },
                            );
                        }
                        let bytes = match crate::uploads::take(*handle) {
                            Some(b) => b,
                            None => {
                                return rt(
                                    span,
                                    "`upload` refused: that part is not from this request".to_string(),
                                )
                            }
                        };
                        if bytes.len() as u64 > MAX_FILE_BYTES {
                            return rt(span, format!("`upload` refused \"{p}\": {} bytes is over the 16 MiB (16777216 byte) limit", bytes.len()));
                        }
                        Ok(Value::Bool(std::fs::write(crate::check::anchored(&self.prog.dir, p), &bytes).is_ok()))
                    }
                    _ => bad("expected (number part, string path)"),
                }
            }
            "http_get" => {
                need(1)?;
                match &a[0] {
                    Value::Str(u) => http_get_value(u, &perms.net, span, &self.prog.dir, self.deadline),
                    _ => bad("expected string url"),
                }
            }
            "http_post" => {
                need(3)?;
                match (&a[0], &a[1], &a[2]) {
                    (Value::Str(u), Value::Str(b), Value::Str(ct)) => {
                        http_post_value(u, b, ct, &perms.net, span, &self.prog.dir, self.deadline)
                    }
                    _ => bad("expected (string url, string body, string content type)"),
                }
            }
            "json_get" => {
                need(2)?;
                fn none() -> R<Value> {
                    Ok(Value::Option(None))
                }
                match (&a[0], &a[1]) {
                    (Value::Str(j), Value::Str(k)) => {
                        let v: serde_json::Value = match serde_json::from_str(j.as_str()) {
                            Ok(v) => v,
                            Err(_) => return none(),
                        };
                        // dotted path: object keys and array indices ("a.b.0.c")
                        let mut cur = &v;
                        for part in k.as_str().split('.') {
                            cur = match cur {
                                serde_json::Value::Object(m) => match m.get(part) {
                                    Some(x) => x,
                                    None => return none(),
                                },
                                serde_json::Value::Array(arr) => match part.parse::<usize>() {
                                    Ok(i) => match arr.get(i) {
                                        Some(x) => x,
                                        None => return none(),
                                    },
                                    Err(_) => return none(),
                                },
                                _ => return none(),
                            };
                        }
                        match cur {
                            serde_json::Value::String(s) => Ok(Value::Option(Some(Box::new(
                                Value::Str(s.clone()),
                            )))),
                            other => Ok(Value::Option(Some(Box::new(Value::Str(
                                other.to_string(),
                            ))))),
                        }
                    }
                    _ => bad("expected (string json, string key)"),
                }
            }
            "int" => {
                need(1)?;
                match &a[0] {
                    Value::Int(i) => Ok(Value::Int(*i)),
                    Value::Float(f) if f.is_finite() => {
                        let t = f.trunc();
                        if t >= 9_223_372_036_854_775_808.0 || t < -9_223_372_036_854_775_808.0 {
                            bad("out of range")
                        } else {
                            Ok(Value::Int(t as i64))
                        }
                    }
                    Value::Str(s) => match s.trim().parse::<i64>() {
                        Ok(i) => Ok(Value::Int(i)),
                        Err(_) => bad("not an integer"),
                    },
                    _ => bad("cannot convert to int"),
                }
            }
            // The number helpers. `abs` keeps the type it was given; `min`
            // and `max` answer the smaller or larger of two of the same type;
            // the three rounding calls answer a whole number as an int. An int
            // and a float in one call are refused rather than widened: the
            // language has no implicit numeric conversion, and `min(1, 2.0)`
            // quietly answering a float would be one.
            "abs" => {
                need(1)?;
                match &a[0] {
                    Value::Int(i) => match i.checked_abs() {
                        Some(v) => Ok(Value::Int(v)),
                        None => rt(span, "integer overflow"),
                    },
                    Value::Float(f) => Ok(Value::Float(if *f < 0.0 { -*f } else { *f })),
                    other => bad(&format!("expected (number), got {}", other.type_name())),
                }
            }
            // `<` and `>` rather than `f64::min`, which answers the other
            // operand when one is NaN: the C runtime compares, so this compares
            // the same way and a NaN loses on every path.
            "min" | "max" => {
                need(2)?;
                let want = name == "min";
                match (&a[0], &a[1]) {
                    (Value::Int(x), Value::Int(y)) => {
                        Ok(Value::Int(if (want && x < y) || (!want && x > y) { *x } else { *y }))
                    }
                    (Value::Float(x), Value::Float(y)) => {
                        Ok(Value::Float(if (want && x < y) || (!want && x > y) { *x } else { *y }))
                    }
                    (Value::Int(_), Value::Float(_)) | (Value::Float(_), Value::Int(_)) => rt(
                        span,
                        format!("`{name}` needs two ints or two floats: convert one side with int() or float()"),
                    ),
                    (x, y) => bad(&format!(
                        "expected (number, number), got ({}, {})",
                        x.type_name(),
                        y.type_name()
                    )),
                }
            }
            // A whole number, refused rather than wrapped when it cannot be one:
            // the same range check `int()` makes, on the rounded value.
            "round" | "floor" | "ceil" => {
                need(1)?;
                let x = match &a[0] {
                    Value::Int(i) => return Ok(Value::Int(*i)),
                    Value::Float(f) => *f,
                    other => return bad(&format!("expected (number), got {}", other.type_name())),
                };
                let t = match name {
                    "round" => x.round(),
                    "floor" => x.floor(),
                    _ => x.ceil(),
                };
                if !t.is_finite() {
                    return bad("cannot convert to int");
                }
                if t >= 9_223_372_036_854_775_808.0 || t < -9_223_372_036_854_775_808.0 {
                    return bad("out of range");
                }
                Ok(Value::Int(t as i64))
            }
            "float" => {
                need(1)?;
                match &a[0] {
                    Value::Int(i) => Ok(Value::Float(*i as f64)),
                    Value::Float(f) => Ok(Value::Float(*f)),
                    Value::Str(s) => s.trim().parse::<f64>().map(Value::Float).or_else(|_| bad("not a number")),
                    _ => bad("cannot convert to float"),
                }
            }
            // parsing must never abort the program: these return an option
            "int.parse" => {
                need(1)?;
                match &a[0] {
                    Value::Str(s) => Ok(Value::Option(s.trim().parse::<i64>().ok().map(|i| Box::new(Value::Int(i))))),
                    _ => bad("expected string"),
                }
            }
            "float.parse" => {
                need(1)?;
                match &a[0] {
                    Value::Str(s) => Ok(Value::Option(s.trim().parse::<f64>().ok().map(|f| Box::new(Value::Float(f))))),
                    _ => bad("expected string"),
                }
            }
            "int_or" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::Str(s), Value::Int(d)) => Ok(Value::Int(s.trim().parse::<i64>().unwrap_or(*d))),
                    _ => bad("expected (string, int)"),
                }
            }
            "float_or" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::Str(s), Value::Float(d)) => Ok(Value::Float(s.trim().parse::<f64>().unwrap_or(*d))),
                    (Value::Str(s), Value::Int(d)) => Ok(Value::Float(s.trim().parse::<f64>().unwrap_or(*d as f64))),
                    _ => bad("expected (string, number)"),
                }
            }
            // walk an already-parsed JSON value, so a document is parsed once
            "json.at" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (v, Value::Str(path)) => {
                        let mut cur = v;
                        for part in path.split('.').filter(|p| !p.is_empty()) {
                            cur = match cur {
                                Value::Map(m) => match m.get(part) {
                                    Some(x) => x,
                                    None => return Ok(Value::Option(None)),
                                },
                                Value::List(l) => match part.parse::<usize>().ok().and_then(|i| l.get(i)) {
                                    Some(x) => x,
                                    None => return Ok(Value::Option(None)),
                                },
                                _ => return Ok(Value::Option(None)),
                            };
                        }
                        Ok(cur.clone())
                    }
                    _ => bad("expected (value, string)"),
                }
            }
            "print" => {
                need(1)?;
                let line = a[0].display();
                match &mut self.capture {
                    Some(buf) => {
                        buf.push_str(&line);
                        buf.push('\n');
                    }
                    None => {
                        if !self.out_closed {
                            // println! panics when the write fails, and a pipe
                            // whose reader is gone is the ordinary way that
                            // happens. Write, and treat a closed pipe as the
                            // end of the output rather than an error.
                            let mut out = std::io::stdout().lock();
                            if let Err(e) = writeln!(out, "{line}") {
                                if e.kind() == std::io::ErrorKind::BrokenPipe {
                                    self.out_closed = true;
                                } else {
                                    return bad(&format!("cannot write to stdout: {e}"));
                                }
                            }
                        }
                    }
                }
                Ok(Value::Null)
            }
            "push" => {
                need(2)?;
                let v = a.pop().unwrap_or(Value::Null);
                match a.pop() {
                    Some(Value::List(mut l)) => {
                        if l.len() >= MAX_LIST_LEN {
                            return bad(&format!("list would exceed the {MAX_LIST_LEN} element limit"));
                        }
                        Arc::make_mut(&mut l).push(v);
                        Ok(Value::Null)
                    }
                    _ => bad("expected list"),
                }
            }
            "at" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::List(l), Value::Int(i)) => usize::try_from(*i).ok().and_then(|i| l.get(i)).cloned().ok_or(()).or_else(|_| bad("index out of range")),
                    _ => bad("expected (list, int)"),
                }
            }
            "set_at" => {
                need(3)?;
                let v = a.pop().unwrap_or(Value::Null);
                let i = a.pop();
                match (a.pop(), i) {
                    (Some(Value::List(mut l)), Some(Value::Int(i))) => match usize::try_from(i).ok().filter(|i| *i < l.len()) {
                        Some(i) => {
                            Arc::make_mut(&mut l)[i] = v;
                            Ok(Value::Null)
                        }
                        None => bad("index out of range"),
                    },
                    _ => bad("expected (list, int, any)"),
                }
            }
            "remove_at" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::List(l), Value::Int(i)) => match usize::try_from(*i).ok().filter(|i| *i < l.len()) {
                        Some(i) => {
                            // `remove_at` answers the element it took out. The
                            // list itself is changed by `list_edit` when the
                            // caller holds it; a temporary is not observable.
                            let mut l = (**l).clone();
                            let gone = l.remove(i);
                            Ok(gone)
                        }
                        None => bad("index out of range"),
                    },
                    _ => bad("expected (list, int)"),
                }
            }
            "get" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    // A key that is not there is an empty option, not null: null
                    // is not a value the language has any more, and `unwrap_or`
                    // is what a caller reaches for. The C backend's `mx_get`
                    // already answered this way, so this also ends a divergence.
                    (Value::Map(m), Value::Str(k)) => Ok(m.get(k.as_str()).cloned().unwrap_or(Value::Option(None))),
                    _ => bad("expected (map, string)"),
                }
            }
            "has" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::Map(m), Value::Str(k)) => Ok(Value::Bool(m.contains_key(k.as_str()))),
                    _ => bad("expected (map, string)"),
                }
            }
            "put" => {
                need(3)?;
                let v = a.pop().unwrap_or(Value::Null);
                let k = a.pop();
                match (a.pop(), k) {
                    // A map value is copied on put: the map the caller holds must
                    // not change under a program that did not assign the answer.
                    // `Arc::make_mut` does exactly that: it changes the map in
                    // place when nothing else holds it, and clones when it is
                    // shared. The one caller that hands over an unshared map is
                    // the assignment form `m = put(m, ...)`, where the old map is
                    // unreachable afterwards.
                    (Some(Value::Map(mut m)), Some(Value::Str(k))) => {
                        Arc::make_mut(&mut m).insert(Key::from(k), v);
                        Ok(Value::Map(m))
                    }
                    _ => bad("expected (map, string, any)"),
                }
            }
            "del" => {
                need(2)?;
                let k = a.pop();
                match (a.pop(), k) {
                    (Some(Value::Map(mut m)), Some(Value::Str(k))) => {
                        Arc::make_mut(&mut m).remove(k.as_str());
                        Ok(Value::Map(m))
                    }
                    _ => bad("expected (map, string)"),
                }
            }
            "keys" => {
                need(1)?;
                match &a[0] {
                    Value::Map(m) => Ok(Value::List(Arc::new(m.keys().map(|k| Value::Str(k.to_string())).collect()))),
                    _ => bad("expected map"),
                }
            }
            "json.parse" => {
                need(1)?;
                match &a[0] {
                    Value::Str(s) => Ok(serde_json::from_str::<serde_json::Value>(s).map(|j| Value::from_json(&j)).unwrap_or(Value::Option(None))),
                    _ => bad("expected string"),
                }
            }
            "json.stringify" => {
                need(1)?;
                Ok(Value::Str(a[0].to_json_string()))
            }
            // like respond, but the body is sent as HTML rather than JSON
            "respond_html" => {
                need(2)?;
                let body = a.pop().unwrap_or(Value::Null);
                match a.pop() {
                    Some(Value::Int(s)) if (100..600).contains(&s) => Ok(Value::Map(Arc::new(BTreeMap::from([
                        ("status".into(), Value::Int(s)),
                        ("body".into(), Value::Str(match body {
                            Value::Str(t) => t,
                            other => other.display(),
                        })),
                        (
                            "content_type".into(),
                            Value::Str("text/html; charset=utf-8".to_string()),
                        ),
                    ])))),
                    _ => bad("status must be an int from 100 to 599"),
                }
            }
            "respond" => {
                if a.len() != 2 && a.len() != 3 {
                    return bad("expected (status, body) or (status, body, headers)");
                }
                let extra = if a.len() == 3 {
                    match a.pop() {
                        Some(Value::Map(m)) => {
                            let mut hs = BTreeMap::new();
                            for (k, v) in m.iter() {
                                match v {
                                    Value::Str(s) => {
                                        hs.insert(k.clone(), Value::Str(s.clone()));
                                    }
                                    _ => return bad("response header values must be strings"),
                                }
                            }
                            Some(Value::Map(Arc::new(hs)))
                        }
                        _ => return bad("headers must be a map of string values"),
                    }
                } else {
                    None
                };
                let body = a.pop().unwrap_or(Value::Null);
                match a.pop() {
                    Some(Value::Int(s)) if (100..600).contains(&s) => {
                        let mut m = BTreeMap::from([("status".into(), Value::Int(s)), ("body".into(), body)]);
                        if let Some(hs) = extra {
                            m.insert("headers".into(), hs);
                        }
                        Ok(Value::Map(Arc::new(m)))
                    }
                    _ => bad("status must be an int from 100 to 599"),
                }
            }
            "split" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::Str(s), Value::Str(d)) if !d.is_empty() => Ok(Value::List(Arc::new(s.split(d.as_str()).map(|x| Value::Str(x.to_string())).collect()))),
                    _ => bad("expected (string, non-empty string)"),
                }
            }
            "trim" => {
                need(1)?;
                match &a[0] {
                    Value::Str(s) => Ok(Value::Str(s.trim().to_string())),
                    _ => bad("expected string"),
                }
            }
            "contains" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::Str(s), Value::Str(x)) => Ok(Value::Bool(s.contains(x.as_str()))),
                    (Value::List(l), x) => Ok(Value::Bool(l.contains(x))),
                    _ => bad("expected (string, string) or (list, any)"),
                }
            }
            "is_null" => {
                need(1)?;
                Ok(Value::Bool(a[0] == Value::Null))
            }
            "type_of" => {
                need(1)?;
                Ok(Value::Str(a[0].type_name().to_string()))
            }
            "chars" => match a.as_slice() {
                [Value::Str(s)] => Ok(Value::List(Arc::new(s.chars().map(|c| Value::Str(c.to_string())).collect()))),
                _ => bad("expected (string)"),
            },
            "join" => match a.as_slice() {
                [Value::List(l), Value::Str(sep)] => Ok(Value::Str(l.iter().map(Value::display).collect::<Vec<_>>().join(sep))),
                _ => bad("expected (list, string)"),
            },
            "upper" => match a.as_slice() {
                [Value::Str(s)] => Ok(Value::Str(s.to_uppercase())),
                _ => bad("expected (string)"),
            },
            "lower" => match a.as_slice() {
                [Value::Str(s)] => Ok(Value::Str(s.to_lowercase())),
                _ => bad("expected (string)"),
            },
            "replace" => match a.as_slice() {
                [Value::Str(s), Value::Str(f), Value::Str(t)] if !f.is_empty() => {
                    if t.len() > f.len() && (s.len() / f.len()).saturating_mul(t.len()) > MAX_STRING_BYTES {
                        return bad(&format!("string would exceed the {} MiB limit", MAX_STRING_BYTES >> 20));
                    }
                    Ok(Value::Str(s.replace(f.as_str(), t)))
                }
                _ => bad("expected (string, non-empty string, string)"),
            },
            "substr" => match a.as_slice() {
                // substr(s, start, count) in characters; out-of-range is clamped
                [Value::Str(s), Value::Int(st), Value::Int(n)] if *st >= 0 && *n >= 0 => Ok(Value::Str(s.chars().skip(*st as usize).take(*n as usize).collect())),
                _ => bad("expected (string, non-negative int, non-negative int)"),
            },
            "sort" => match a.as_slice() {
                [Value::List(l)] => {
                    let mut l = (**l).clone();
                    if l.iter().all(|v| matches!(v, Value::Int(_))) {
                        l.sort_by_key(|v| if let Value::Int(i) = v { *i } else { 0 });
                    } else if l.iter().all(|v| matches!(v, Value::Str(_))) {
                        l.sort_by(|x, y| if let (Value::Str(x), Value::Str(y)) = (x, y) { x.cmp(y) } else { std::cmp::Ordering::Equal });
                    } else {
                        return bad("list must hold only ints or only strings");
                    }
                    Ok(Value::Null)
                }
                _ => bad("expected (list)"),
            },
            "starts_with" => match a.as_slice() {
                [Value::Str(s), Value::Str(p)] => Ok(Value::Bool(s.starts_with(p.as_str()))),
                _ => bad("expected (string, string)"),
            },
            "ends_with" => match a.as_slice() {
                [Value::Str(s), Value::Str(p)] => Ok(Value::Bool(s.ends_with(p.as_str()))),
                _ => bad("expected (string, string)"),
            },
            // One line per element. `str::lines` takes the `\r` off a CRLF file
            // and does not answer an empty last line for text that ends in a
            // newline, which is what a program reading a config file wants; the
            // C backend and midad-rt split the same way by hand.
            "lines" => {
                need(1)?;
                match &a[0] {
                    Value::Str(s) => Ok(Value::List(Arc::new(
                        s.lines().map(|l| Value::Str(l.to_string())).collect(),
                    ))),
                    _ => bad("expected (string)"),
                }
            }
            // Percent-encoding for a query string or a path segment: the
            // unreserved set passes through and every other byte of the UTF-8
            // form becomes `%XX`, uppercase. `url_decode` is the inverse and
            // reads `+` as a space, which is what a query string means by it.
            "url_encode" => {
                need(1)?;
                match &a[0] {
                    Value::Str(s) => {
                        let mut out = String::with_capacity(s.len());
                        for b in s.as_bytes() {
                            match b {
                                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.'
                                | b'~' => out.push(*b as char),
                                _ => out.push_str(&format!("%{b:02X}")),
                            }
                        }
                        Ok(Value::Str(out))
                    }
                    _ => bad("expected (string)"),
                }
            }
            "url_decode" => {
                need(1)?;
                match &a[0] {
                    Value::Str(s) => {
                        let bytes = s.as_bytes();
                        let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
                        let mut i = 0;
                        while i < bytes.len() {
                            match bytes[i] {
                                b'%' => {
                                    if i + 2 >= bytes.len() {
                                        return rt(span, "`url_decode`: a `%` needs two hex digits");
                                    }
                                    let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                                    match u8::from_str_radix(hex, 16) {
                                        Ok(v) => {
                                            out.push(v);
                                            i += 3;
                                        }
                                        Err(_) => {
                                            return rt(
                                                span,
                                                "`url_decode`: a `%` needs two hex digits",
                                            )
                                        }
                                    }
                                }
                                b'+' => {
                                    out.push(b' ');
                                    i += 1;
                                }
                                c => {
                                    out.push(c);
                                    i += 1;
                                }
                            }
                        }
                        match String::from_utf8(out) {
                            Ok(v) => Ok(Value::Str(v)),
                            Err(_) => rt(span, "`url_decode`: the escapes are not valid UTF-8"),
                        }
                    }
                    _ => bad("expected (string)"),
                }
            }
            // `at` stops the program on an index outside the list; this answers
            // the default instead, which is the only way to read "the third item
            // if there is one" without a length check first.
            "at_or" => {
                need(3)?;
                match (&a[0], &a[1]) {
                    (Value::List(l), Value::Int(i)) => match usize::try_from(*i).ok().filter(|i| *i < l.len()) {
                        Some(i) => Ok(l[i].clone()),
                        None => Ok(a[2].clone()),
                    },
                    _ => bad("expected (list, int, any)"),
                }
            }
            // SHA-256 and HMAC-SHA-256 answer lowercase hex: 64 characters,
            // the same bytes on every backend. The key is a string like the
            // message.
            "crypto.sha256" => {
                need(1)?;
                match &a[0] {
                    Value::Str(s) => Ok(Value::Str(crate::sha256::to_hex(&crate::sha256::sha256(s.as_bytes())))),
                    _ => bad("expected (string)"),
                }
            }
            "crypto.hmac_sha256" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::Str(k), Value::Str(m)) => Ok(Value::Str(crate::sha256::to_hex(&crate::sha256::hmac_sha256(k.as_bytes(), m.as_bytes())))),
                    _ => bad("expected (key string, message string)"),
                }
            }
            // PBKDF2-HMAC-SHA256, hex encoded. Iterations are capped so a
            // program cannot turn one request into an unbounded amount of work
            // by accident: the cap is 5,000,000 and the message says so.
            "crypto.pbkdf2_sha256" => {
                need(4)?;
                match (&a[0], &a[1], &a[2], &a[3]) {
                    (Value::Str(pw), Value::Str(salt), Value::Int(it), Value::Int(len)) => {
                        if *it < 1 || *it > 5_000_000 {
                            return rt(span, format!("`crypto.pbkdf2_sha256` iterations must be 1 to 5000000, got {it}"));
                        }
                        if *len < 1 || *len > 1024 {
                            return rt(span, format!("`crypto.pbkdf2_sha256` length must be 1 to 1024 bytes, got {len}"));
                        }
                        let out = crate::sha256::pbkdf2_sha256(pw.as_bytes(), salt.as_bytes(), *it as u32, *len as usize);
                        Ok(Value::Str(crate::sha256::to_hex(&out)))
                    }
                    _ => bad("expected (password string, salt string, iterations number, length number)"),
                }
            }
            "hex.encode" => {
                need(1)?;
                match &a[0] {
                    Value::Str(s) => Ok(Value::Str(crate::sha256::to_hex(s.as_bytes()))),
                    _ => bad("expected (string)"),
                }
            }
            // Bytes that are not UTF-8 have no string to be, so this answers
            // None instead of replacing them.
            "hex.decode" => {
                need(1)?;
                match &a[0] {
                    Value::Str(s) => match crate::sha256::from_hex(s) {
                        Some(bytes) => match String::from_utf8(bytes) {
                            Ok(text) => Ok(Value::Option(Some(Box::new(Value::Str(text))))),
                            Err(_) => Ok(Value::Option(None)),
                        },
                        None => Ok(Value::Option(None)),
                    },
                    _ => bad("expected (string)"),
                }
            }
            // Bytes from the system's generator (the operating system's, or the
            // page's in a browser), hex encoded. The only builtin whose answer is
            // not reproducible, so it is named for what it is and capped at 1024
            // bytes.
            "random.hex" => {
                need(1)?;
                match &a[0] {
                    Value::Int(n) if (0..=1024).contains(n) => {
                        let mut buf = vec![0u8; *n as usize];
                        match crate::clock::fill_random(&mut buf) {
                            Ok(()) => Ok(Value::Str(crate::sha256::to_hex(&buf))),
                            Err(e) => rt(span, format!("`random.hex` could not read the system's generator: {e}")),
                        }
                    }
                    _ => bad("expected (number of bytes, 0 to 1024)"),
                }
            }
            "time.now" => {
                need(0)?;
                Ok(Value::Int(crate::clock::wall_ms()))
            }
            // epoch milliseconds -> "YYYY-MM-DDTHH:MM:SS.mmmZ" in UTC, or in the
            // offset the caller names: `time.iso(ms, "+02:00")`. The second
            // argument is a fixed offset, not a zone. No timezone database is
            // bundled, so a name such as "Africa/Cairo" is refused rather than
            // guessed at: a wrong offset is worse than a missing one.
            "time.iso" | "time.date" => {
                if !(1..=2).contains(&a.len()) {
                    return rt(span, format!("`{name}` takes a millisecond count and an optional offset, got {} argument(s)", a.len()));
                }
                let off = match a.get(1) {
                    None => 0,
                    Some(Value::Str(s)) => match offset_minutes(s) {
                        Some(m) => m,
                        None => {
                            return rt(
                                span,
                                format!("`{name}`: an offset looks like \"+02:00\", \"-05:00\" or \"Z\", got \"{s}\""),
                            )
                        }
                    },
                    Some(_) => return bad("expected a string offset such as \"+02:00\""),
                };
                match &a[0] {
                    Value::Int(ms) => {
                        let text = iso_from_ms_at(*ms, off);
                        Ok(Value::Str(if name == "time.iso" { text } else { text[..10].to_string() }))
                    }
                    _ => bad("expected int (epoch milliseconds)"),
                }
            }
            // epoch milliseconds -> an ISO timestamp in a named zone, using the
            // offset that zone has at that instant: `time.zone(ms, "Africa/Cairo")`
            "time.zone" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::Int(ms), Value::Str(name)) => match crate::tzif::load(name) {
                        Some(z) => Ok(Value::Str(iso_from_ms_at(*ms, i64::from(z.offset_minutes(*ms))))),
                        None => rt(span, format!("`time.zone`: no time zone named \"{name}\" in this machine's database")),
                    },
                    (Value::Int(_), _) => bad("expected (epoch milliseconds, zone name)"),
                    _ => bad("expected int (epoch milliseconds)"),
                }
            }
            // a local time and the zone it is local to -> epoch milliseconds,
            // None when that local time does not exist
            "time.parse_zone" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::Str(text), Value::Str(name)) => {
                        let Some(zone) = crate::tzif::load(name) else {
                            return rt(span, format!("`time.parse_zone`: no time zone named \"{name}\" in this machine's database"));
                        };
                        Ok(Value::Option(ms_from_iso_in(text, &zone).map(|ms| Box::new(Value::Int(ms)))))
                    }
                    (Value::Str(_), _) => bad("expected (text, zone name)"),
                    _ => bad("expected string"),
                }
            }
            // ISO-8601 -> epoch milliseconds, None when the text is not a date
            "time.parse" => {
                need(1)?;
                match &a[0] {
                    Value::Str(s) => Ok(Value::Option(ms_from_iso(s).map(|ms| Box::new(Value::Int(ms))))),
                    _ => bad("expected string"),
                }
            }
            // shift by whole days; DST does not exist in UTC, so this is exact
            "time.add_days" => {
                need(2)?;
                match (&a[0], &a[1]) {
                    (Value::Int(ms), Value::Int(days)) => days
                        .checked_mul(86_400_000)
                        .and_then(|d| ms.checked_add(d))
                        .map(Value::Int)
                        .ok_or(())
                        .or_else(|_| bad("date out of range")),
                    _ => bad("expected (int, int)"),
                }
            }
            "eval_source" => {
                need(1)?;
                match &a[0] {
                    Value::Str(src) => {
                        if !perms.eval {
                            return rt(span, "`eval_source` requires `eval: true` in permissions");
                        }
                        let r = crate::sandbox::run(src, 200_000, 800, 16 * 1024);
                        Ok(Value::Map(Arc::new(BTreeMap::from([
                            ("ok".into(), Value::Bool(r.ok)),
                            ("output".into(), Value::Str(r.output)),
                            ("error".into(), Value::Str(r.error)),
                        ]))))
                    }
                    _ => bad("expected a source string"),
                }
            }
            "db.open" => {
                need(1)?;
                match &a[0] {
                    Value::Str(path) => {
                        if !crate::check::fs_ok_runtime(&perms.db, path, &self.prog.dir) {
                            return rt(span, format!("`db.open` on \"{path}\" denied: missing `db` permission"));
                        }
                        let at = crate::check::anchored(&self.prog.dir, path).to_string_lossy().into_owned();
                        match crate::db::open(&at) {
                            Ok(h) => Ok(Value::Int(h)),
                            Err(e) => rt(span, e),
                        }
                    }
                    _ => bad("expected (path string)"),
                }
            }
            "db.close" => {
                need(1)?;
                match &a[0] {
                    Value::Int(h) => match crate::db::close(*h) {
                        Ok(()) => Ok(Value::Null),
                        Err(e) => rt(span, e),
                    },
                    _ => bad("expected (connection)"),
                }
            }
            "db.query" => {
                need(3)?;
                match (&a[0], &a[1], &a[2]) {
                    (Value::Int(h), Value::Str(sql), Value::List(params)) => {
                        match crate::db::query(*h, sql, params) {
                            Ok(v) => Ok(v),
                            Err(e) => rt(span, e),
                        }
                    }
                    _ => bad("expected (connection, sql string, list of parameters)"),
                }
            }
            "db.begin" | "db.commit" | "db.rollback" => {
                need(1)?;
                match &a[0] {
                    Value::Int(h) => {
                        let r = match name {
                            "db.begin" => crate::db::begin(*h),
                            "db.commit" => crate::db::commit(*h),
                            _ => crate::db::rollback(*h),
                        };
                        match r {
                            Ok(()) => Ok(Value::Null),
                            Err(e) => rt(span, e),
                        }
                    }
                    _ => bad("expected (connection)"),
                }
            }
            "db.exec" => {
                need(3)?;
                match (&a[0], &a[1], &a[2]) {
                    (Value::Int(h), Value::Str(sql), Value::List(params)) => {
                        match crate::db::exec(*h, sql, params) {
                            Ok(n) => Ok(Value::Int(n)),
                            Err(e) => rt(span, e),
                        }
                    }
                    _ => bad("expected (connection, sql string, list of parameters)"),
                }
            }
            "fs.read" | "fs.write" | "env.get" => {
                let (list, what) = match name {
                    "fs.read" => (&perms.fs_read, "fs_read"),
                    "fs.write" => (&perms.fs_write, "fs_write"),
                    _ => (&perms.env, "env"),
                };
                let Some(Value::Str(target)) = a.first().cloned() else { return bad("first argument must be a string") };
                let allowed = match name {
                    "fs.read" | "fs.write" => fs_ok_runtime(list, &target, &self.prog.dir),
                    _ => has_perm(list, &target),
                };
                if !allowed {
                    return rt(span, format!("`{name}` on \"{target}\" denied: missing `{what}` permission"));
                }
                let at = crate::check::anchored(&self.prog.dir, &target).to_string_lossy().into_owned();
                match name {
                    "fs.read" => match read_text_capped(&at) {
                        Ok(Some(s)) => Ok(Value::Str(s)),
                        Ok(None) => rt(span, format!("cannot read `{target}`")),
                        Err(e) => rt(span, e),
                    },
                    "env.get" => Ok(Value::Str(std::env::var(&target).unwrap_or_default())),
                    _ => match a.get(1) {
                        Some(Value::Str(c)) => {
                            if c.len() as u64 > MAX_FILE_BYTES {
                                return rt(span, format!("`fs.write` refused \"{target}\": {} bytes of contents is over the 16 MiB (16777216 byte) limit", c.len()));
                            }
                            Ok(match std::fs::write(&at, c) {
                                Ok(()) => Value::Res(Ok(Box::new(Value::Int(c.len() as i64)))),
                                Err(e) => Value::Res(Err(Box::new(Value::Str(format!("{e}: {target}"))))),
                            })
                        }
                        _ => bad("second argument must be a string"),
                    },
                }
            }
            // A test's two assertions. `midad test` runs them, and the checker
            // learns the same two names through `testrun::test_builtin`, because
            // a `test` body is the only place they are allowed: a program that
            // calls one from `exec`, a function, a route or a command is refused
            // with `unknown function` before it runs.
            "assert" => {
                need(1)?;
                match &a[0] {
                    Value::Bool(true) => Ok(Value::Null),
                    Value::Bool(false) => rt(span, "assertion failed"),
                    _ => bad("expected a boolean"),
                }
            }
            "assert_eq" => {
                need(2)?;
                if a[0] == a[1] {
                    Ok(Value::Null)
                } else {
                    // Both sides, because a test that fails without saying what
                    // it got is a test someone has to debug.
                    rt(span, format!("assert_eq failed: got {}, expected {}", a[0].display(), a[1].display()))
                }
            }
            _ => rt(span, format!("unknown function `{name}`")),
        }
    }
}

/// Hop limit for `http_get`: a redirect chain is followed, but every hop is
/// checked against the `net` grant, so a granted host cannot bounce the request
/// to a host the program was never given.
#[cfg(feature = "http")]
const MAX_REDIRECTS: usize = 3;

/// `http_get` bounded by the request deadline when the program runs under one.
///
/// The fetch blocks, and a blocking call on the worker's thread cannot be
/// interrupted, so the request waits for it only as long as its own budget
/// allows and then answers. Without this the deadline was checked between
/// interpreter steps, which never happens inside the call: one slow or absent
/// host held the slot for the client's own 30 s timeout, and a route that called
/// back into the same server never returned at all.
/// `http_get` as a value: the body when there is one, None when the answer had
/// none.
#[cfg(feature = "http")]
fn http_get_value(url: &str, net: &[String], span: Span, dir: &std::path::Path, deadline: Option<crate::clock::Instant>) -> R<Value> {
    Ok(match http_get_with_deadline(url, net, span, dir, deadline)? {
        Some(s) => Value::Option(Some(Box::new(Value::Str(s)))),
        None => Value::Option(None),
    })
}

/// The same builtin in a build with no HTTP client: a browser has no socket to
/// open, so the call is refused by name. The refusal says what the build cannot
/// do, never that the program is wrong.
#[cfg(not(feature = "http"))]
fn http_get_value(url: &str, _net: &[String], span: Span, _dir: &std::path::Path, _deadline: Option<crate::clock::Instant>) -> R<Value> {
    rt(span, format!("`http_get` on \"{url}\" is not available in this build: it has no network access"))
}

#[cfg(feature = "http")]
fn http_get_with_deadline(url: &str, net: &[String], span: Span, dir: &std::path::Path, deadline: Option<crate::clock::Instant>) -> R<Option<String>> {
    let Some(deadline) = deadline else {
        return http_get_follow(url, net, span, dir);
    };
    let remaining = deadline.saturating_duration_since(crate::clock::Instant::now());
    if remaining.is_zero() {
        return rt(span, format!("`http_get` on \"{url}\" ran out of time before the request could be made"));
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let target = url.to_string();
    let grants = net.to_vec();
    let base = dir.to_path_buf();
    let _worker = std::thread::spawn(move || {
        let _ = tx.send(http_get_follow(&target, &grants, span, &base));
    });
    match rx.recv_timeout(remaining) {
        Ok(r) => r,
        Err(_) => rt(span, format!("`http_get` on \"{url}\" did not answer within the request budget")),
    }
}

#[cfg(feature = "http")]
fn http_get_follow(url: &str, net: &[String], span: Span, dir: &std::path::Path) -> R<Option<String>> {
    let mut current = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        if !perm_ok("net", net, &current, dir) {
            return rt(span, format!("`http_get` on \"{current}\" denied: missing `net` permission"));
        }
        let pin = match crate::netguard::plan(&current, net) {
            Ok(p) => p,
            Err(crate::netguard::Refusal::NoHost) => return Ok(None),
            Err(crate::netguard::Refusal::Denied(why)) => return rt(span, format!("`http_get` on \"{current}\" denied: {why}")),
        };
        let Some((status, location, body)) = midad_net::client::fetch_once(&current, pin.as_ref()) else { return Ok(None) };
        if (300..400).contains(&status) && !location.is_empty() {
            current = match midad_net::client::absolute_location(&current, &location) {
                Some(l) => l,
                None => return Ok(None),
            };
            continue;
        }
        if (200..300).contains(&status) {
            return Ok(Some(body));
        }
        return Ok(None);
    }
    Ok(None)
}

#[cfg(feature = "http")]
fn http_post_follow(url: &str, body: &str, ctype: &str, net: &[String], span: Span, dir: &std::path::Path) -> R<Option<String>> {
    if !perm_ok("net", net, url, dir) {
        return rt(span, format!("`http_post` on \"{url}\" denied: missing `net` permission"));
    }
    let pin = match crate::netguard::plan(url, net) {
        Ok(p) => p,
        Err(crate::netguard::Refusal::NoHost) => return Ok(None),
        Err(crate::netguard::Refusal::Denied(why)) => return rt(span, format!("`http_post` on \"{url}\" denied: {why}")),
    };
    let Some((status, out)) = midad_net::client::fetch_post(url, pin.as_ref(), body, ctype) else { return Ok(None) };
    if (200..300).contains(&status) {
        return Ok(Some(out));
    }
    Ok(None)
}

/// `http_post` as a value: the body of a 2xx answer, None for anything else,
/// including a redirect. A POST that is answered with a redirect was not
/// delivered, and following it would send the body twice.
#[cfg(feature = "http")]
fn http_post_value(url: &str, body: &str, ctype: &str, net: &[String], span: Span, dir: &std::path::Path, deadline: Option<crate::clock::Instant>) -> R<Value> {
    Ok(match http_post_with_deadline(url, body, ctype, net, span, dir, deadline)? {
        Some(s) => Value::Option(Some(Box::new(Value::Str(s)))),
        None => Value::Option(None),
    })
}

/// The same builtin in a build with no HTTP client, refused by name.
#[cfg(not(feature = "http"))]
fn http_post_value(url: &str, _body: &str, _ctype: &str, _net: &[String], span: Span, _dir: &std::path::Path, _deadline: Option<crate::clock::Instant>) -> R<Value> {
    rt(span, format!("`http_post` on \"{url}\" is not available in this build: it has no network access"))
}

#[cfg(feature = "http")]
fn http_post_with_deadline(url: &str, body: &str, ctype: &str, net: &[String], span: Span, dir: &std::path::Path, deadline: Option<crate::clock::Instant>) -> R<Option<String>> {
    let Some(deadline) = deadline else {
        return http_post_follow(url, body, ctype, net, span, dir);
    };
    let remaining = deadline.saturating_duration_since(crate::clock::Instant::now());
    if remaining.is_zero() {
        return rt(span, format!("`http_post` on \"{url}\" ran out of time before the request could be made"));
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let target = url.to_string();
    let payload = body.to_string();
    let kind = ctype.to_string();
    let grants = net.to_vec();
    let base = dir.to_path_buf();
    let _worker = std::thread::spawn(move || {
        let _ = tx.send(http_post_follow(&target, &payload, &kind, &grants, span, &base));
    });
    match rx.recv_timeout(remaining) {
        Ok(r) => r,
        Err(_) => rt(span, format!("`http_post` on \"{url}\" did not answer within the request budget")),
    }
}


/// The most a single file read or write may move, the same 16 MiB a fetched
/// body is capped at. A request that reads a path it did not choose must not be
/// able to take the process down by finding a big file there.
pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

fn over_file_cap(path: &str, len: u64) -> String {
    format!("`read_file` refused \"{path}\": {len} bytes is over the 16 MiB (16777216 byte) limit")
}

/// Read a file as text with the cap applied before the read and again on what
/// came back, so a file that grows between the two is still refused. A file
/// over the cap is a named error; every other failure is `None`, as before.
fn read_text_capped(path: &str) -> Result<Option<String>, String> {
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() > MAX_FILE_BYTES {
            return Err(over_file_cap(path, meta.len()));
        }
    }
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return Ok(None),
    };
    let mut buf = Vec::new();
    let mut limited = std::io::Read::take(&mut f, MAX_FILE_BYTES + 1);
    if std::io::Read::read_to_end(&mut limited, &mut buf).is_err() {
        return Ok(None);
    }
    if buf.len() as u64 > MAX_FILE_BYTES {
        return Err(over_file_cap(path, buf.len() as u64));
    }
    Ok(String::from_utf8(buf).ok())
}




/// Days since 1970-01-01 to a civil date, Howard Hinnant's algorithm.
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Civil date to days since 1970-01-01.
pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// `ms` rendered in the offset `off_min` minutes east of UTC. Zero still prints
/// `Z`, so a program that passes "UTC" and one that passes no offset at all get
/// the same string.
fn iso_from_ms_at(ms: i64, off_min: i64) -> String {
    let local = ms.saturating_add(off_min * 60_000);
    let days = local.div_euclid(86_400_000);
    let rem = local.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    let (hh, mm, ss, mmm) = (rem / 3_600_000, (rem / 60_000) % 60, (rem / 1000) % 60, rem % 1000);
    let suffix = if off_min == 0 {
        "Z".to_string()
    } else {
        let sign = if off_min < 0 { '-' } else { '+' };
        let total = off_min.abs();
        format!("{sign}{:02}:{:02}", total / 60, total % 60)
    };
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{mmm:03}{suffix}")
}

/// An offset a program names: `Z` or `UTC` for zero, otherwise `+HH:MM` or
/// `-HH:MM`, at most 14 hours either way, which is as far as a real place goes.
/// `None` for anything else so the caller can refuse it by name; a name such as
/// "Europe/London" is `None` too, because there is no database here to resolve
/// it against and a guess would be wrong half the year.
fn offset_minutes(s: &str) -> Option<i64> {
    let t = s.trim();
    if t.eq_ignore_ascii_case("z") || t.eq_ignore_ascii_case("utc") {
        return Some(0);
    }
    let b = t.as_bytes();
    if b.len() != 6 || b[3] != b':' {
        return None;
    }
    let sign = match b[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let hh: i64 = t[1..3].parse().ok()?;
    let mm: i64 = t[4..6].parse().ok()?;
    if mm > 59 || hh * 60 + mm > 14 * 60 {
        return None;
    }
    Some(sign * (hh * 60 + mm))
}

/// Parse `YYYY-MM-DD`, `YYYY-MM-DDTHH:MM`, `...:SS`, optional `.mmm`, optional
/// `Z` or `+HH:MM` / `-HH:MM`. Returns None for anything else instead of failing
/// the program.
fn ms_from_iso(s: &str) -> Option<i64> {
    ms_from_iso_parts(s).map(|(ms, _)| ms)
}

/// The same parse, and whether the text named an offset of its own.
fn ms_from_iso_parts(s: &str) -> Option<(i64, bool)> {
    let t = s.trim();
    let (date, rest) = match t.split_once(['T', ' ']) {
        Some((d, r)) => (d, Some(r)),
        None => (t, None),
    };
    let mut dp = date.split('-');
    let y: i64 = dp.next()?.parse().ok()?;
    let m: u32 = dp.next()?.parse().ok()?;
    let d: u32 = dp.next()?.parse().ok()?;
    if dp.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(1..=9999).contains(&y) {
        return None;
    }
    let mut secs: i64 = 0;
    let mut millis: i64 = 0;
    let mut offset_min: i64 = 0;
    let mut named_offset = false;
    if let Some(rest) = rest {
        let mut body = rest.trim();
        if let Some(b) = body.strip_suffix(['Z', 'z']) {
            body = b;
            named_offset = true;
        } else if let Some(pos) = body.rfind(['+', '-']) {
            named_offset = true;
            let sign = if body.as_bytes()[pos] == b'+' { 1 } else { -1 };
            let off = &body[pos + 1..];
            let (oh, om) = off.split_once(':')?;
            let oh: i64 = oh.parse().ok()?;
            let om: i64 = om.parse().ok()?;
            if oh > 23 || om > 59 {
                return None;
            }
            offset_min = sign * (oh * 60 + om);
            body = &body[..pos];
        }
        let mut tp = body.split(':');
        let hh: i64 = tp.next()?.parse().ok()?;
        let mm: i64 = tp.next()?.parse().ok()?;
        let ss_part = tp.next();
        if hh > 23 || mm > 59 {
            return None;
        }
        if let Some(sp) = ss_part {
            let (ss, frac) = match sp.split_once('.') {
                Some((a, b)) => (a, Some(b)),
                None => (sp, None),
            };
            let ss: i64 = ss.parse().ok()?;
            if ss > 60 {
                return None;
            }
            secs = ss;
            if let Some(f) = frac {
                let mut f = f.to_string();
                f.truncate(3);
                while f.len() < 3 {
                    f.push('0');
                }
                millis = f.parse().ok()?;
            }
        }
        if tp.next().is_some() {
            return None;
        }
        secs += hh * 3600 + mm * 60;
    }
    let days = days_from_civil(y, m, d);
    Some((days * 86_400_000 + secs * 1000 + millis - offset_min * 60_000, named_offset))
}

/// A wall-clock time read in a named zone.
///
/// The text must not carry an offset of its own: a local time and the zone it
/// is local to are the two halves of one answer, and a third would be a
/// contradiction. A local time that the zone skips, when clocks go forward, is
/// `None`; one that happens twice, when they go back, is the earlier instant,
/// which is the rule `docs/TIME.md` states.
fn ms_from_iso_in(s: &str, zone: &crate::tzif::Zone) -> Option<i64> {
    let (local, named_offset) = ms_from_iso_parts(s)?;
    if named_offset {
        return None;
    }
    // The offset in force a day either side brackets the two candidates for a
    // local time; an offset that reproduces itself is one that actually exists.
    let mut best: Option<i64> = None;
    for off in [zone.offset_minutes(local - 86_400_000), zone.offset_minutes(local + 86_400_000)] {
        let t = local - i64::from(off) * 60_000;
        if zone.offset_minutes(t) == off {
            best = Some(best.map_or(t, |b: i64| b.min(t)));
        }
    }
    best
}

fn err_response(status: i64, msg: &str) -> Response {
    Response {
        headers: Vec::new(),
        not_found: false,
        body_json: None,
        status,
        body: Value::Map(Arc::new(BTreeMap::from([("error".into(), Value::Str(msg.to_string()))]))),
        content_type: None,
    }
}

fn type_ok(t: Type, v: &Value) -> bool {
    matches!(
        (t, v),
        (Type::Any, _)
            | (Type::Void, Value::Null)
            | (Type::Int, Value::Int(_))
            | (Type::Float, Value::Float(_))
            | (Type::Str, Value::Str(_))
            | (Type::Bool, Value::Bool(_))
            | (Type::List, Value::List(_))
            | (Type::Map, Value::Map(_))
            | (Type::Opt, Value::Option(_))
            | (Type::Res, Value::Res(_))
    )
}

/// The longest string a program may build, in bytes. Fuel and the deadline bound
/// CPU, not memory: `s = s + s` forty times is forty steps and a terabyte, so the
/// process was killed by the OS instead of failing with an error. This caps the
/// operations that can grow one value by a large factor in one step.
pub const MAX_STRING_BYTES: usize = 64 * 1024 * 1024;

/// The longest list a program may build with `push`.
pub const MAX_LIST_LEN: usize = 4 * 1024 * 1024;

fn binop(op: &BinOp, a: Value, b: Value, span: Span) -> R<Value> {
    use BinOp::*;
    use Value::*;
    let ovf = || rt(span, "integer overflow");
    Ok(match (op, a, b) {
        (Add, Int(x), Int(y)) => Int(x.checked_add(y).ok_or(()).or_else(|_| ovf())?),
        (Sub, Int(x), Int(y)) => Int(x.checked_sub(y).ok_or(()).or_else(|_| ovf())?),
        (Mul, Int(x), Int(y)) => Int(x.checked_mul(y).ok_or(()).or_else(|_| ovf())?),
        (Div, Int(_), Int(0)) | (Rem, Int(_), Int(0)) => return rt(span, "division by zero"),
        // `/` is real division on every pair of numbers.
        (Div, Int(x), Int(y)) => Float(x as f64 / y as f64),
        (Div, Int(x), Float(y)) => Float(x as f64 / y),
        (Div, Float(x), Int(y)) => Float(x / y as f64),
        (Rem, Int(x), Int(y)) => Int(x.checked_rem(y).ok_or(()).or_else(|_| ovf())?),
        (Add, Float(x), Float(y)) => Float(x + y),
        (Sub, Float(x), Float(y)) => Float(x - y),
        (Mul, Float(x), Float(y)) => Float(x * y),
        (Div, Float(x), Float(y)) => Float(x / y),
        (Rem, Float(x), Float(y)) => Float(x % y),
        (Add, Str(x), Str(y)) => {
            if x.len().saturating_add(y.len()) > MAX_STRING_BYTES {
                return rt(span, format!("string would exceed the {} MiB limit", MAX_STRING_BYTES >> 20));
            }
            Str(x + &y)
        }
        (Eq, x, y) => Bool(x == y),
        (Ne, x, y) => Bool(x != y),
        (Lt, Int(x), Int(y)) => Bool(x < y),
        (Le, Int(x), Int(y)) => Bool(x <= y),
        (Gt, Int(x), Int(y)) => Bool(x > y),
        (Ge, Int(x), Int(y)) => Bool(x >= y),
        // strings compare lexicographically (ISO dates sort correctly)
        (Lt, Str(x), Str(y)) => Bool(x < y),
        (Le, Str(x), Str(y)) => Bool(x <= y),
        (Gt, Str(x), Str(y)) => Bool(x > y),
        (Ge, Str(x), Str(y)) => Bool(x >= y),
        (Lt, Float(x), Float(y)) => Bool(x < y),
        (Le, Float(x), Float(y)) => Bool(x <= y),
        (Gt, Float(x), Float(y)) => Bool(x > y),
        (Ge, Float(x), Float(y)) => Bool(x >= y),
        (_, x, y) => return rt(span, format!("operator cannot combine {} and {}", x.type_name(), y.type_name())),
    })
}

/// Call a native (C ABI) function.
///
/// What crosses: `number` as a C `long` (64-bit), `float` as `double`, and
/// `boolean` as an `int` holding 0 or 1. A `string` does not cross yet: a midad
/// string is a reference-counted object, not a `char *`, so the checker refuses
/// one in an extern signature instead of passing a pointer that would be wrong.
///
/// A bridge with no library names a symbol the build linked into the program,
/// so it is resolved against the process image. Anything else opens the library
/// the declaration named.
#[cfg(all(feature = "ffi", unix))]
#[allow(unsafe_code)]
pub(crate) fn ffi_call(n: &NativeBridge<'_>, a: &[Value], span: Span) -> R<Value> {
    if a.len() != n.params.len() {
        return rt(span, format!("`{}` takes {} argument(s)", n.name, n.params.len()));
    }
    if n.params.len() > 3 {
        return rt(span, format!("`{}` takes more than 3 arguments, which a native call does not support", n.name));
    }
    /// One argument as the ABI carries it: the integer class or the float class.
    #[derive(Clone, Copy)]
    enum Abi {
        I(i64),
        F(f64),
    }
    let mut av = Vec::with_capacity(a.len());
    for (v, t) in a.iter().zip(&n.params) {
        av.push(match (v, t) {
            (Value::Int(x), Type::Int) => Abi::I(*x),
            (Value::Bool(b), Type::Bool) => Abi::I(*b as i64),
            (Value::Float(f), Type::Float) => Abi::F(*f),
            _ => return rt(span, format!("`{}`: argument type mismatch", n.name)),
        });
    }
    // SAFETY: the program declared this signature and granted `ffi`; a wrong
    // declaration is undefined behavior in the callee, as in any FFI.
    unsafe {
        let handle = if n.lib.is_empty() {
            libloading::os::unix::Library::this()
        } else {
            libloading::os::unix::Library::new(n.lib)
                .map_err(|e| RuntimeError { message: format!("cannot load `{}`: {e}", n.lib), span })?
        };
        let sym = n.symbol.as_bytes();
        let missing = |e: libloading::Error| RuntimeError { message: format!("`{}`: {e}", n.symbol), span };
        // Integers and floats travel in different registers, so the call's own
        // type is the shape of its arguments: one arm per class pattern, with
        // the return type chosen inside. A boolean is an `int` on the way out,
        // which is read as an i32 and normalised, so a callee that leaves the
        // high half of the register set cannot turn `true` into `false`.
        macro_rules! shape {
            ([$($p:ty),*], [$($x:expr),*]) => {{
                match n.ret {
                    Type::Float => {
                        let f: libloading::os::unix::Symbol<unsafe extern "C" fn($($p),*) -> f64> = handle.get(sym).map_err(missing)?;
                        Value::Float((*f)($($x),*))
                    }
                    Type::Bool => {
                        let f: libloading::os::unix::Symbol<unsafe extern "C" fn($($p),*) -> i32> = handle.get(sym).map_err(missing)?;
                        Value::Bool((*f)($($x),*) != 0)
                    }
                    Type::Void => {
                        let f: libloading::os::unix::Symbol<unsafe extern "C" fn($($p),*)> = handle.get(sym).map_err(missing)?;
                        (*f)($($x),*);
                        Value::Null
                    }
                    _ => {
                        let f: libloading::os::unix::Symbol<unsafe extern "C" fn($($p),*) -> i64> = handle.get(sym).map_err(missing)?;
                        Value::Int((*f)($($x),*))
                    }
                }
            }};
        }
        Ok(match &av[..] {
            [] => shape!([], []),
            [Abi::I(x)] => shape!([i64], [*x]),
            [Abi::F(x)] => shape!([f64], [*x]),
            [Abi::I(x), Abi::I(y)] => shape!([i64, i64], [*x, *y]),
            [Abi::I(x), Abi::F(y)] => shape!([i64, f64], [*x, *y]),
            [Abi::F(x), Abi::I(y)] => shape!([f64, i64], [*x, *y]),
            [Abi::F(x), Abi::F(y)] => shape!([f64, f64], [*x, *y]),
            [Abi::I(x), Abi::I(y), Abi::I(z)] => shape!([i64, i64, i64], [*x, *y, *z]),
            [Abi::I(x), Abi::I(y), Abi::F(z)] => shape!([i64, i64, f64], [*x, *y, *z]),
            [Abi::I(x), Abi::F(y), Abi::I(z)] => shape!([i64, f64, i64], [*x, *y, *z]),
            [Abi::I(x), Abi::F(y), Abi::F(z)] => shape!([i64, f64, f64], [*x, *y, *z]),
            [Abi::F(x), Abi::I(y), Abi::I(z)] => shape!([f64, i64, i64], [*x, *y, *z]),
            [Abi::F(x), Abi::I(y), Abi::F(z)] => shape!([f64, i64, f64], [*x, *y, *z]),
            [Abi::F(x), Abi::F(y), Abi::I(z)] => shape!([f64, f64, i64], [*x, *y, *z]),
            [Abi::F(x), Abi::F(y), Abi::F(z)] => shape!([f64, f64, f64], [*x, *y, *z]),
            _ => return rt(span, format!("`{}`: unsupported native signature", n.name)),
        })
    }
}

/// The same call where the process image cannot be searched for a linked
/// symbol: the interpreter resolves an `extern "C"` declaration only on a unix
/// host, where the build's `RTLD_GLOBAL` objects are in the global scope. A
/// program built with `--backend c` calls the symbol directly instead.
#[cfg(all(feature = "ffi", not(unix)))]
#[allow(unsafe_code)]
pub(crate) fn ffi_call(n: &NativeBridge<'_>, a: &[Value], span: Span) -> R<Value> {
    if n.lib.is_empty() {
        return rt(span, format!("`{}` is a linked symbol, which the interpreter resolves only on a unix host: build with --backend c", n.name));
    }
    if a.len() != n.params.len() {
        return rt(span, format!("`{}` takes {} argument(s)", n.name, n.params.len()));
    }
    let all_int = n.params.iter().all(|t| *t == Type::Int) && n.ret == Type::Int;
    let all_float = n.params.iter().all(|t| *t == Type::Float) && n.ret == Type::Float;
    if !(all_int || all_float) || n.params.len() > 3 {
        return rt(span, "unsupported native signature: only all-int or all-float with at most 3 parameters");
    }
    // SAFETY: the user declared this library and signature and granted `ffi`;
    // a wrong declaration is undefined behavior in the callee, as in any FFI.
    unsafe {
        let lib = libloading::Library::new(n.lib).map_err(|e| RuntimeError { message: format!("cannot load `{}`: {e}", n.lib), span })?;
        let sym = n.symbol.as_bytes();
        macro_rules! call {
            ($t:ty, $conv:expr, $wrap:expr) => {{
                let vals: Vec<$t> = a.iter().filter_map($conv).collect();
                if vals.len() != a.len() {
                    return rt(span, "native argument type mismatch");
                }
                match vals.as_slice() {
                    [] => {
                        let f: libloading::Symbol<unsafe extern "C" fn() -> $t> = lib.get(sym).map_err(|e| RuntimeError { message: e.to_string(), span })?;
                        $wrap(f())
                    }
                    [x] => {
                        let f: libloading::Symbol<unsafe extern "C" fn($t) -> $t> = lib.get(sym).map_err(|e| RuntimeError { message: e.to_string(), span })?;
                        $wrap(f(*x))
                    }
                    [x, y] => {
                        let f: libloading::Symbol<unsafe extern "C" fn($t, $t) -> $t> = lib.get(sym).map_err(|e| RuntimeError { message: e.to_string(), span })?;
                        $wrap(f(*x, *y))
                    }
                    [x, y, z] => {
                        let f: libloading::Symbol<unsafe extern "C" fn($t, $t, $t) -> $t> = lib.get(sym).map_err(|e| RuntimeError { message: e.to_string(), span })?;
                        $wrap(f(*x, *y, *z))
                    }
                    _ => return rt(span, "too many arguments"),
                }
            }};
        }
        Ok(if all_float {
            call!(f64, |v: &Value| if let Value::Float(f) = v { Some(*f) } else { None }, Value::Float)
        } else {
            call!(i64, |v: &Value| if let Value::Int(f) = v { Some(*f) } else { None }, Value::Int)
        })
    }
}

/// The same call in a build that cannot load a native library: a browser has no
/// shared object to load and no process image to search, so the call is refused
/// by name rather than cut from the language.
#[cfg(not(feature = "ffi"))]
pub(crate) fn ffi_call(n: &NativeBridge<'_>, _a: &[Value], span: Span) -> R<Value> {
    let what = if n.lib.is_empty() { format!("linked symbol `{}`", n.symbol) } else { format!("native library `{}`", n.lib) };
    rt(span, format!("{what} is not available in this build: it has no ffi support"))
}
