//! SQLite for native builds: the same fifteen calls the interpreter binds,
//! loaded at run time with `dlopen`.
//!
//! The interpreter's layer is `midad_core::db`, which reaches SQLite through
//! `libloading`. A native binary cannot carry that crate (it carries the parser
//! and the checker), so this is the second copy of the same contract: the same
//! library names, the same fifteen symbols, the same error sentences, the same
//! `begin immediate` / `commit` / `rollback` statements. `docs/DATABASE.md` says
//! which backend answers `db.*`, and `crates/midad-native/tests/four_paths.rs`
//! holds the two paths to the same output.
//!
//! Nothing links a database library: a program that never calls `db.*` is still
//! a single static binary, and a machine without SQLite gets a refusal that
//! names the library instead of a link error.
//!
//! What is here is what a typed native program can represent: `db.open` answers
//! a handle, `db.exec` answers the number of rows changed, and
//! `db.begin`/`db.commit`/`db.rollback`/`db.close` answer null, which a native
//! program calls as a statement. `db.query` is not here: it answers a list of
//! maps whose values are typed per column and per row, and the native subset has
//! no dynamic value to put them in, so the backend refuses it by name instead of
//! answering something that is not the interpreter's answer.
//!
//! A connection is a number in a table this module owns, exactly as in the
//! interpreter: the language has no structs, so an int handle is the shape that
//! fits, and a handle that was never opened (or was closed) is an error naming
//! it rather than a crash.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::{Mutex, OnceLock};

use crate::{anchored_path, block_bytes, block_to_string, grant_list, runtime_fail, slot_of};

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
/// `SQLITE_TRANSIENT`: SQLite copies the text it is given, so the block the
/// value came from may be released with the statement that made it.
const SQLITE_TRANSIENT: isize = -1;

/// The parameter kinds the backend passes, one per native list type.
pub const PARAM_STR: i64 = 1;
pub const PARAM_INT: i64 = 2;
pub const PARAM_FLOAT: i64 = 3;
/// The tags of one entry in the argument array `midad_rt_db_exec_args` takes,
/// which is how a call site with a written-out list binds a parameter of each
/// type: a native list is one type, and an insert with a number and a string in
/// it is not.
pub const ARG_STR: i64 = 1;
pub const ARG_INT: i64 = 2;
pub const ARG_FLOAT: i64 = 3;
pub const ARG_BOOL: i64 = 4;

type OpenFn = unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type CloseFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type PrepareFn =
    unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int;
type StepFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type FinalizeFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type BindTextFn = unsafe extern "C" fn(*mut c_void, c_int, *const c_char, c_int, isize) -> c_int;
type BindIntFn = unsafe extern "C" fn(*mut c_void, c_int, i64) -> c_int;
type BindDoubleFn = unsafe extern "C" fn(*mut c_void, c_int, f64) -> c_int;
type BindNullFn = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type ErrMsgFn = unsafe extern "C" fn(*mut c_void) -> *const c_char;
type ChangesFn = unsafe extern "C" fn(*mut c_void) -> c_int;

#[cfg(unix)]
mod loader {
    use std::ffi::{c_char, c_int, c_void};

    pub const RTLD_NOW: c_int = 2;
    pub const RTLD_LOCAL: c_int = 0;

    extern "C" {
        pub fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
}

struct Lib {
    open: OpenFn,
    close: CloseFn,
    prepare: PrepareFn,
    step: StepFn,
    finalize: FinalizeFn,
    bind_text: BindTextFn,
    bind_int: BindIntFn,
    bind_double: BindDoubleFn,
    bind_null: BindNullFn,
    errmsg: ErrMsgFn,
    changes: ChangesFn,
}

// SAFETY: the function pointers are read-only after `load`, and SQLite's own
// connection object is only touched under the connection table's mutex. SQLite
// allows a connection to be used from a different thread than the one that
// opened it as long as it is not used from two at once, which the table holds
// to.
unsafe impl Send for Lib {}
unsafe impl Sync for Lib {}

static LIB: OnceLock<Result<Lib, String>> = OnceLock::new();

fn lib() -> &'static Result<Lib, String> {
    LIB.get_or_init(load)
}

