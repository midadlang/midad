//! Route handlers compiled to native code and called from the server.
//!
//! `midad run --native-handlers app.md` builds the program's handlers into a
//! shared library with the C backend, loads it, and answers each route that
//! names a handler from compiled code. The server, the `before` blocks and the
//! response rules are the interpreter's own, so a request takes the same path
//! it always did up to the handler call.
//!
//! Permissions: the library is compiled from the program that passed the
//! checker, so a literal path or host outside `permissions:` never compiled. A
//! computed target needs a `*` grant, which a native build cannot enforce, so
//! the build refuses it by name. A handler therefore gets the same gate as an
//! interpreted one, or the build fails; it never gets a wider one.

use libloading::Library;
use midad_core::ast::Program;
use crate::serve::RequestBudget;
use midad_core::runtime::{Key, RouteBackend, RouteReply, RouteRequest, Value};
use std::collections::{BTreeMap, HashMap};
use std::ffi::{c_char, c_int, c_void};
use std::sync::Arc;

// The tags are the C runtime's `MxTag`.
const T_INT: c_int = 0;
const T_FLOAT: c_int = 1;
const T_BOOL: c_int = 2;
const T_STR: c_int = 3;
const T_NONE: c_int = 4;
const T_LIST: c_int = 5;
const T_MAP: c_int = 6;
const T_ERR: c_int = 7;
const T_SOME: c_int = 8;
/// The SQL null a `db.query` row carries: `MX_NULL` in the C runtime, which
/// prints and reports as `null` rather than as an empty option.
const T_NULL: c_int = 9;

/// The C side's `MxFfi`.
#[repr(C)]
struct Ffi {
    tag: c_int,
    i: i64,
    f: f64,
    p: *const u8,
    n: i64,
    inner: *const Ffi,
    h: *mut c_void,
}

impl Ffi {
    fn empty() -> Ffi {
        Ffi { tag: T_NONE, i: 0, f: 0.0, p: std::ptr::null(), n: 0, inner: std::ptr::null(), h: std::ptr::null_mut() }
    }
}

/// Values an option or an error points at. Each sits in its own box because the
/// pointer to it must stay put while the vector grows.
#[allow(clippy::vec_box)]
type Arena = Vec<Box<Ffi>>;

type Begin = unsafe extern "C" fn() -> usize;
type End = unsafe extern "C" fn(usize, *mut c_void);
type NewObj = unsafe extern "C" fn() -> *mut c_void;
type MapPut = unsafe extern "C" fn(*mut c_void, *const c_char, i64, *const Ffi);
type ListPush = unsafe extern "C" fn(*mut c_void, *const Ffi);
type MapCap = unsafe extern "C" fn(*mut c_void) -> i64;
type MapSlot = unsafe extern "C" fn(*mut c_void, i64, *mut *const c_char, *mut i64, *mut Ffi, *mut Ffi) -> c_int;
type ListLen = unsafe extern "C" fn(*mut c_void) -> i64;
type ListAt = unsafe extern "C" fn(*mut c_void, i64, *mut Ffi, *mut Ffi);
type ErrFn = unsafe extern "C" fn() -> *const c_char;
type Call = unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int;
type BudgetSet = unsafe extern "C" fn(i64, i64);
type ReqBegin = unsafe extern "C" fn(*const c_char, i64, *const c_char, i64) -> *mut c_void;
type ReqStr = unsafe extern "C" fn(c_int, *const c_char, i64, *const c_char, i64);
type ReqBody = unsafe extern "C" fn(*const Ffi);
type ReqBodyJson = unsafe extern "C" fn(*const u8, i64) -> c_int;
type FmtF64 = unsafe extern "C" fn(f64, *mut u8) -> c_int;
type JsonFn = unsafe extern "C" fn(c_int, *mut c_void, FmtF64, *mut *const u8) -> i64;

/// How the library writes a float into its JSON text: the way `serde_json`
/// does, so the text equals what the slow path writes. `buf` holds 64 bytes.
unsafe extern "C" fn fmt_f64(v: f64, buf: *mut u8) -> c_int {
    // SAFETY: the library passes a buffer of at least 64 bytes; a float's text is under 32.
    let dst = unsafe { std::slice::from_raw_parts_mut(buf, 64) };
    let mut cur = std::io::Cursor::new(dst);
    let _ = serde_json::to_writer(&mut cur, &v);
    cur.position() as c_int
}