fn load() -> Result<Lib, String> {
    let names = ["libsqlite3.so.0", "libsqlite3.so", "libsqlite3.dylib", "sqlite3.dll"];
    let mut last = String::new();
    for name in names {
        let Ok(cname) = CString::new(name) else { continue };
        // SAFETY: loading a shared library by name. The symbols below are the
        // published SQLite C API, and their signatures are the ones SQLite
        // documents for them.
        let handle = unsafe { loader::dlopen(cname.as_ptr(), loader::RTLD_NOW | loader::RTLD_LOCAL) };
        if handle.is_null() {
            last = name.to_string();
            continue;
        }
        macro_rules! sym {
            ($sym:literal, $ty:ty) => {{
                // SAFETY: the symbol is looked up by its published name and
                // transmuted to the signature SQLite documents for it.
                let p = unsafe {
                    loader::dlsym(handle, concat!($sym, "\0").as_ptr().cast::<c_char>())
                };
                if p.is_null() {
                    return Err(format!("SQLite library `{name}` has no `{}`", $sym));
                }
                // SAFETY: `p` is the address of a function with this signature.
                unsafe { std::mem::transmute::<*mut c_void, $ty>(p) }
            }};
        }
        return Ok(Lib {
            open: sym!("sqlite3_open_v2", OpenFn),
            close: sym!("sqlite3_close", CloseFn),
            prepare: sym!("sqlite3_prepare_v2", PrepareFn),
            step: sym!("sqlite3_step", StepFn),
            finalize: sym!("sqlite3_finalize", FinalizeFn),
            bind_text: sym!("sqlite3_bind_text", BindTextFn),
            bind_int: sym!("sqlite3_bind_int64", BindIntFn),
            bind_double: sym!("sqlite3_bind_double", BindDoubleFn),
            bind_null: sym!("sqlite3_bind_null", BindNullFn),
            errmsg: sym!("sqlite3_errmsg", ErrMsgFn),
            changes: sym!("sqlite3_changes", ChangesFn),
        });
    }
    Err(format!(
        "`db.open` cannot load SQLite: tried {names:?}; the last one tried was `{last}`. Install the SQLite library or run this program where it is present"
    ))
}

/// The library, or the refusal that names it. Called by every `db.*` function
/// so a machine without SQLite gets the interpreter's sentence.
fn require() -> &'static Lib {
    match lib() {
        Ok(l) => l,
        Err(e) => runtime_fail(e),
    }
}

struct Conn(*mut c_void);

// SAFETY: a connection is only used while the table's mutex is held.
unsafe impl Send for Conn {}

static CONNS: Mutex<Vec<Option<Conn>>> = Mutex::new(Vec::new());

fn conns() -> std::sync::MutexGuard<'static, Vec<Option<Conn>>> {
    match CONNS.lock() {
        Ok(g) => g,
        Err(_) => runtime_fail("`db`: the connection table is poisoned"),
    }
}

fn errmsg(l: &Lib, conn: *mut c_void) -> String {
    // SAFETY: the message pointer belongs to the connection and is valid until
    // the next call on it; it is copied out here.
    let p = unsafe { (l.errmsg)(conn) };
    if p.is_null() {
        return "unknown SQLite error".to_string();
    }
    // SAFETY: SQLite documents `sqlite3_errmsg` as a NUL-terminated string that
    // lives until the next call on the connection.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

/// The `db:` grants a native build was given, registered by its generated entry
/// before the program runs.
///
/// The interpreter checks the grant again at the call, against the real path,
/// and so does this: a build that registered nothing opens nothing. A native
/// build refuses a directory grant in `db` (it has no directory resolution), so
/// every entry here names one database file.
static DB_GRANTS: std::sync::RwLock<Option<Vec<String>>> = std::sync::RwLock::new(None);

/// Register the program's `db` grants from Rust, for the JIT path, where the
/// compiler runs in the same process as the runtime.
pub fn set_grants(paths: &[String]) {
    let anchored: Vec<String> = paths.iter().map(|p| anchored_path(p)).collect();
    if let Ok(mut g) = DB_GRANTS.write() {
        *g = Some(anchored);
    }
}

/// Register the program's `db` grants, one path per line, for a whole-program
/// native build. The generated entry calls this once, before the program runs.
#[no_mangle]
pub extern "C" fn midad_rt_db_grants_set(paths: *const u8, len: usize) {
    let list = grant_list(paths, len);
    set_grants(&list);
}

/// Whether `path` is one of the registered grants: the same file, compared the
/// way the interpreter compares it, with the parent canonicalized and the last
/// component kept as written so a symlink standing at the granted name does not
/// match.
fn granted(path: &str) -> bool {
    let target = slot_of(path);
    let grants = match DB_GRANTS.read() {
        Ok(g) => g.clone().unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    grants.iter().any(|g| {
        if g == path {
            return true;
        }
        match (&target, slot_of(g)) {
            (Some(t), Some(slot)) => *t == slot,
            _ => false,
        }
    })
}

fn index(handle: i64) -> usize {
    if handle < 1 {
        runtime_fail(&format!("`db`: {handle} is not a connection handle"));
    }
    match usize::try_from(handle - 1) {
        Ok(i) => i,
        Err(_) => runtime_fail(&format!("`db`: {handle} is not a connection handle")),
    }
}

fn conn_of(table: &mut [Option<Conn>], handle: i64, what: &str) -> *mut c_void {
    let idx = index(handle);
    match table.get_mut(idx).and_then(|c| c.as_mut()) {
        Some(c) => c.0,
        None => runtime_fail(&format!("`{what}`: connection {handle} is not open")),
    }
}

/// `db.open(path)`: the handle, or the refusal that names what went wrong.
#[no_mangle]
pub extern "C" fn midad_rt_db_open(path: i64) -> i64 {
    let written = block_to_string(path);
    let at = anchored_path(&written);
    if !granted(&at) {
        runtime_fail(&format!(
            "`db.open` on \"{written}\" denied: missing `db` permission"
        ));
    }
    let l = require();
    let Ok(cpath) = CString::new(at) else {
        runtime_fail("`db.open`: the path contains a NUL byte");
    };
    let mut conn: *mut c_void = std::ptr::null_mut();
    // SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE, the flags the interpreter
    // opens with.
    // SAFETY: a fresh connection pointer, a valid path, and the two documented
    // flags.
    let rc = unsafe { (l.open)(cpath.as_ptr(), &mut conn, 0x2 | 0x4, std::ptr::null()) };
    if rc != SQLITE_OK {
        if !conn.is_null() {
            let msg = errmsg(l, conn);
            // SAFETY: closing a connection the open call made, once.
            unsafe { (l.close)(conn) };
            runtime_fail(&format!("`db.open` failed: {msg}"));
        }
        runtime_fail("`db.open` failed and SQLite returned no connection");
    }
    let mut table = conns();
    let slot = match table.iter().position(|c| c.is_none()) {
        Some(i) => {
            table[i] = Some(Conn(conn));
            i
        }
        None => {
            table.push(Some(Conn(conn)));
            table.len() - 1
        }
    };
    slot as i64 + 1
}

/// `db.close(conn)`: nothing, or the refusal that names the handle.
#[no_mangle]
pub extern "C" fn midad_rt_db_close(handle: i64) {
    let l = require();
    let mut table = conns();
    let idx = index(handle);
    let Some(slot) = table.get_mut(idx) else {
        runtime_fail(&format!("`db.close`: no open connection has handle {handle}"));
    };
    let Some(conn) = slot.take() else {
        runtime_fail(&format!("`db.close`: connection {handle} is already closed"));
    };
    // SAFETY: the connection came out of the table, so it is closed once.
    let rc = unsafe { (l.close)(conn.0) };
    if rc != SQLITE_OK {
        runtime_fail(&format!("`db.close` failed for connection {handle} (code {rc})"));
    }
}

/// Bind the parameter list: `kind` is the list's element type, because a native
/// list is typed and the values in it are already the right width.
fn bind_all(l: &Lib, stmt: *mut c_void, params: i64, kind: i64) {
    let len = crate::midad_rt_list_len(params);
    for i in 0..len {
        let item = crate::midad_rt_list_at(params, i);
        let n = match c_int::try_from(i + 1) {
            Ok(n) => n,
            Err(_) => runtime_fail("`db`: too many parameters"),
        };
        // SAFETY: `stmt` is a prepared statement this call owns and `n` is a
        // valid parameter index.
        let rc = unsafe {
            match kind {
                PARAM_STR => {
                    let bytes = block_bytes(item);
                    if bytes.contains(&0) {
                        runtime_fail(&format!("`db`: parameter {} contains a NUL byte", i + 1));
                    }
                    let text = match c_int::try_from(bytes.len()) {
                        Ok(t) => t,
                        Err(_) => runtime_fail(&format!("`db`: parameter {} is too long", i + 1)),
                    };
                    (l.bind_text)(stmt, n, bytes.as_ptr().cast::<c_char>(), text, SQLITE_TRANSIENT)
                }
                PARAM_INT => (l.bind_int)(stmt, n, item),
                PARAM_FLOAT => (l.bind_double)(stmt, n, f64::from_bits(item as u64)),
                _ => (l.bind_null)(stmt, n),
            }
        };
        if rc != SQLITE_OK {
            runtime_fail(&format!("`db`: parameter {} could not be bound (code {rc})", i + 1));
        }
    }
}

/// Bind the argument array a written-out parameter list lowers to: `n` entries
/// of `[tag, payload]`, `tag` one of the `ARG_*` values and `payload` the value
/// itself (a string block pointer for `ARG_STR`, the bit pattern for
/// `ARG_FLOAT`).
///
/// # Safety
/// `args` must point to `2 * n` readable i64 slots, and every `ARG_STR` payload
/// must be a string block that outlives the call.
unsafe fn bind_array(l: &Lib, stmt: *mut c_void, args: *const i64, n: i64) {
    for i in 0..n {
        let tag = unsafe { std::ptr::read_unaligned(args.add((2 * i) as usize)) };
        let payload = unsafe { std::ptr::read_unaligned(args.add((2 * i + 1) as usize)) };
        let slot = match c_int::try_from(i + 1) {
            Ok(s) => s,
            Err(_) => runtime_fail("`db`: too many parameters"),
        };
        // SAFETY: `stmt` is a prepared statement this call owns and `slot` is a
        // valid parameter index.
        let rc = unsafe {
            match tag {
                ARG_STR => {
                    let bytes = block_bytes(payload);
                    if bytes.contains(&0) {
                        runtime_fail(&format!("`db`: parameter {} contains a NUL byte", i + 1));
                    }
                    let text = match c_int::try_from(bytes.len()) {
                        Ok(t) => t,
                        Err(_) => runtime_fail(&format!("`db`: parameter {} is too long", i + 1)),
                    };
                    (l.bind_text)(stmt, slot, bytes.as_ptr().cast::<c_char>(), text, SQLITE_TRANSIENT)
                }
                ARG_INT => (l.bind_int)(stmt, slot, payload),
                ARG_BOOL => (l.bind_int)(stmt, slot, i64::from(payload != 0)),
                ARG_FLOAT => (l.bind_double)(stmt, slot, f64::from_bits(payload as u64)),
                _ => (l.bind_null)(stmt, slot),
            }
        };
        if rc != SQLITE_OK {
            runtime_fail(&format!("`db`: parameter {} could not be bound (code {rc})", i + 1));
        }
    }
}

/// `db.exec(conn, sql, params)` with the parameters written out at the call:
/// the same statement, bound from the argument array.
///
/// # Safety
/// `args` must point to `2 * n` readable i64 slots, as `bind_array` describes.
#[no_mangle]
pub unsafe extern "C" fn midad_rt_db_exec_args(handle: i64, sql: i64, args: *const i64, n: i64) -> i64 {
    exec_with(handle, sql, |l, stmt| unsafe { bind_array(l, stmt, args, n) })
}

/// `db.exec(conn, sql, params)`: how many rows the statement changed. A
/// statement written as `exec` that answers rows is stepped to the end and its
/// rows are dropped, which is what `exec` means.
#[no_mangle]
pub extern "C" fn midad_rt_db_exec(handle: i64, sql: i64, params: i64, kind: i64) -> i64 {
    exec_with(handle, sql, |l, stmt| bind_all(l, stmt, params, kind))
}

/// The body `db.exec` and `db.exec` with written-out parameters share: prepare,
/// bind through `bind`, step to the end, answer the change count.
fn exec_with(handle: i64, sql: i64, bind: impl FnOnce(&Lib, *mut c_void)) -> i64 {
    let l = require();
    let text = block_to_string(sql);
    let Ok(csql) = CString::new(text) else {
        runtime_fail("`db.exec`: the SQL text contains a NUL byte");
    };
    let mut table = conns();
    let conn = conn_of(&mut table, handle, "db.exec");
    let mut stmt: *mut c_void = std::ptr::null_mut();
    // SAFETY: a fresh statement pointer for this connection and SQL text.
    let rc = unsafe { (l.prepare)(conn, csql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) };
    if rc != SQLITE_OK {
        runtime_fail(&format!("`db.exec`: {}", errmsg(l, conn)));
    }
    bind(l, stmt);
    loop {
        // SAFETY: stepping a prepared statement this call owns.
        let step = unsafe { (l.step)(stmt) };
        if step == SQLITE_DONE {
            // SAFETY: reading the change count of the connection just stepped.
            let changed = i64::from(unsafe { (l.changes)(conn) });
            // SAFETY: finalizing the statement this call prepared, once.
            unsafe { (l.finalize)(stmt) };
            return changed;
        }
        if step != SQLITE_ROW {
            let msg = errmsg(l, conn);
            // SAFETY: finalizing the statement this call prepared, once.
            unsafe { (l.finalize)(stmt) };
            runtime_fail(&format!("`db.exec`: {msg}"));
        }
        // A statement written as `exec` that answers rows is still stepped to
        // the end; its rows are dropped, which is what `exec` means.
    }
}

/// `db.begin` / `db.commit` / `db.rollback`: the three statements SQLite
/// documents, under the connection's own name in the error, as the interpreter
/// reports them. A second `begin` and a `commit` with none open are SQLite's
/// errors, passed on, not hidden.
fn txn(handle: i64, sql: &str, what: &str) {
    let l = require();
    let Ok(csql) = CString::new(sql) else {
        runtime_fail(&format!("`{what}`: the SQL text contains a NUL byte"));
    };
    let mut table = conns();
    let conn = conn_of(&mut table, handle, what);
    let mut stmt: *mut c_void = std::ptr::null_mut();
    // SAFETY: a fresh statement pointer for this connection and a fixed SQL
    // string this function owns.
    let rc = unsafe { (l.prepare)(conn, csql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) };
    if rc != SQLITE_OK {
        runtime_fail(&format!("`{what}`: {}", errmsg(l, conn)));
    }
    loop {
        // SAFETY: stepping a prepared statement this call owns.
        let step = unsafe { (l.step)(stmt) };
        if step == SQLITE_DONE {
            // SAFETY: finalizing the statement this call prepared, once.
            unsafe { (l.finalize)(stmt) };
            return;
        }
        if step != SQLITE_ROW {
            let msg = errmsg(l, conn);
            // SAFETY: finalizing the statement this call prepared, once.
            unsafe { (l.finalize)(stmt) };
            runtime_fail(&format!("`{what}`: {msg}"));
        }
    }
}

#[no_mangle]
pub extern "C" fn midad_rt_db_begin(handle: i64) {
    txn(handle, "begin immediate", "db.begin");
}

#[no_mangle]
pub extern "C" fn midad_rt_db_commit(handle: i64) {
    txn(handle, "commit", "db.commit");
}

#[no_mangle]
pub extern "C" fn midad_rt_db_rollback(handle: i64) {
    txn(handle, "rollback", "db.rollback");
}