pub struct NativeRoutes {
    begin: Begin,
    end: End,
    map_new: NewObj,
    list_new: NewObj,
    map_put: MapPut,
    list_push: ListPush,
    map_cap: MapCap,
    map_slot: MapSlot,
    list_len: ListLen,
    list_at: ListAt,
    error: ErrFn,
    req_begin: ReqBegin,
    req_str: ReqStr,
    req_body: ReqBody,
    req_body_json: ReqBodyJson,
    req_end: End,
    json: JsonFn,
    budget_set: BudgetSet,
    /// What one request may spend, handed to the compiled handler before each
    /// call. Set from the CLI or the manifest by `set_budget`.
    budget: RequestBudget,
    calls: HashMap<String, Call>,
    // Keeps the code the function pointers above point into mapped.
    _lib: Library,
}

/// The handlers of `prog`, built and loaded, with the request budget the server
/// hands to every call.
pub fn load_with_budget(prog: &Program<'_>, budget: RequestBudget) -> Result<NativeRoutes, String> {
    let mut n = load(prog)?;
    n.budget = budget;
    Ok(n)
}

/// Build the handlers of `prog` into a library and load it.
pub fn load(prog: &Program<'_>) -> Result<NativeRoutes, String> {
    let handlers: Vec<&str> = {
        let mut v: Vec<&str> = prog.routes.iter().filter_map(|r| r.handler).collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    if handlers.is_empty() {
        return Err("no route in this program names a function to compile, so there is nothing to compile".to_string());
    }
    let dir = std::env::temp_dir().join(format!("midad-native-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let ext = if cfg!(target_os = "macos") { "dylib" } else { "so" };
    let path = dir.join(format!("handlers.{ext}"));
    let path_str = path.display().to_string();
    let built = midad_native::c_backend::build_library_c(prog, &path_str).map_err(|e| format!("{e}"));
    let loaded = built.and_then(|()| open(&path, &handlers));
    // The mapping stays valid after the file is unlinked.
    let _ = std::fs::remove_dir_all(&dir);
    loaded
}

fn open(path: &std::path::Path, handlers: &[&str]) -> Result<NativeRoutes, String> {
    // SAFETY: the library is the one this process just compiled from the
    // program it is about to serve. Loading runs only the C runtime's
    // constructors (statistics hooks), which touch nothing outside it.
    let lib = unsafe { Library::new(path) }.map_err(|e| format!("cannot load the compiled handlers: {e}"))?;
    // SAFETY (every `sym` below): the names and signatures are the ones
    // `c_lib.h` and the route wrappers in `c_backend.rs` define, and the
    // pointers are only used while `_lib` keeps the library mapped.
    fn sym<T: Copy>(lib: &Library, name: &str) -> Result<T, String> {
        let s: libloading::Symbol<'_, T> =
            unsafe { lib.get(name.as_bytes()) }.map_err(|e| format!("the compiled handlers lack `{name}`: {e}"))?;
        Ok(*s)
    }
    let mut calls = HashMap::new();
    for h in handlers {
        let name = midad_native::c_backend::route_symbol(h);
        calls.insert((*h).to_string(), sym::<Call>(&lib, &name)?);
    }
    Ok(NativeRoutes {
        begin: sym(&lib, "mx_ffi_begin")?,
        end: sym(&lib, "mx_ffi_end")?,
        map_new: sym(&lib, "mx_ffi_map_new")?,
        list_new: sym(&lib, "mx_ffi_list_new")?,
        map_put: sym(&lib, "mx_ffi_map_put")?,
        list_push: sym(&lib, "mx_ffi_list_push")?,
        map_cap: sym(&lib, "mx_ffi_map_cap")?,
        map_slot: sym(&lib, "mx_ffi_map_slot")?,
        list_len: sym(&lib, "mx_ffi_list_len")?,
        list_at: sym(&lib, "mx_ffi_list_at")?,
        error: sym(&lib, "mx_ffi_error")?,
        req_begin: sym(&lib, "mx_ffi_req_begin")?,
        req_str: sym(&lib, "mx_ffi_req_str")?,
        req_body: sym(&lib, "mx_ffi_req_body")?,
        req_body_json: sym(&lib, "mx_ffi_req_body_json")?,
        req_end: sym(&lib, "mx_ffi_req_end")?,
        json: sym(&lib, "mx_ffi_json")?,
        budget_set: sym(&lib, "mx_ffi_budget_set")?,
        budget: RequestBudget::default(),
        calls,
        _lib: lib,
    })
}

impl NativeRoutes {
    /// The handlers this library answers, sorted.
    pub fn names(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.calls.keys().map(String::as_str).collect();
        v.sort_unstable();
        v
    }

    /// A value the runtime library can hold, or `None` for one it has no
    /// representation for (a `Result` that succeeded). `arena` keeps the boxes
    /// an option or an error points at alive until the call is over.
    fn to_ffi(&self, v: &Value, arena: &mut Arena) -> Option<Ffi> {
        let mut f = Ffi::empty();
        match v {
            Value::Null | Value::Option(None) => {}
            Value::Option(Some(x)) => {
                let inner = Box::new(self.to_ffi(x, arena)?);
                f.tag = T_SOME;
                f.inner = &*inner;
                arena.push(inner);
            }
            Value::Res(Err(x)) => {
                let inner = Box::new(self.to_ffi(x, arena)?);
                f.tag = T_ERR;
                f.inner = &*inner;
                arena.push(inner);
            }
            Value::Res(Ok(_)) => return None,
            Value::Int(i) => {
                f.tag = T_INT;
                f.i = *i;
            }
            Value::Float(x) => {
                f.tag = T_FLOAT;
                f.f = *x;
            }
            Value::Bool(b) => {
                f.tag = T_BOOL;
                f.i = i64::from(*b);
            }
            Value::Str(s) => {
                f.tag = T_STR;
                f.p = s.as_ptr();
                f.n = i64::try_from(s.len()).ok()?;
            }
            Value::List(items) => {
                // SAFETY: `list_new` and `list_push` take what they return and
                // what `to_ffi` builds; the host process is not involved.
                let l = unsafe { (self.list_new)() };
                for x in items.iter() {
                    let e = self.to_ffi(x, arena)?;
                    unsafe { (self.list_push)(l, &e) };
                }
                f.tag = T_LIST;
                f.h = l;
            }
            Value::Map(m) => {
                f.tag = T_MAP;
                f.h = self.build_map(m, arena)?;
            }
        }
        Some(f)
    }

    fn build_map(&self, m: &BTreeMap<Key, Value>, arena: &mut Arena) -> Option<*mut c_void> {
        // SAFETY: see `to_ffi`; the key bytes outlive the call that copies them.
        let h = unsafe { (self.map_new)() };
        for (k, x) in m {
            let e = self.to_ffi(x, arena)?;
            unsafe { (self.map_put)(h, k.as_ptr().cast::<c_char>(), i64::try_from(k.len()).ok()?, &e) };
        }
        Some(h)
    }

    /// Read a value the handler returned. Strings are copied out; the library
    /// frees its own memory when the call ends.
    fn read_value(&self, f: &Ffi, depth: u32) -> Result<Value, String> {
        if depth > 64 {
            return Err("the response is nested deeper than 64 levels".to_string());
        }
        Ok(match f.tag {
            T_INT => Value::Int(f.i),
            T_FLOAT => Value::Float(f.f),
            T_BOOL => Value::Bool(f.i != 0),
            T_STR => {
                let n = usize::try_from(f.n).map_err(|_| "a response string has a negative length".to_string())?;
                // SAFETY: `p` and `n` name the bytes of a live runtime string.
                let bytes = if n == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(f.p, n) } };
                Value::Str(String::from_utf8_lossy(bytes).into_owned())
            }
            T_NONE => Value::Option(None),
            T_NULL => Value::Null,
            T_LIST => {
                // SAFETY: `h` is a live runtime list; indices are in range.
                let n = unsafe { (self.list_len)(f.h) };
                let mut out = Vec::new();
                for i in 0..n {
                    let (mut e, mut scratch) = (Ffi::empty(), Ffi::empty());
                    unsafe { (self.list_at)(f.h, i, &mut e, &mut scratch) };
                    out.push(self.read_value(&e, depth + 1)?);
                }
                Value::List(Arc::new(out))
            }
            T_MAP => Value::Map(Arc::new(self.read_map(f.h, depth)?)),
            T_SOME | T_ERR => {
                if f.inner.is_null() {
                    return Err("the response holds an option or error inside another".to_string());
                }
                // SAFETY: `inner` is the caller's scratch value, alive here.
                let inner = Box::new(self.read_value(unsafe { &*f.inner }, depth + 1)?);
                if f.tag == T_SOME {
                    Value::Option(Some(inner))
                } else {
                    Value::Res(Err(inner))
                }
            }
            other => return Err(format!("the response holds a value of an unknown kind ({other})")),
        })
    }

    /// Write a value the handler returned as JSON text, byte for byte what
    /// `read_value(..).to_json_string()` gives, without building the `Value`.
    /// Floats and strings go through serde_json, so they are formatted and
    /// escaped the way the interpreter's answer is; map keys come out sorted.
    fn write_json(&self, f: &Ffi, depth: u32, out: &mut Vec<u8>) -> Result<(), String> {
        if depth > 64 {
            return Err("the response is nested deeper than 64 levels".to_string());
        }
        match f.tag {
            T_INT => out.extend_from_slice(f.i.to_string().as_bytes()),
            T_FLOAT => {
                let _ = serde_json::to_writer(&mut *out, &f.f);
            }
            T_BOOL => out.extend_from_slice(if f.i != 0 { b"true" } else { b"false" }),
            T_STR => {
                let n = usize::try_from(f.n).map_err(|_| "a response string has a negative length".to_string())?;
                // SAFETY: `p` and `n` name the bytes of a live runtime string.
                let bytes = if n == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(f.p, n) } };
                let _ = serde_json::to_writer(&mut *out, &*String::from_utf8_lossy(bytes));
            }
            T_NONE | T_NULL => out.extend_from_slice(b"null"),
            T_LIST => {
                // SAFETY: `h` is a live runtime list; indices are in range.
                let n = unsafe { (self.list_len)(f.h) };
                out.push(b'[');
                for i in 0..n {
                    if i > 0 {
                        out.push(b',');
                    }
                    let (mut e, mut scratch) = (Ffi::empty(), Ffi::empty());
                    unsafe { (self.list_at)(f.h, i, &mut e, &mut scratch) };
                    self.write_json(&e, depth + 1, out)?;
                }
                out.push(b']');
            }
            T_MAP => {
                // SAFETY: `h` is a live runtime map; slots are read within its capacity.
                let cap = unsafe { (self.map_cap)(f.h) };
                let mut keys: Vec<(std::borrow::Cow<'_, str>, i64)> = Vec::with_capacity(8);
                for i in 0..cap {
                    let (mut k, mut kl) = (std::ptr::null::<c_char>(), 0i64);
                    let (mut e, mut scratch) = (Ffi::empty(), Ffi::empty());
                    if unsafe { (self.map_slot)(f.h, i, &mut k, &mut kl, &mut e, &mut scratch) } == 0 {
                        continue;
                    }
                    let n = usize::try_from(kl).map_err(|_| "a response key has a negative length".to_string())?;
                    let bytes = if n == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(k.cast::<u8>(), n) } };
                    // SAFETY of the borrow: the key bytes belong to the live map and
                    // are only read until this function returns, and a valid key
                    // is not copied.
                    keys.push((String::from_utf8_lossy(bytes), i));
                }
                keys.sort_by(|a, b| a.0.cmp(&b.0));
                // two keys that collapse to the same text after lossy decoding
                // keep the last one, as the map the interpreter builds would
                let mut first = true;
                out.push(b'{');
                for (j, (key, slot)) in keys.iter().enumerate() {
                    if keys.get(j + 1).is_some_and(|nx| nx.0 == *key) {
                        continue;
                    }
                    if !first {
                        out.push(b',');
                    }
                    first = false;
                    let _ = serde_json::to_writer(&mut *out, &**key);
                    out.push(b':');
                    let (mut k, mut kl) = (std::ptr::null::<c_char>(), 0i64);
                    let (mut e, mut scratch) = (Ffi::empty(), Ffi::empty());
                    unsafe { (self.map_slot)(f.h, *slot, &mut k, &mut kl, &mut e, &mut scratch) };
                    self.write_json(&e, depth + 1, out)?;
                }
                out.push(b'}');
            }
            T_SOME | T_ERR => {
                if f.inner.is_null() {
                    return Err("the response holds an option or error inside another".to_string());
                }
                // SAFETY: `inner` is the caller's scratch value, alive here.
                self.write_json(unsafe { &*f.inner }, depth + 1, out)?;
            }
            other => return Err(format!("the response holds a value of an unknown kind ({other})")),
        }
        Ok(())
    }

    fn read_map(&self, h: *mut c_void, depth: u32) -> Result<BTreeMap<Key, Value>, String> {
        // SAFETY: `h` is a live runtime map; slots are read within its capacity.
        let cap = unsafe { (self.map_cap)(h) };
        let mut out = BTreeMap::new();
        for i in 0..cap {
            let (mut k, mut kl) = (std::ptr::null::<c_char>(), 0i64);
            let (mut e, mut scratch) = (Ffi::empty(), Ffi::empty());
            if unsafe { (self.map_slot)(h, i, &mut k, &mut kl, &mut e, &mut scratch) } == 0 {
                continue;
            }
            let n = usize::try_from(kl).map_err(|_| "a response key has a negative length".to_string())?;
            let bytes = if n == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(k.cast::<u8>(), n) } };
            out.insert(Key::from(String::from_utf8_lossy(bytes).into_owned()), self.read_value(&e, depth + 1)?);
        }
        Ok(out)
    }
}

impl NativeRoutes {
    /// Read the handler's answer straight into a reply: the four entries the
    /// response rules look at, without building a map of the rest.
    fn read_reply(&self, h: *mut c_void) -> Result<RouteReply, String> {
        // SAFETY: `h` is the live response map of the call that just returned.
        let cap = unsafe { (self.map_cap)(h) };
        let mut reply = RouteReply { status: 200, body: Value::Null, headers: Vec::new(), content_type: None, body_json: None };
        for i in 0..cap {
            let (mut k, mut kl) = (std::ptr::null::<c_char>(), 0i64);
            let (mut e, mut scratch) = (Ffi::empty(), Ffi::empty());
            if unsafe { (self.map_slot)(h, i, &mut k, &mut kl, &mut e, &mut scratch) } == 0 {
                continue;
            }
            let n = usize::try_from(kl).map_err(|_| "a response key has a negative length".to_string())?;
            let key = if n == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(k.cast::<u8>(), n) } };
            match key {
                b"status" => {
                    if e.tag == T_INT {
                        reply.status = e.i;
                    }
                }
                // A string body keeps its own handling (it is text for a `content_type`
                // and a JSON string otherwise); anything else is written as JSON
                // text straight from the library's memory, with no `Value` built.
                b"body" if e.tag == T_STR => reply.body = self.read_value(&e, 1)?,
                b"body" => {
                    if e.tag == T_LIST || e.tag == T_MAP {
                        let mut p: *const u8 = std::ptr::null();
                        // SAFETY: `h` is the live list or map of this reply; the text
                        // is copied before the next call into the library.
                        let n = unsafe { (self.json)(e.tag, e.h, fmt_f64, &mut p) };
                        if n >= 0 && !p.is_null() {
                            let bytes = unsafe { std::slice::from_raw_parts(p, n as usize) };
                            if let Ok(t) = std::str::from_utf8(bytes) {
                                reply.body_json = Some(t.to_string());
                                continue;
                            }
                        }
                    }
                    let mut out = Vec::with_capacity(256);
                    self.write_json(&e, 1, &mut out)?;
                    reply.body_json = Some(String::from_utf8(out).map_err(|_| "the response is not valid text".to_string())?);
                }
                b"content_type" => {
                    if let Value::Str(s) = self.read_value(&e, 1)? {
                        reply.content_type = Some(s);
                    }
                }
                b"headers" if e.tag == T_MAP => {
                    for (name, v) in self.read_map(e.h, 1)? {
                        if let Value::Str(v) = v {
                            reply.headers.push((name.to_string(), v));
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(reply)
    }
}

impl RouteBackend for NativeRoutes {
    fn call_request(&mut self, handler: &str, req: &RouteRequest<'_>) -> Option<Result<RouteReply, String>> {
        let call = *self.calls.get(handler)?;
        let mut arena = Vec::new();
        // The body is the one part of a request that can be any value. It goes
        // over as its JSON text and the runtime parses it once, which is what
        // keeps a large body from being rebuilt here one value at a time; text
        // the runtime does not accept is built the old way below.
        // The body's own bytes when the server has them, so a large body is
        // parsed once by the runtime instead of being rebuilt here value by
        // value; the text path covers a body that arrived another way.
        let body_text = match req.body {
            Value::Null => None,
            _ if !req.body_raw.is_empty() => None,
            other => Some(other.to_json_string()),
        };
        // SAFETY: one request at a time (the runtime lock), on one thread.
        let mark = unsafe { (self.begin)() };
        let h = unsafe {
            (self.req_begin)(req.method.as_ptr().cast(), req.method.len() as i64, req.path.as_ptr().cast(), req.path.len() as i64)
        };
        for (k, v) in req.params {
            unsafe { (self.req_str)(0, k.as_ptr().cast(), k.len() as i64, v.as_ptr().cast(), v.len() as i64) };
        }
        for (which, m) in [(1, req.query), (2, req.headers)] {
            for (k, v) in m {
                if let Value::Str(v) = v {
                    unsafe { (self.req_str)(which, k.as_ptr().cast(), k.len() as i64, v.as_ptr().cast(), v.len() as i64) };
                }
            }
        }
        let body_src: Option<&[u8]> = if !req.body_raw.is_empty() {
            Some(req.body_raw)
        } else {
            body_text.as_ref().map(|t| t.as_bytes())
        };
        if let Some(t) = body_src {
            // SAFETY: the bytes outlive the call; the runtime copies what it keeps.
            if unsafe { (self.req_body_json)(t.as_ptr(), t.len() as i64) } != 0 {
                // The server left the body unparsed for this route, so there is
                // no value to build from: let the interpreter answer instead of
                // handing the handler a request with no body.
                if matches!(req.body, Value::Null) {
                    unsafe { (self.req_end)(mark, std::ptr::null_mut()) };
                    return None;
                }
                let f = self.to_ffi(req.body, &mut arena);
                let Some(f) = f else {
                    unsafe { (self.req_end)(mark, std::ptr::null_mut()) };
                    return None;
                };
                unsafe { (self.req_body)(&f) };
            }
        }
        // The numbers the interpreter spends on this request. Without them the
        // handler would run unbounded: a compiled loop has no fuel of its own.
        unsafe { (self.budget_set)(self.budget.fuel as i64, self.budget.ms as i64) };
        let mut out: *mut c_void = std::ptr::null_mut();
        let rc = unsafe { call(h, &mut out) };
        let result = if rc == 0 && !out.is_null() {
            self.read_reply(out)
        } else {
            let msg = unsafe { std::ffi::CStr::from_ptr((self.error)()) }.to_string_lossy().into_owned();
            Err(if msg.is_empty() { "native handler failed".to_string() } else { msg })
        };
        unsafe { (self.req_end)(mark, out) };
        drop(arena);
        Some(result.map(|mut r| {
            // the interpreter's map keeps headers in key order
            r.headers.sort_by(|a, b| a.0.cmp(&b.0));
            r
        }))
    }

    fn call(&mut self, handler: &str, req: &Value) -> Option<Result<Value, String>> {
        let call = *self.calls.get(handler)?;
        let Value::Map(m) = req else { return None };
        // SAFETY: one request at a time (the runtime lock), on one thread from
        // `begin` to `end`, which is what the library's per-thread pool needs.
        let mark = unsafe { (self.begin)() };
        let mut arena = Vec::new();
        let Some(h) = self.build_map(m, &mut arena) else {
            // a request value the library cannot hold: the interpreter answers
            unsafe { (self.end)(mark, std::ptr::null_mut()) };
            return None;
        };
        unsafe { (self.budget_set)(self.budget.fuel as i64, self.budget.ms as i64) };
        let mut out: *mut c_void = std::ptr::null_mut();
        let rc = unsafe { call(h, &mut out) };
        let result = if rc == 0 && !out.is_null() {
            self.read_map(out, 0).map(|m| Value::Map(Arc::new(m)))
        } else {
            // SAFETY: the library keeps the message in a per-thread buffer that
            // the next call overwrites; it is copied out here.
            let msg = unsafe { std::ffi::CStr::from_ptr((self.error)()) }.to_string_lossy().into_owned();
            Err(if msg.is_empty() { "native handler failed".to_string() } else { msg })
        };
        unsafe { (self.end)(mark, out) };
        drop(arena);
        Some(result)
    }
}
