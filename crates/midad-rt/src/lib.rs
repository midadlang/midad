//! Runtime support for midad native code, shared by the JIT (linked into the
//! midad binaries) and AOT executables (linked as libmidad_rt.a).
//!
//! Strings are reference-counted heap blocks `[refcount: i64][len: i64][bytes...]`.
//! - Blocks with refcount -1 are static (string literals in the data section,
//!   the shared empty block) and are never freed.
//! - Everything else starts at refcount 1 and is freed when it reaches 0.
//!
//! Strings are immutable, so reference counting cannot cycle.
//!
//! # Safety
//!
//! Every `unsafe` block in this crate relies on the same invariants, and this
//! module is the only place that may break them:
//!
//! - A block pointer is always one produced by `alloc_block`/`list_alloc`/
//!   `map_alloc`, or one of the static blocks (`EMPTY`, `NONE_SENTINEL`, the
//!   data-section literals) whose first word is `-1`.
//! - The header is `[refcount: i64][bytes_after_header: i64]`, and the second
//!   word is exactly the allocation size minus 16, so `decref` can rebuild the
//!   `Vec` it was freed from.
//! - A pointer passed in by generated code is owned by the caller for the
//!   duration of the call; functions that return a new block hand over one
//!   reference.
//! - `midad_rt_list_at`/`list_set` check their index and abort through
//!   `midad_rt_oob` instead of reading out of bounds.
//! - `midad_rt_box_value` is only called on a block from `midad_rt_box_i64`; the
//!   callers check `is_some` first.
#![deny(clippy::unwrap_used, clippy::expect_used)]

mod db;
mod sha256;

/// Register the program's `db` grants from Rust, for the JIT path.
pub use db::set_grants as set_db_grants;
pub use db::{
    midad_rt_db_begin, midad_rt_db_close, midad_rt_db_commit, midad_rt_db_exec,
    midad_rt_db_exec_args,
    midad_rt_db_grants_set, midad_rt_db_open, midad_rt_db_rollback,
};

/// The shared empty string block: static, never freed.
static EMPTY: [i64; 2] = [-1, 0];

/// The None sentinel: a distinct static whose address is the None value.
/// Its first i64 reads as refcount -1, so incref/decref treat it as static.
static NONE_SENTINEL: i64 = -1;

/// The None value (a unique sentinel pointer).
#[no_mangle]
pub extern "C" fn midad_rt_opt_none() -> i64 {
    &NONE_SENTINEL as *const i64 as i64
}

/// 1 if the option holds a value (pointer is not the None sentinel), else 0.
#[no_mangle]
pub extern "C" fn midad_rt_opt_is_some(p: i64) -> i64 {
    i64::from(p != midad_rt_opt_none())
}

/// Return the payload if Some, else `default`.
#[no_mangle]
pub extern "C" fn midad_rt_opt_unwrap_or(o: i64, default: i64) -> i64 {
    if midad_rt_opt_is_some(o) == 1 {
        o
    } else {
        default
    }
}

/// Box a scalar as an option payload. The 8 payload bytes are stored as an
/// ordinary block's byte content (`[refcount][len=8][payload]`), so the
/// existing incref/decref helpers manage it without special cases.
#[no_mangle]
pub extern "C" fn midad_rt_box_i64(v: i64) -> i64 {
    alloc_block(&v.to_le_bytes())
}

/// Read the 8-byte payload of a boxed scalar. Only valid on midad_rt_box_i64 blocks.
#[no_mangle]
pub extern "C" fn midad_rt_box_value(p: i64) -> i64 {
    unsafe { std::ptr::read_unaligned((p + 16) as *const i64) }
}

/// unwrap_or for boxed scalars: payload if Some, else `default`.
#[no_mangle]
pub extern "C" fn midad_rt_opt_unwrap_or_i64(o: i64, default: i64) -> i64 {
    if midad_rt_opt_is_some(o) == 1 { midad_rt_box_value(o) } else { default }
}

// ---- Lists (native v1: lists of numbers) ----
//
// Layout: [refcount: i64][bytes_after_header: i64][len: i64][cap: i64][data...]
// The second slot keeps the allocated byte count after the 16-byte header so
// the shared decref (which reads it to free) works unchanged. Copy-on-write:
// push/set mutate in place only when the list has a single reference, and
// always return a block the caller owns one reference to.

const LIST_HDR: usize = 32;

unsafe fn list_parts(p: i64) -> (i64, i64) {
    let len = unsafe { std::ptr::read_unaligned((p + 16) as *const i64) };
    let cap = unsafe { std::ptr::read_unaligned((p + 24) as *const i64) };
    (len, cap)
}

fn list_alloc(len: i64, cap: i64) -> i64 {
    let total = LIST_HDR + 8 * cap as usize;
    let mut block: Vec<u8> = Vec::with_capacity(total);
    block.extend_from_slice(&1i64.to_le_bytes());
    block.extend_from_slice(&((total - 16) as i64).to_le_bytes());
    block.extend_from_slice(&len.to_le_bytes());
    block.extend_from_slice(&cap.to_le_bytes());
    block.resize(total, 0);
    debug_assert_eq!(block.len(), block.capacity());
    let ptr = block.as_ptr() as i64;
    std::mem::forget(block);
    ptr
}

/// A new empty list (refcount 1).
#[no_mangle]
pub extern "C" fn midad_rt_list_new() -> i64 {
    list_alloc(0, 0)
}

fn list_write(p: i64, i: i64, v: i64) {
    unsafe { std::ptr::write_unaligned((p + LIST_HDR as i64 + 8 * i) as *mut i64, v) };
}

fn list_read(p: i64, i: i64) -> i64 {
    unsafe { std::ptr::read_unaligned((p + LIST_HDR as i64 + 8 * i) as *const i64) }
}

/// Borrow `p` and return a list the caller owns, with room for one more item.
/// In place (incref) when uniquely referenced with spare capacity, else a
/// fresh copy; the input reference is never consumed.
fn list_reserve_owned(p: i64) -> i64 {
    let rc = refcount(p);
    let (len, cap) = unsafe { list_parts(p) };
    if rc == 1 && len < cap {
        midad_rt_str_incref(p);
        return p;
    }
    let new_cap = if rc == 1 { cap.max(4) * 2 } else { cap.max(len + 1) };
    let np = list_alloc(len, new_cap);
    for i in 0..len {
        list_write(np, i, list_read(p, i));
    }
    np
}

/// Append `v`; returns the (possibly moved) list, owned by the caller.
#[no_mangle]
pub extern "C" fn midad_rt_list_push(p: i64, v: i64) -> i64 {
    // The interpreter's per-operation cap (MAX_LIST_LEN).
    if unsafe { list_parts(p) }.0 >= 4 * 1024 * 1024 {
        runtime_fail("list would exceed the 4194304 element limit");
    }
    let p = list_reserve_owned(p);
    let (len, _) = unsafe { list_parts(p) };
    list_write(p, len, v);
    unsafe { std::ptr::write_unaligned((p + 16) as *mut i64, len + 1) };
    p
}

/// Set index `i` to `v`; traps on out of bounds. Returns the list, owned.
#[no_mangle]
pub extern "C" fn midad_rt_list_set(p: i64, i: i64, v: i64) -> i64 {
    let (len, _) = unsafe { list_parts(p) };
    if i < 0 || i >= len {
        midad_rt_oob();
    }
    // borrow in, owned out: incref when mutating in place, else a fresh copy
    let p = if refcount(p) == 1 {
        midad_rt_str_incref(p);
        p
    } else {
        let np = list_alloc(len, len.max(1));
        for j in 0..len {
            list_write(np, j, list_read(p, j));
        }
        np
    };
    list_write(p, i, v);
    p
}

/// The number of items.
#[no_mangle]
pub extern "C" fn midad_rt_list_len(p: i64) -> i64 {
    unsafe { list_parts(p) }.0
}

/// Item at index `i`; traps on out of bounds.
#[no_mangle]
pub extern "C" fn midad_rt_list_at(p: i64, i: i64) -> i64 {
    let (len, _) = unsafe { list_parts(p) };
    if i < 0 || i >= len {
        midad_rt_oob();
    }
    list_read(p, i)
}

/// Item at index `i`, or `d` when the index is outside the list.
#[no_mangle]
pub extern "C" fn midad_rt_list_at_or(p: i64, i: i64, d: i64) -> i64 {
    let (len, _) = unsafe { list_parts(p) };
    if i < 0 || i >= len {
        return d;
    }
    list_read(p, i)
}

/// The one way a native program refuses: `midad runtime error: <message>` on
/// stderr and exit status 1, the same message core and status the interpreter
/// and the C backend use. A panic must not unwind across the C ABI.
fn runtime_fail(message: &str) -> ! {
    eprintln!("midad runtime error: {message}");
    std::process::exit(1)
}

// Recursion in a compiled function is bounded by a counter, the way the
// interpreter bounds it. The C stack is the wrong thing to measure: it holds a
// few hundred frames and running out of it kills the process instead of
// answering. The limit is the interpreter's, from the same variable.
thread_local! {
    static CALL_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static CALL_DEPTH_MAX: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn call_depth_max() -> u32 {
    CALL_DEPTH_MAX.with(|m| {
        let v = m.get();
        if v != 0 {
            return v;
        }
        let n = std::env::var("MIDAD_MAX_DEPTH")
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .filter(|d| *d >= 8)
            .unwrap_or(4096);
        m.set(n);
        n
    })
}

/// One compiled call begins. Called at every call site the backend emits.
#[no_mangle]
pub extern "C" fn midad_rt_depth_enter() {
    let max = call_depth_max();
    let depth = CALL_DEPTH.with(|c| {
        let v = c.get().saturating_add(1);
        c.set(v);
        v
    });
    if depth > max {
        CALL_DEPTH.with(|c| c.set(0));
        runtime_fail(&format!(
            "call depth limit ({max}) exceeded: this run allows {max} nested calls; \
             MIDAD_MAX_DEPTH raises it and the stack grows with it"
        ));
    }
}

/// That call has returned.
#[no_mangle]
pub extern "C" fn midad_rt_depth_leave() {
    CALL_DEPTH.with(|c| {
        let v = c.get();
        if v > 0 {
            c.set(v - 1);
        }
    });
}

/// Trap: list index out of bounds. Aborts with a message; a panic must not
/// unwind across the C ABI, and native programs have no error channel yet.
#[no_mangle]
pub extern "C" fn midad_rt_oob() -> ! {
    runtime_fail("index out of range")
}

// ---- Maps (native v1: string keys, number values) ----
//
// Layout: [refcount: i64][bytes_after_header: i64][len: i64][slots: i64]
//         then `slots` open-addressing slots of [key_block_ptr: i64][value: i64].
// An empty slot has key_block_ptr == 0. `slots` is always a power of two and
// at least 8, and the table grows when len * 4 > slots * 3, so lookups are
// O(1) expected instead of the linear scan this started as.
//
// A map owns one reference to each key it holds. Because of those interior
// pointers, maps are released by midad_rt_map_decref, not the plain decref.
//
// Iteration order (keys(), printing) is sorted by key bytes, matching the
// interpreter's BTreeMap so a native program prints exactly what the
// interpreter prints for the same source.

const MAP_HDR: usize = 32;

unsafe fn map_parts(p: i64) -> (i64, i64) {
    let len = unsafe { std::ptr::read_unaligned((p + 16) as *const i64) };
    let slots = unsafe { std::ptr::read_unaligned((p + 24) as *const i64) };
    (len, slots)
}

fn map_alloc_slots(len: i64, slots: i64) -> i64 {
    let total = MAP_HDR + 16 * slots as usize;
    let mut block: Vec<u8> = Vec::with_capacity(total);
    block.extend_from_slice(&1i64.to_le_bytes());
    block.extend_from_slice(&((total - 16) as i64).to_le_bytes());
    block.extend_from_slice(&len.to_le_bytes());
    block.extend_from_slice(&slots.to_le_bytes());
    block.resize(total, 0);
    debug_assert_eq!(block.len(), block.capacity());
    let ptr = block.as_ptr() as i64;
    std::mem::forget(block);
    ptr
}

fn map_slot(p: i64, i: i64) -> (i64, i64) {
    let base = p + MAP_HDR as i64 + 16 * i;
    unsafe {
        (
            std::ptr::read_unaligned(base as *const i64),
            std::ptr::read_unaligned((base + 8) as *const i64),
        )
    }
}

fn map_set_slot(p: i64, i: i64, k: i64, v: i64) {
    let base = p + MAP_HDR as i64 + 16 * i;
    unsafe {
        std::ptr::write_unaligned(base as *mut i64, k);
        std::ptr::write_unaligned((base + 8) as *mut i64, v);
    }
}

/// FNV-1a over the key bytes. Any stable hash works here; keys are compared
/// byte-for-byte after probing, so collisions only cost time.
fn map_hash(key: i64) -> u64 {
    let bytes = unsafe { block_bytes(key) };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

/// The slot holding `key`, or None. Linear probing from the key's hash.
fn map_find(p: i64, key: i64) -> Option<i64> {
    let (_, slots) = unsafe { map_parts(p) };
    if slots == 0 {
        return None;
    }
    let mask = (slots - 1) as u64;
    let mut i = (map_hash(key) & mask) as i64;
    for _ in 0..slots {
        let (k, _) = map_slot(p, i);
        if k == 0 {
            return None;
        }
        if midad_rt_streq(k, key) == 1 {
            return Some(i);
        }
        i = (i + 1) & mask as i64;
    }
    None
}

/// Insert an entry into `p` that has room for it, assuming the key is absent.
fn map_insert_new(p: i64, key: i64, v: i64) {
    let (_, slots) = unsafe { map_parts(p) };
    let mask = (slots - 1) as u64;
    let mut i = (map_hash(key) & mask) as i64;
    for _ in 0..slots {
        let (k, _) = map_slot(p, i);
        if k == 0 {
            map_set_slot(p, i, key, v);
            return;
        }
        i = (i + 1) & mask as i64;
    }
    // unreachable with the load factor above; keep it a clean trap
    midad_rt_bad_split();
}

/// A new empty map (refcount 1).
#[no_mangle]
pub extern "C" fn midad_rt_map_new() -> i64 {
    map_alloc_slots(0, 8)
}

/// A uniquely owned copy of `m` with room for one more entry. The input
/// reference is never consumed.
fn map_reserve_owned(m: i64) -> i64 {
    let rc = refcount(m);
    let (len, slots) = unsafe { map_parts(m) };
    let need_grow = (len + 1) * 4 > slots * 3;
    if rc == 1 && !need_grow {
        midad_rt_str_incref(m);
        return m;
    }
    let new_slots = if need_grow { slots.max(4) * 2 } else { slots };
    let nm = map_alloc_slots(len, new_slots);
    for i in 0..slots {
        let (k, v) = map_slot(m, i);
        if k != 0 {
            midad_rt_str_incref(k);
            map_insert_new(nm, k, v);
        }
    }
    nm
}

/// Insert or overwrite `key` -> `v`. Borrows `m` and `key`; returns an owned map.
#[no_mangle]
pub extern "C" fn midad_rt_map_put(m: i64, key: i64, v: i64) -> i64 {
    let m = map_reserve_owned(m);
    if let Some(i) = map_find(m, key) {
        let (k, _) = map_slot(m, i);
        map_set_slot(m, i, k, v);
        return m;
    }
    let (len, _) = unsafe { map_parts(m) };
    midad_rt_str_incref(key);
    map_insert_new(m, key, v);
    unsafe { std::ptr::write_unaligned((m + 16) as *mut i64, len + 1) };
    m
}

/// `del(m, key)`: the map without that key. Borrows `m` and `key`, returns an
/// owned map, the convention `map_put` follows.
///
/// Deletion is by backward shift, the same as the C runtime's `mx_del`: after
/// the hole is closed, every entry in the cluster behind it moves back into the
/// hole unless its own home slot lies on the way. That keeps the probe loops in
/// `map_find`, `map_put` and `midad_rt_map_has` free of a third slot state.
#[no_mangle]
pub extern "C" fn midad_rt_map_del(m: i64, key: i64) -> i64 {
    let m = map_reserve_owned(m);
    let (len, slots) = unsafe { map_parts(m) };
    if slots == 0 {
        return m;
    }
    let mask = slots - 1;
    let mut i = (map_hash(key) & mask as u64) as i64;
    loop {
        let (k, _) = map_slot(m, i);
        if k == 0 {
            // the key is not in the map; nothing to delete
            return m;
        }
        if midad_rt_streq(k, key) == 1 {
            break;
        }
        i = (i + 1) & mask;
    }
    let (k, _) = map_slot(m, i);
    map_set_slot(m, i, 0, 0);
    midad_rt_str_decref(k);
    unsafe { std::ptr::write_unaligned((m + 16) as *mut i64, len - 1) };
    let mut hole = i;
    let mut scan = (hole + 1) & mask;
    loop {
        let (k, v) = map_slot(m, scan);
        if k == 0 {
            break;
        }
        let h = (map_hash(k) & mask as u64) as i64;
        // `scan` keeps its slot when its home lies on the way from the hole to
        // it; otherwise it moves back into the hole, which becomes the new one.
        let stays = if hole <= scan {
            h > hole && h <= scan
        } else {
            h > hole || h <= scan
        };
        if !stays {
            map_set_slot(m, hole, k, v);
            map_set_slot(m, scan, 0, 0);
            hole = scan;
        }
        scan = (scan + 1) & mask;
    }
    m
}

/// The value for `key`; traps when the key is missing.
#[no_mangle]
pub extern "C" fn midad_rt_map_get(m: i64, key: i64) -> i64 {
    match map_find(m, key) {
        Some(i) => map_slot(m, i).1,
        None => midad_rt_missing_key(),
    }
}

/// `get` without the trap: the value, or 0 when the key is absent.
///
/// The interpreter answers `none` for a missing key, and the compiled paths
/// build the same option from this: 0 is not a value a map of strings can
/// hold, so it stands for "nothing here" and the caller turns it into the
/// none sentinel.
#[no_mangle]
pub extern "C" fn midad_rt_map_get_opt(m: i64, key: i64) -> i64 {
    match map_find(m, key) {
        Some(i) => map_slot(m, i).1,
        None => 0,
    }
}

/// Trap: a map lookup for a key that is not there.
#[no_mangle]
pub extern "C" fn midad_rt_missing_key() -> ! {
    runtime_fail("map key not found")
}

/// 1 when `key` is present, else 0.
#[no_mangle]
pub extern "C" fn midad_rt_map_has(m: i64, key: i64) -> i64 {
    i64::from(map_find(m, key).is_some())
}

/// Decrement the map's refcount; at 0, release every key and free the block.
#[no_mangle]
pub extern "C" fn midad_rt_map_decref(m: i64) {
    let rc = refcount(m);
    if rc == -1 {
        return;
    }
    if rc > 1 {
        unsafe { std::ptr::write_unaligned(m as *mut i64, rc - 1) };
        return;
    }
    let (_, slots) = unsafe { map_parts(m) };
    for i in 0..slots {
        let (k, _) = map_slot(m, i);
        if k != 0 {
            midad_rt_str_decref(k);
        }
    }
    let total = MAP_HDR + 16 * slots as usize;
    drop(unsafe { Vec::from_raw_parts(m as *mut u8, total, total) });
}

/// Decrement a map whose values are strings: release the values it owns, then
/// the keys and the block, the way `midad_rt_map_decref` does for a map of
/// numbers. A map of strings needs its own release path because the plain one
/// would leak every value.
#[no_mangle]
pub extern "C" fn midad_rt_map_decref_str(m: i64) {
    let rc = refcount(m);
    if rc == -1 {
        return;
    }
    if rc > 1 {
        unsafe { std::ptr::write_unaligned(m as *mut i64, rc - 1) };
        return;
    }
    let (_, slots) = unsafe { map_parts(m) };
    for i in 0..slots {
        let (k, v) = map_slot(m, i);
        if k != 0 {
            midad_rt_str_decref(k);
            midad_rt_str_decref(v);
        }
    }
    let total = MAP_HDR + 16 * slots as usize;
    drop(unsafe { Vec::from_raw_parts(m as *mut u8, total, total) });
}

/// Lexicographic byte-order comparison of two string blocks: -1, 0 or 1.
#[no_mangle]
pub extern "C" fn midad_rt_str_cmp(a: i64, b: i64) -> i64 {
    let x = unsafe { block_bytes(a) };
    let y = unsafe { block_bytes(b) };
    match x.cmp(y) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// Decimal rendering of an integer as a fresh string block.
#[no_mangle]
pub extern "C" fn midad_rt_int_to_str(v: i64) -> i64 {
    alloc_block(v.to_string().as_bytes())
}

/// "true" / "false" as a fresh string block.
#[no_mangle]
pub extern "C" fn midad_rt_bool_to_str(b: i64) -> i64 {
    alloc_block(if b != 0 { b"true" } else { b"false" })
}

/// A float formatted exactly as the interpreter formats one (`format!("{v}")`),
/// as a fresh string block.
#[no_mangle]
pub extern "C" fn midad_rt_float_to_str(v: f64) -> i64 {
    alloc_block(format!("{v}").as_bytes())
}

/// `float.fixed(x, n)`: exactly `n` decimals, the one format control in the
/// language. The interpreter writes it with `format!("{:.*}", n, v)`, so this
/// is the same call and the same rounding, which is what keeps the two paths
/// printing one string instead of two nearly identical ones.
#[no_mangle]
pub extern "C" fn midad_rt_float_fixed(v: f64, digits: i64) -> i64 {
    let d = digits.clamp(0, 20) as usize;
    alloc_block(format!("{:.*}", d, v).as_bytes())
}

/// A command's `args`: the words after the command name, one string each. The
/// generated C main passes its own `argc`/`argv` here, so a native command sees
/// exactly what `midad run file.md <command> ...` sees.
#[no_mangle]
pub extern "C" fn midad_rt_args_from(argc: i64, argv: i64, from: i64) -> i64 {
    let argv = argv as *const *const std::os::raw::c_char;
    let mut list = midad_rt_list_new();
    let mut i = from;
    while i < argc {
        let p = unsafe { *argv.offset(i as isize) };
        let text = if p.is_null() {
            String::new()
        } else {
            unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned()
        };
        let block = alloc_block(text.as_bytes());
        list = midad_rt_list_push(list, block);
        i += 1;
    }
    list
}

// --- the template render buffer ---------------------------------------------
// One growable buffer per render, so a literal or a hole is copied in once
// instead of building a fresh block per piece and copying the accumulated text
// on every append. The buffer is a boxed Vec<u8>; the finished render is one
// block, allocated once at the end.

#[no_mangle]
pub extern "C" fn midad_rt_buf_new(hint: i64) -> i64 {
    let cap = if hint > 0 { hint as usize + 16 } else { 64 };
    Box::into_raw(Box::new(Vec::<u8>::with_capacity(cap))) as i64
}

#[no_mangle]
pub extern "C" fn midad_rt_buf_put(buf: i64, p: i64) {
    if buf == 0 || p == 0 {
        return;
    }
    let out = unsafe { &mut *(buf as *mut Vec<u8>) };
    out.extend_from_slice(unsafe { block_bytes(p) });
}

#[no_mangle]
pub extern "C" fn midad_rt_buf_put_escaped(buf: i64, p: i64) {
    if buf == 0 || p == 0 {
        return;
    }
    let out = unsafe { &mut *(buf as *mut Vec<u8>) };
    for &b in unsafe { block_bytes(p) } {
        match b {
            b'&' => out.extend_from_slice(b"&amp;"),
            b'<' => out.extend_from_slice(b"&lt;"),
            b'>' => out.extend_from_slice(b"&gt;"),
            b'"' => out.extend_from_slice(b"&quot;"),
            b'\'' => out.extend_from_slice(b"&#39;"),
            other => out.push(other),
        }
    }
}

#[no_mangle]
pub extern "C" fn midad_rt_buf_done(buf: i64) -> i64 {
    if buf == 0 {
        return alloc_block(&[]);
    }
    let out = unsafe { Box::from_raw(buf as *mut Vec<u8>) };
    alloc_block(&out)
}

/// Escape a string block for HTML text and attribute positions, as a fresh
/// block. Same table as `midad_core::html::escape`.
#[no_mangle]
pub extern "C" fn midad_rt_html_escape(p: i64) -> i64 {
    let src = str_of(p);
    let mut out = Vec::with_capacity(src.len());
    // The table is ASCII only, so working on bytes keeps UTF-8 intact.
    for &b in &src {
        match b {
            b'&' => out.extend_from_slice(b"&amp;"),
            b'<' => out.extend_from_slice(b"&lt;"),
            b'>' => out.extend_from_slice(b"&gt;"),
            b'"' => out.extend_from_slice(b"&quot;"),
            b'\'' => out.extend_from_slice(b"&#39;"),
            other => out.push(other),
        }
    }
    alloc_block(&out)
}

/// A float the way JSON writes one: the shortest text that reads back to the
/// same bits, with the fraction kept on a whole number (2 -> `2.0`), and `null`
/// for a value JSON has no number for. `midad_rt_float_to_str` is the `print`
/// form and drops the `.0`, so the two cannot share a function.
#[no_mangle]
pub extern "C" fn midad_rt_json_float(v: f64) -> i64 {
    let mut out = Vec::new();
    json_number_into(&mut out, v);
    alloc_block(&out)
}

/// A float the way JSON writes one: Debug's shortest round-trip form, which
/// keeps the `.0` serde_json keeps, and `null` for NaN and the infinities.
fn json_number_into(out: &mut Vec<u8>, v: f64) {
    if v.is_finite() {
        out.extend_from_slice(format!("{v:?}").as_bytes());
    } else {
        out.extend_from_slice(b"null");
    }
}

/// A string the way JSON writes one: quoted, with the escapes serde_json uses,
/// and every other byte (non-ASCII included) passed through unchanged.
#[no_mangle]
pub extern "C" fn midad_rt_json_string(p: i64) -> i64 {
    let src = str_of(p);
    let mut out = Vec::with_capacity(src.len() + 2);
    json_escape_into(&mut out, &src);
    alloc_block(&out)
}

fn json_escape_into(out: &mut Vec<u8>, src: &[u8]) {
    out.push(b'"');
    for &b in src {
        match b {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x0c => out.extend_from_slice(b"\\f"),
            other if other < 0x20 => {
                out.extend_from_slice(format!("\\u{other:04x}").as_bytes());
            }
            other => out.push(other),
        }
    }
    out.push(b'"');
}

/// `[1,2,3]`: a list of numbers as JSON text, in one block.
#[no_mangle]
pub extern "C" fn midad_rt_json_list_int(p: i64) -> i64 {
    let (len, _) = unsafe { list_parts(p) };
    let mut out = Vec::with_capacity(2 + 8 * len.max(0) as usize);
    out.push(b'[');
    for i in 0..len {
        if i > 0 {
            out.push(b',');
        }
        out.extend_from_slice(list_read(p, i).to_string().as_bytes());
    }
    out.push(b']');
    alloc_block(&out)
}

/// `[1.5,2.0]`: a list of floats, each written as json writes a number.
#[no_mangle]
pub extern "C" fn midad_rt_json_list_float(p: i64) -> i64 {
    let (len, _) = unsafe { list_parts(p) };
    let mut out = Vec::with_capacity(2 + 16 * len.max(0) as usize);
    out.push(b'[');
    for i in 0..len {
        if i > 0 {
            out.push(b',');
        }
        json_number_into(&mut out, f64::from_bits(list_read(p, i) as u64));
    }
    out.push(b']');
    alloc_block(&out)
}

/// `["a","b"]`: a list of strings, each escaped like a bare string.
#[no_mangle]
pub extern "C" fn midad_rt_json_list_str(p: i64) -> i64 {
    let (len, _) = unsafe { list_parts(p) };
    let mut out = Vec::new();
    out.push(b'[');
    for i in 0..len {
        if i > 0 {
            out.push(b',');
        }
        json_escape_into(&mut out, &str_of(list_read(p, i)));
    }
    out.push(b']');
    alloc_block(&out)
}

/// `{"a":1}`: a map of string keys to numbers, keys in the order the
/// interpreter prints them (sorted by bytes), separators a bare comma.
#[no_mangle]
pub extern "C" fn midad_rt_json_map_s(p: i64) -> i64 {
    let mut out = Vec::new();
    out.push(b'{');
    for (n, k) in map_sorted_keys(p).into_iter().enumerate() {
        if n > 0 {
            out.push(b',');
        }
        json_escape_into(&mut out, &str_of(k));
        out.push(b':');
        out.extend_from_slice(midad_rt_map_get(p, k).to_string().as_bytes());
    }
    out.push(b'}');
    alloc_block(&out)
}

/// `{"x":"y"}`: a map of string keys to string values.
#[no_mangle]
pub extern "C" fn midad_rt_json_map_str(p: i64) -> i64 {
    let mut out = Vec::new();
    out.push(b'{');
    for (n, k) in map_sorted_keys(p).into_iter().enumerate() {
        if n > 0 {
            out.push(b',');
        }
        json_escape_into(&mut out, &str_of(k));
        out.push(b':');
        json_escape_into(&mut out, &str_of(midad_rt_map_get(p, k)));
    }
    out.push(b'}');
    alloc_block(&out)
}

/// An option as JSON: `null` for None, the payload written as JSON for Some.
/// One helper per payload type, because the typed backend knows the type and a
/// shared writer would have to read a tag it does not have.
#[no_mangle]
pub extern "C" fn midad_rt_json_option_str(p: i64) -> i64 {
    if midad_rt_opt_is_some(p) == 0 {
        return alloc_block(b"null");
    }
    midad_rt_json_string(p)
}

#[no_mangle]
pub extern "C" fn midad_rt_json_option_int(p: i64) -> i64 {
    if midad_rt_opt_is_some(p) == 0 {
        return alloc_block(b"null");
    }
    alloc_block(midad_rt_box_value(p).to_string().as_bytes())
}

#[no_mangle]
pub extern "C" fn midad_rt_json_option_float(p: i64) -> i64 {
    if midad_rt_opt_is_some(p) == 0 {
        return alloc_block(b"null");
    }
    let mut out = Vec::new();
    json_number_into(&mut out, f64::from_bits(midad_rt_box_value(p) as u64));
    alloc_block(&out)
}

#[no_mangle]
pub extern "C" fn midad_rt_json_option_bool(p: i64) -> i64 {
    if midad_rt_opt_is_some(p) == 0 {
        return alloc_block(b"null");
    }
    alloc_block(if midad_rt_box_value(p) != 0 {
        b"true".as_slice()
    } else {
        b"false".as_slice()
    })
}

/// A result as JSON: its payload, Ok or Err, written the way a bare value is.
/// The error payload is always a string, so the string case needs one helper
/// for both halves.
#[no_mangle]
pub extern "C" fn midad_rt_json_result_str(r: i64) -> i64 {
    midad_rt_json_string(midad_rt_res_payload(r))
}

#[no_mangle]
pub extern "C" fn midad_rt_json_result_int(r: i64) -> i64 {
    if midad_rt_res_is_err(r) != 0 {
        return midad_rt_json_string(midad_rt_res_payload(r));
    }
    alloc_block(midad_rt_res_payload(r).to_string().as_bytes())
}

#[no_mangle]
pub extern "C" fn midad_rt_json_result_float(r: i64) -> i64 {
    if midad_rt_res_is_err(r) != 0 {
        return midad_rt_json_string(midad_rt_res_payload(r));
    }
    let mut out = Vec::new();
    json_number_into(&mut out, f64::from_bits(midad_rt_res_payload(r) as u64));
    alloc_block(&out)
}

#[no_mangle]
pub extern "C" fn midad_rt_json_result_bool(r: i64) -> i64 {
    if midad_rt_res_is_err(r) != 0 {
        return midad_rt_json_string(midad_rt_res_payload(r));
    }
    alloc_block(if midad_rt_res_payload(r) != 0 {
        b"true".as_slice()
    } else {
        b"false".as_slice()
    })
}

/// Pointer to the shared empty string block.
#[no_mangle]
pub extern "C" fn midad_rt_empty() -> i64 {
    &EMPTY as *const i64 as i64
}

fn alloc_block(bytes: &[u8]) -> i64 {
    let total = 16 + bytes.len();
    let mut block: Vec<u8> = Vec::with_capacity(total);
    block.extend_from_slice(&1i64.to_le_bytes()); // refcount
    block.extend_from_slice(&(bytes.len() as i64).to_le_bytes());
    block.extend_from_slice(bytes);
    debug_assert_eq!(block.len(), block.capacity());
    let ptr = block.as_ptr() as i64;
    std::mem::forget(block);
    ptr
}

/// Build the static block layout (refcount -1) for a &str, used for string
/// literals embedded in compiled data sections.
pub fn block_of(s: &str) -> Vec<u8> {
    let mut block = Vec::with_capacity(16 + s.len());
    block.extend_from_slice(&(-1i64).to_le_bytes());
    block.extend_from_slice(&(s.len() as i64).to_le_bytes());
    block.extend_from_slice(s.as_bytes());
    block
}

/// Read the bytes of a block.
///
/// # Safety
/// `p` must point to a `[refcount][len][bytes...]` block produced by this
/// runtime (heap block or compiled data section).
pub unsafe fn block_bytes(p: i64) -> &'static [u8] {
    let len = unsafe { std::ptr::read_unaligned((p + 8) as *const i64) } as usize;
    unsafe { std::slice::from_raw_parts((p + 16) as *const u8, len) }
}

fn refcount(p: i64) -> i64 {
    unsafe { std::ptr::read_unaligned(p as *const i64) }
}

/// Increment the refcount (no-op for static blocks).
#[no_mangle]
pub extern "C" fn midad_rt_str_incref(p: i64) {
    let rc = refcount(p);
    if rc == -1 {
        return;
    }
    unsafe { std::ptr::write_unaligned(p as *mut i64, rc + 1) };
}

/// Decrement the refcount, freeing the block at 0 (no-op for static blocks).
#[no_mangle]
pub extern "C" fn midad_rt_str_decref(p: i64) {
    let rc = refcount(p);
    if rc == -1 {
        return;
    }
    if rc <= 1 {
        let len = unsafe { std::ptr::read_unaligned((p + 8) as *const i64) } as usize;
        let total = 16 + len;
        drop(unsafe { Vec::from_raw_parts(p as *mut u8, total, total) });
        return;
    }
    unsafe { std::ptr::write_unaligned(p as *mut i64, rc - 1) };
}

/// Allocate an owned block (refcount 1) from raw parts.
///
/// # Safety
/// `src` must point to at least `len` readable bytes, or be null.
#[no_mangle]
pub unsafe extern "C" fn midad_rt_str_new(src: *const u8, len: i64) -> i64 {
    if len <= 0 || src.is_null() {
        return alloc_block(&[]);
    }
    let bytes = unsafe { std::slice::from_raw_parts(src, len as usize) };
    alloc_block(bytes)
}

/// Safe wrapper around [`midad_rt_str_new`] for Rust callers.
pub fn str_new(bytes: &[u8]) -> i64 {
    unsafe { midad_rt_str_new(bytes.as_ptr(), bytes.len() as i64) }
}

/// Concatenate two blocks; returns a new owned block (refcount 1).
#[no_mangle]
pub extern "C" fn midad_rt_concat(a: i64, b: i64) -> i64 {
    let (ab, bb) = unsafe { (block_bytes(a), block_bytes(b)) };
    // The interpreter's per-operation cap (MAX_STRING_BYTES, 64 MiB).
    if ab.len().saturating_add(bb.len()) > 64 * 1024 * 1024 {
        runtime_fail("string would exceed the 64 MiB limit");
    }
    let mut bytes = Vec::with_capacity(ab.len() + bb.len());
    bytes.extend_from_slice(ab);
    bytes.extend_from_slice(bb);
    alloc_block(&bytes)
}

/// Byte length of a block.
#[no_mangle]
pub extern "C" fn midad_rt_strlen(a: i64) -> i64 {
    unsafe { block_bytes(a) }.len() as i64
}

/// Pointer to the bytes of a block.
#[no_mangle]
pub extern "C" fn midad_rt_str_data(a: i64) -> *const u8 {
    unsafe { block_bytes(a) }.as_ptr()
}

/// Byte equality of two blocks (0/1).
#[no_mangle]
pub extern "C" fn midad_rt_streq(a: i64, b: i64) -> i64 {
    let eq = unsafe { block_bytes(a) == block_bytes(b) };
    i64::from(eq)
}

// --- stdlib: files, http, json ----------------------------------------------
// A read that cannot succeed answers None, and `write_file` answers a result:
// Ok(bytes written) or Err(the OS message). The shims below that still answer
// the empty string / 0 on failure are the ones with no failure reason worth a
// value.

fn block_to_string(p: i64) -> String {
    String::from_utf8_lossy(unsafe { block_bytes(p) }).into_owned()
}

/// The paths a native build was granted, registered by its generated entry
/// before the program runs.
///
/// A native grant binds a path, and the check below binds the same file the
/// interpreter's check binds: the literal path, with no symlink standing in it.
/// A host that registers nothing gets nothing, so a native `read_file` or
/// `write_file` with no registration is denied rather than allowed.
// A lock rather than a `OnceLock`: a process can compile more than one program
// (the tests do), and the newest program's grants are the ones in force.
static FS_GRANT_READ: std::sync::RwLock<Option<GrantTable>> = std::sync::RwLock::new(None);
static FS_GRANT_WRITE: std::sync::RwLock<Option<GrantTable>> = std::sync::RwLock::new(None);

/// The directory of the `.md` the program was compiled from.
///
/// A relative grant and a relative path both mean a path in that directory,
/// which is what the interpreter does (`midad_core::check::anchored`, SPEC.md:
/// "a relative one resolves against this file's directory"), so a compiled
/// program and the interpreted one open the same files wherever the process was
/// started. Empty or unset means the working directory, which is what a source
/// that did not come from a file has always used.
static PROGRAM_DIR: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// Register the program's directory from Rust, for the JIT path.
pub fn set_program_dir(dir: &str) {
    if let Ok(mut d) = PROGRAM_DIR.write() {
        *d = Some(dir.to_string());
    }
}

/// Register the program's directory for a whole-program native build. The
/// generated entry calls this once, before the program runs.
#[no_mangle]
pub extern "C" fn midad_rt_program_dir_set(dir: *const u8, len: usize) {
    if let Some(d) = str_from_raw(dir, len) {
        set_program_dir(&d);
    }
}

/// The bytes of a data-section string a generated entry passed in.
fn str_from_raw(ptr: *const u8, len: usize) -> Option<String> {
    if ptr.is_null() || len == 0 {
        return None;
    }
    // SAFETY: the generated entry passes a data-section string of `len` bytes
    // that outlives the call.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    Some(String::from_utf8_lossy(bytes).into_owned())
}

/// A path as the program means it: an absolute path stands as written, and a
/// relative one resolves against the program's directory. This is the same rule
/// the interpreter applies before its own grant check, so the two agree on
/// which file a relative path names.
fn anchored_path(p: &str) -> String {
    if std::path::Path::new(p).is_absolute() {
        return p.to_string();
    }
    let dir = match PROGRAM_DIR.read() {
        Ok(d) => d.clone(),
        Err(_) => None,
    };
    match dir {
        Some(d) if !d.is_empty() => std::path::Path::new(&d).join(p).to_string_lossy().into_owned(),
        _ => p.to_string(),
    }
}

/// A program's granted paths, and where each of them resolved when the table
/// was registered.
///
/// The location is resolved once, here, and never again: a link swapped after
/// startup changes where the path resolves, so it stops matching this table and
/// the call is denied. A table re-resolved per call would follow the swap.
#[derive(Clone, Default)]
struct GrantTable {
    /// The paths exactly as the program wrote them, for the message and for the
    /// case where nothing resolves at all.
    literal: Vec<String>,
    /// Each path with its parent canonicalized and its last component kept as
    /// written, so a symlink standing at the granted name is not followed.
    slot: Vec<std::path::PathBuf>,
    /// The grants that name a directory (`data/` or `data/**`): the anchored
    /// text, and the directory it resolved to when the table was registered.
    /// Resolving once, here, is what keeps a directory grant off the hot path:
    /// the call compares the target's slot against these, the rule
    /// `midad_core::check::fs_ok_runtime_inner` applies in the interpreter.
    /// That crate carries the parser and cannot be linked into every program,
    /// so the rule lives twice, and this comment is the link between them.
    dirs: Vec<(String, Option<std::path::PathBuf>)>,
}

impl GrantTable {
    fn new(paths: &[String]) -> Self {
        // A relative grant means a path in the program's directory, the same
        // rule `anchored_path` applies to a call, so the table and the call
        // agree on the file they name.
        let anchored: Vec<String> = paths.iter().map(|p| anchored_path(p)).collect();
        Self {
            slot: anchored
                .iter()
                .map(|p| slot_of(p).unwrap_or_else(|| std::path::PathBuf::from(p)))
                .collect(),
            dirs: anchored
                .iter()
                .filter(|p| is_dir_grant(p))
                .map(|g| {
                    let dir = dir_of_grant(g);
                    let dir = if dir.is_empty() { "/" } else { dir };
                    (g.clone(), std::fs::canonicalize(dir).ok())
                })
                .collect(),
            literal: anchored,
        }
    }
}

/// Where `path` points right now: the parent canonicalized, the last component
/// kept as written. `None` when there is nothing there to resolve.
fn slot_of(path: &str) -> Option<std::path::PathBuf> {
    let path = std::path::Path::new(path);
    let name = path.file_name()?;
    let parent = path.parent()?;
    let parent = if parent.as_os_str().is_empty() { std::path::Path::new(".") } else { parent };
    Some(std::fs::canonicalize(parent).ok()?.join(name))
}

/// Register the program's grants from Rust, for the JIT path, where the
/// compiler runs in the same process as the runtime.
pub fn set_fs_grants(read: &[String], write: &[String]) {
    if let Ok(mut grants) = FS_GRANT_READ.write() {
        *grants = Some(GrantTable::new(read));
    }
    if let Ok(mut grants) = FS_GRANT_WRITE.write() {
        *grants = Some(GrantTable::new(write));
    }
}

fn grant_list(ptr: *const u8, len: usize) -> Vec<String> {
    if ptr.is_null() || len == 0 {
        return Vec::new();
    }
    // SAFETY: the generated entry passes a data-section string of `len` bytes
    // that outlives the call.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    String::from_utf8_lossy(bytes)
        .split('\n')
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

/// Register the program's `fs_read` and `fs_write` grants, one path per line.
///
/// The generated entry of a native build calls this once, before the program
/// runs. Registering twice keeps the first table.
#[no_mangle]
pub extern "C" fn midad_rt_grants_set(
    read: *const u8,
    read_len: usize,
    write: *const u8,
    write_len: usize,
) {
    let read = grant_list(read, read_len);
    let write = grant_list(write, write_len);
    set_fs_grants(&read, &write);
}

/// The grant decision for one call: three states, so a compiled program can
/// answer the way the interpreter does instead of with a single bit.
///
/// `Refused` and `Unresolvable` are both refusals and print the same sentence.
/// If they could be told apart by their text, a program holding a narrow grant
/// could ask whether any path exists by reading the error, and the grant table
/// would be a listing oracle. The decision is made before the target itself is
/// touched: only the parent directory is resolved, which is the comparison the
/// table is made of, and a granted target that is not there goes on to the
/// filesystem and reports the OS error, the way the interpreter does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Grant {
    /// The target is the slot a granted path resolved to, or the granted name
    /// itself where nothing resolves yet (a write that creates the file).
    Allowed,
    /// The target resolved to something no grant covers.
    Refused,
    /// The target resolved to nothing at all.
    Unresolvable,
}

/// The one rule both native file builtins use: the path must resolve to the
/// place a granted path resolved to.
///
/// Comparing resolved locations rather than strings is what makes a grant work
/// on a system whose own directories are links: macOS keeps the temporary
/// directory under `/var`, and `/var` is a symlink to `/private/var`, so a
/// literal comparison denied every granted read of a temp file while the
/// interpreter read it. The grant's location was fixed when the table was
/// registered, so a link swapped afterwards no longer matches.
fn grant_decision(path: &str, write: bool) -> Grant {
    let table = if write { &FS_GRANT_WRITE } else { &FS_GRANT_READ };
    let Ok(table) = table.read() else { return Grant::Refused };
    let Some(table) = table.as_ref() else { return Grant::Refused };
    if path.contains('\0') {
        return Grant::Refused;
    }
    let resolved = slot_of(path);
    if resolved.as_ref().is_some_and(|p| p.file_name().is_some_and(|n| n == "..")) {
        return Grant::Refused;
    }
    if resolved.as_ref().is_some_and(|target| table.slot.iter().any(|g| g == target)) {
        return Grant::Allowed;
    }
    // A directory grant covers what is under it, compared on resolved
    // locations: a target whose parent resolves inside the granted directory is
    // inside the grant. A link standing at the granted directory name, or at
    // the target's own name, is refused, so a grant cannot be rewritten to cover
    // whatever a link points at.
    for (grant, granted) in &table.dirs {
        let dir = dir_of_grant(grant);
        let dir = if dir.is_empty() { "/" } else { dir };
        if symlink_at(dir) || symlink_at(path) {
            continue;
        }
        if let (Some(target), Some(granted)) = (resolved.as_ref(), granted.as_ref()) {
            if target.starts_with(granted) && target != granted {
                return Grant::Allowed;
            }
        }
    }
    match resolved {
        Some(_) => Grant::Refused,
        // Nothing resolves, so there is no file there to open: the text is all
        // there is, and a write that would create the file compares the name.
        None => {
            if table.literal.iter().any(|granted| granted == path) {
                Grant::Allowed
            } else {
                Grant::Unresolvable
            }
        }
    }
}

/// Whether a grant covers the target by text, the way the checker does it
/// (`midad_core::check::fs_ok_lexical_inner`): the exact path, or a directory
/// grant whose components prefix the target's. `..` never matches by text.
fn grant_covers_textually(path: &str, write: bool) -> bool {
    let table = if write { &FS_GRANT_WRITE } else { &FS_GRANT_READ };
    let Ok(table) = table.read() else { return false };
    let Some(table) = table.as_ref() else { return false };
    if table.literal.iter().any(|g| g == path) {
        return true;
    }
    let Some(target) = plain_components(path) else { return false };
    table.dirs.iter().any(|(grant, _)| {
        let dir = dir_of_grant(grant);
        if dir.starts_with('/') != path.starts_with('/') {
            return false;
        }
        match plain_components(dir) {
            Some(d) => target.len() > d.len() && target[..d.len()] == d[..],
            None => false,
        }
    })
}

/// The directory a refused path names that is not there, as the program wrote
/// it, or `None`. This is `midad_core::check::missing_parent`: only a target the
/// grant covers by text can be a missing directory, so the sentence that names
/// the directory can never fire for a path outside the grant and cannot tell a
/// program whether such a path's directory exists.
fn missing_parent(written: &str, anchored: &str, write: bool) -> Option<String> {
    let raw = std::path::Path::new(written).parent()?;
    if raw.as_os_str().is_empty() {
        return None;
    }
    if !grant_covers_textually(anchored, write) {
        return None;
    }
    if std::path::Path::new(anchored).parent().map(|p| p.exists()).unwrap_or(true) {
        return None;
    }
    Some(raw.to_string_lossy().into_owned())
}

fn is_dir_grant(grant: &str) -> bool {
    grant.ends_with('/') || grant.ends_with("/**")
}

fn dir_of_grant(grant: &str) -> &str {
    grant.strip_suffix("/**").unwrap_or(grant)
}

/// Path components with `.` dropped; `None` when a `..` appears.
fn plain_components(p: &str) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// A link standing at the target itself is refused: the grant names a slot, not
/// whatever a link points at. Checked after the grant decision, and only on a
/// target the program was granted, so it can never say anything about a path
/// outside the table.
fn symlink_at(path: &str) -> bool {
    std::fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false)
}

/// Read an entire file into a new owned block; empty string on failure.
#[no_mangle]
pub extern "C" fn midad_rt_read_file(path: i64) -> i64 {
    let written = block_to_string(path);
    let p = anchored_path(&written);
    if grant_decision(&p, false) != Grant::Allowed || symlink_at(&p) {
        runtime_fail(&match missing_parent(&written, &p, false) {
            Some(d) => format!("`read_file` refused \"{written}\": the directory \"{d}\" does not exist"),
            None => format!("`read_file` on \"{written}\" denied: missing `fs_read` permission"),
        });
    }
    if let Ok(meta) = std::fs::metadata(&p) {
        if meta.len() > 16 * 1024 * 1024 {
            runtime_fail("`read_file` refused: the file is over the 16 MiB (16777216 byte) limit");
        }
    }
    match std::fs::read(&p) {
        Ok(bytes) => alloc_block(&bytes),
        Err(_) => midad_rt_opt_none(),
    }
}

/// Write a string block to a file; Ok(bytes written) or Err(the OS message).
#[no_mangle]
pub extern "C" fn midad_rt_write_file(path: i64, contents: i64) -> i64 {
    let written = block_to_string(path);
    let p = anchored_path(&written);
    if grant_decision(&p, true) != Grant::Allowed || symlink_at(&p) {
        runtime_fail(&match missing_parent(&written, &p, true) {
            Some(d) => format!("`write_file` refused \"{written}\": the directory \"{d}\" does not exist"),
            None => format!("`write_file` on \"{written}\" denied: missing `fs_write` permission"),
        });
    }
    let c = unsafe { block_bytes(contents) };
    match std::fs::write(&p, c) {
        Ok(()) => midad_rt_res_ok_i64(c.len() as i64),
        Err(e) => midad_rt_res_err(alloc_block(format!("{e}: {written}").as_bytes())),
    }
}

/// Check the address the URL names, and return the pin the client must use.
///
/// The rules are `midad-net`'s, the same ones the interpreter applies, with no
/// exception list: a compiled binary carries no permission table, so it cannot
/// tell a host the program named from one it did not, and refusing every private
/// address is the only answer that cannot be widened. The pin is what closes the
/// window between the check and the connection: the client connects to the
/// address that was checked, not to a second DNS answer.
fn checked_pin(what: &str, u: &str) -> Option<midad_net::Pin> {
    match midad_net::plan_with(u, midad_net::Policy::PublicOnly) {
        Ok(pin) => pin,
        Err(midad_net::Refusal::NoHost) => None,
        Err(midad_net::Refusal::Denied(why)) => {
            runtime_fail(&format!("`{what}` on \"{u}\" denied: {why}"))
        }
    }
}

/// HTTP GET the URL body into a new owned block; empty string on failure.
///
/// The address is checked and pinned first (see `checked_pin`), then the request
/// goes through `midad-net`'s in-process client, the same client the interpreter
/// uses: nothing has to be installed on the host, the proxy environment is
/// ignored, and a redirect is not followed, because a native program has no
/// permission table and a hop cannot be re-checked.
#[no_mangle]
pub extern "C" fn midad_rt_http_get(url: i64) -> i64 {
    let u = block_to_string(url);
    let pin = checked_pin("http_get", &u);
    match midad_net::fetch_once(&u, pin.as_ref()) {
        Some((status, _location, body)) if (200..300).contains(&status) => alloc_block(body.as_bytes()),
        _ => midad_rt_opt_none(),
    }
}

/// HTTP POST `body` to the URL with `ctype` as its content type, the 2xx answer
/// in a new owned block; None on failure.
///
/// Same address check and pin as `http_get`, and no redirect is followed: a POST
/// answered with a redirect was not delivered, and following it would send the
/// body a second time to a host the program never named.
#[no_mangle]
pub extern "C" fn midad_rt_http_post(url: i64, body: i64, ctype: i64) -> i64 {
    let u = block_to_string(url);
    let b = block_to_string(body);
    let ct = block_to_string(ctype);
    let pin = checked_pin("http_post", &u);
    match midad_net::fetch_post(&u, pin.as_ref(), &b, &ct) {
        Some((status, answer)) if (200..300).contains(&status) => alloc_block(answer.as_bytes()),
        _ => midad_rt_opt_none(),
    }
}

/// Get a value from a JSON document by dotted path ("a.b.0.c": object keys
/// and array indices) as a new owned block. Strings are returned unquoted;
/// numbers/bools/objects/arrays as JSON text. Missing paths and invalid JSON
/// return the empty string.
#[no_mangle]
pub extern "C" fn midad_rt_json_get(json: i64, key: i64) -> i64 {
    let j = block_to_string(json);
    let k = block_to_string(key);
    let v: serde_json::Value = match serde_json::from_str(&j) {
        Ok(v) => v,
        Err(_) => return midad_rt_opt_none(),
    };
    match json_path(&v, &k) {
        Some(serde_json::Value::String(s)) => alloc_block(s.as_bytes()),
        Some(other) => alloc_block(other.to_string().as_bytes()),
        None => midad_rt_opt_none(),
    }
}

fn json_path<'a>(mut v: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    for part in path.split('.') {
        v = match v {
            serde_json::Value::Object(m) => m.get(part)?,
            serde_json::Value::Array(arr) => arr.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(v)
}

/// Report a fatal runtime error and exit (native has no error channel yet;
/// the interpreter reports a proper diagnostic).
#[no_mangle]
pub extern "C" fn midad_rt_div_zero() -> ! {
    runtime_fail("division by zero");
}

/// Integer arithmetic left the range of a 64-bit number. The interpreter and the
/// C backend refuse the same way; wrapping would print a wrong answer.
#[no_mangle]
pub extern "C" fn midad_rt_overflow() -> ! {
    runtime_fail("integer overflow");
}

// ---- Results (native v1: Ok payload scalar or string, Err string) ----
//
// Layout: an ordinary block whose 16-byte body is [tag: i64][payload: i64].
// tag 0 = Ok scalar (payload is 8 bytes of bits), 1 = Ok string, 2 = Err
// string. String payloads are owned references released by
// midad_rt_res_decref. The header keeps the generic incref working unchanged;
// only decref needs the tag.

const RES_OK_SCALAR: i64 = 0;
const RES_OK_STR: i64 = 1;
const RES_ERR_STR: i64 = 2;
const RES_ERR_SCALAR: i64 = 3;
const RES_ERR_LIST: i64 = 4;
const RES_ERR_MAP: i64 = 5;
const RES_ERR_OPT: i64 = 6;

fn res_new(tag: i64, payload: i64) -> i64 {
    let mut body = [0u8; 16];
    body[0..8].copy_from_slice(&tag.to_le_bytes());
    body[8..16].copy_from_slice(&payload.to_le_bytes());
    alloc_block(&body)
}

/// Ok(scalar bits).
#[no_mangle]
pub extern "C" fn midad_rt_res_ok_i64(bits: i64) -> i64 {
    res_new(RES_OK_SCALAR, bits)
}

/// Ok(string). Takes ownership of one reference to `s`.
#[no_mangle]
pub extern "C" fn midad_rt_res_ok_str(s: i64) -> i64 {
    res_new(RES_OK_STR, s)
}

/// Err(string). Takes ownership of one reference to `s`.
#[no_mangle]
pub extern "C" fn midad_rt_res_err(s: i64) -> i64 {
    res_new(RES_ERR_STR, s)
}

/// Err(scalar bits).
#[no_mangle]
pub extern "C" fn midad_rt_res_err_scalar(bits: i64) -> i64 {
    res_new(RES_ERR_SCALAR, bits)
}

/// Err(list). Takes ownership of one reference to the list block.
#[no_mangle]
pub extern "C" fn midad_rt_res_err_list(l: i64) -> i64 {
    res_new(RES_ERR_LIST, l)
}

/// Err(map). Takes ownership of one reference to the map block.
#[no_mangle]
pub extern "C" fn midad_rt_res_err_map(m: i64) -> i64 {
    res_new(RES_ERR_MAP, m)
}

/// Err(option). The payload is the option representation itself (the None
/// sentinel or a string/boxed-scalar block).
#[no_mangle]
pub extern "C" fn midad_rt_res_err_opt(o: i64) -> i64 {
    res_new(RES_ERR_OPT, o)
}

/// The tag of a result block (0 = Ok scalar, 1 = Ok string, 2 = Err string,
/// 3 = Err scalar, 4 = Err list, 5 = Err map, 6 = Err option).
#[no_mangle]
pub extern "C" fn midad_rt_res_tag(p: i64) -> i64 {
    unsafe { std::ptr::read_unaligned((p + 16) as *const i64) }
}

/// 1 when the result is Err, else 0.
#[no_mangle]
pub extern "C" fn midad_rt_res_is_err(p: i64) -> i64 {
    i64::from(midad_rt_res_tag(p) >= RES_ERR_STR)
}

/// The 8-byte payload slot (scalar bits or a string block pointer).
#[no_mangle]
pub extern "C" fn midad_rt_res_payload(p: i64) -> i64 {
    unsafe { std::ptr::read_unaligned((p + 24) as *const i64) }
}

/// unwrap_or for scalar results: payload if Ok, else `default`.
/// Does not touch the result's refcount; the caller releases it.
#[no_mangle]
pub extern "C" fn midad_rt_res_unwrap_or_i64(r: i64, default: i64) -> i64 {
    if midad_rt_res_tag(r) == RES_OK_SCALAR {
        midad_rt_res_payload(r)
    } else {
        default
    }
}

/// unwrap_or for string results. Consumes the caller's reference to `r`;
/// `default` must already be owned by the caller. Returns an owned string:
/// the payload with a fresh reference, or `default`.
#[no_mangle]
pub extern "C" fn midad_rt_res_unwrap_or_str(r: i64, default: i64) -> i64 {
    if midad_rt_res_tag(r) == RES_OK_STR {
        let payload = midad_rt_res_payload(r);
        midad_rt_str_incref(payload);
        midad_rt_res_decref(r);
        payload
    } else {
        midad_rt_res_decref(r);
        default
    }
}

/// Decrement a result's refcount; at 0, release any string payload and free.
#[no_mangle]
pub extern "C" fn midad_rt_res_decref(p: i64) {
    let rc = refcount(p);
    if rc == -1 {
        return;
    }
    if rc <= 1 {
        let tag = midad_rt_res_tag(p);
        let payload = midad_rt_res_payload(p);
        match tag {
            // strings, lists and boxed scalars share the block header
            RES_OK_STR | RES_ERR_STR | RES_ERR_LIST => midad_rt_str_decref(payload),
            RES_ERR_MAP => midad_rt_map_decref(payload),
            RES_ERR_OPT
                if payload != midad_rt_opt_none() => {
                    midad_rt_str_decref(payload);
                }
            _ => {}
        }
        let len = unsafe { std::ptr::read_unaligned((p + 8) as *const i64) } as usize;
        let total = 16 + len;
        drop(unsafe { Vec::from_raw_parts(p as *mut u8, total, total) });
        return;
    }
    unsafe { std::ptr::write_unaligned(p as *mut i64, rc - 1) };
}

/// Number of entries in a map.
#[no_mangle]
pub extern "C" fn midad_rt_map_len(m: i64) -> i64 {
    unsafe { map_parts(m) }.0
}

/// The i-th occupied slot of a map, in table order. Used by callers that walk
/// every entry (printing sorts by key first, so the table order never shows).
fn map_nth_occupied(m: i64, i: i64) -> (i64, i64) {
    let (_, slots) = unsafe { map_parts(m) };
    let mut seen = 0;
    for s in 0..slots {
        let e = map_slot(m, s);
        if e.0 != 0 {
            if seen == i {
                return e;
            }
            seen += 1;
        }
    }
    midad_rt_oob()
}

/// The key (a string block pointer) of map entry `i`, in table order.
#[no_mangle]
pub extern "C" fn midad_rt_map_key_at(m: i64, i: i64) -> i64 {
    map_nth_occupied(m, i).0
}

/// The value of map entry `i`, in table order.
#[no_mangle]
pub extern "C" fn midad_rt_map_val_at(m: i64, i: i64) -> i64 {
    map_nth_occupied(m, i).1
}

/// Every occupied key, sorted by bytes: the interpreter's BTreeMap order.
fn map_sorted_keys(m: i64) -> Vec<i64> {
    let (_, slots) = unsafe { map_parts(m) };
    let mut keys = Vec::new();
    for i in 0..slots {
        let (k, _) = map_slot(m, i);
        if k != 0 {
            keys.push(k);
        }
    }
    keys.sort_by(|a, b| unsafe { block_bytes(*a) }.cmp(unsafe { block_bytes(*b) }));
    keys
}

// ---- Printing ----
// `print` inside compiled code. The text must match the interpreter's
// `Value::display`: ints as-is, floats via Rust's `{f}`, booleans as
// true/false, strings raw, lists and maps as compact JSON.

fn out(bytes: &[u8]) {
    use std::io::Write as _;
    let mut o = std::io::stdout();
    let _ = o.write_all(bytes);
    let _ = o.write_all(b"\n");
}

fn str_of(p: i64) -> Vec<u8> {
    let n = midad_rt_strlen(p);
    if n <= 0 {
        return Vec::new();
    }
    let d = midad_rt_str_data(p);
    if d.is_null() {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(d, n as usize) }.to_vec()
}

/// Parse an integer from a string block, aborting on text that is not one.
/// This matches the interpreter's `int()`: `int.parse()` is the option-returning
/// form and never aborts.
#[no_mangle]
pub extern "C" fn midad_rt_parse_int(p: i64) -> i64 {
    let bytes = str_of(p);
    match std::str::from_utf8(&bytes).ok().and_then(|t| t.trim().parse::<i64>().ok()) {
        Some(v) => v,
        None => midad_rt_bad_number(),
    }
}

/// Trap: `int()` on a string that is not a number.
#[no_mangle]
pub extern "C" fn midad_rt_bad_number() -> ! {
    runtime_fail("`int`: not an integer")
}

/// `int(x)` for a float: truncate toward zero, and refuse what does not fit an
/// i64 instead of saturating or trapping, as the interpreter does.
#[no_mangle]
pub extern "C" fn midad_rt_float_to_int(v: f64) -> i64 {
    if !v.is_finite() {
        runtime_fail("`int`: cannot convert to int");
    }
    let t = v.trunc();
    if !(-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&t) {
        runtime_fail("`int`: out of range");
    }
    t as i64
}

/// `ends_with`: a byte suffix test, the other half of `starts_with`.
#[no_mangle]
pub extern "C" fn midad_rt_ends_with(s: i64, suffix: i64) -> i64 {
    let hay = unsafe { block_bytes(s) };
    let tail = unsafe { block_bytes(suffix) };
    if tail.len() > hay.len() {
        return 0;
    }
    i64::from(hay.ends_with(tail))
}

/// `lines`: one element per line, the `\r` of a CRLF file taken off, and no
/// empty last line for text that ends in a newline. The interpreter asks
/// `str::lines`, which does exactly this; this walks the bytes so the answer
/// does not depend on the text being valid UTF-8.
#[no_mangle]
pub extern "C" fn midad_rt_lines(s: i64) -> i64 {
    let hay = unsafe { block_bytes(s) };
    let mut parts = Vec::new();
    let mut start = 0usize;
    while start < hay.len() {
        let mut end = start;
        while end < hay.len() && hay[end] != b'\n' {
            end += 1;
        }
        let mut stop = end;
        if stop > start && hay[stop - 1] == b'\r' {
            stop -= 1;
        }
        parts.push(alloc_block(&hay[start..stop]));
        start = end + 1;
    }
    list_from_owned(parts)
}

/// `abs`, `min` and `max` keep the type they were given. `abs` of the one value
/// with no positive counterpart stops the program, the way `-` refuses
/// overflow. `min` and `max` compare with `<` and `>`, so a NaN loses the
/// comparison here exactly as it does in the interpreter.
#[no_mangle]
pub extern "C" fn midad_rt_abs_i64(v: i64) -> i64 {
    match v.checked_abs() {
        Some(a) => a,
        None => runtime_fail("integer overflow"),
    }
}

#[no_mangle]
pub extern "C" fn midad_rt_abs_f64(v: f64) -> f64 {
    if v < 0.0 {
        -v
    } else {
        v
    }
}

#[no_mangle]
pub extern "C" fn midad_rt_min_i64(a: i64, b: i64) -> i64 {
    if a < b {
        a
    } else {
        b
    }
}

#[no_mangle]
pub extern "C" fn midad_rt_max_i64(a: i64, b: i64) -> i64 {
    if a > b {
        a
    } else {
        b
    }
}

#[no_mangle]
pub extern "C" fn midad_rt_min_f64(a: f64, b: f64) -> f64 {
    if a < b {
        a
    } else {
        b
    }
}

#[no_mangle]
pub extern "C" fn midad_rt_max_f64(a: f64, b: f64) -> f64 {
    if a > b {
        a
    } else {
        b
    }
}

/// A rounded value as a whole number, refused rather than wrapped when it
/// cannot be one: the same check and the same words `int` uses.
fn whole(t: f64, name: &str) -> i64 {
    if !t.is_finite() {
        runtime_fail(&format!("{name}: cannot convert to int"));
    }
    if !(-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&t) {
        runtime_fail(&format!("{name}: out of range"));
    }
    t as i64
}

#[no_mangle]
pub extern "C" fn midad_rt_round_i64(v: f64) -> i64 {
    whole(v.round(), "`round`")
}

#[no_mangle]
pub extern "C" fn midad_rt_floor_i64(v: f64) -> i64 {
    whole(v.floor(), "`floor`")
}

#[no_mangle]
pub extern "C" fn midad_rt_ceil_i64(v: f64) -> i64 {
    whole(v.ceil(), "`ceil`")
}

/// `url_encode`: the unreserved set (`A-Z a-z 0-9 - _ . ~`) passes through and
/// every other byte of the UTF-8 form becomes `%XX`, uppercase, which is what a
/// query string or a path segment expects.
#[no_mangle]
pub extern "C" fn midad_rt_url_encode(s: i64) -> i64 {
    const HEX: [u8; 16] = *b"0123456789ABCDEF";
    let hay = unsafe { block_bytes(s) };
    let mut out: Vec<u8> = Vec::with_capacity(hay.len() * 3);
    for b in hay {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b),
            _ => {
                out.push(b'%');
                out.push(HEX[(b >> 4) as usize]);
                out.push(HEX[(b & 15) as usize]);
            }
        }
    }
    alloc_block(&out)
}

/// One hex digit, or `None`.
fn hexval(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// `url_decode`: the inverse of `url_encode`, and `+` reads as a space because
/// that is what a query string means by it. A `%` without two hex digits and a
/// run of escapes that is not valid UTF-8 both stop the program, as they do in
/// the interpreter and in the C runtime.
#[no_mangle]
pub extern "C" fn midad_rt_url_decode(s: i64) -> i64 {
    let hay = unsafe { block_bytes(s) };
    let mut out: Vec<u8> = Vec::with_capacity(hay.len());
    let mut i = 0;
    while i < hay.len() {
        match hay[i] {
            b'%' => {
                let hi = hay.get(i + 1).copied().and_then(hexval);
                let lo = hay.get(i + 2).copied().and_then(hexval);
                match (hi, lo) {
                    (Some(h), Some(l)) => {
                        out.push((h << 4) | l);
                        i += 3;
                    }
                    _ => runtime_fail("`url_decode`: a `%` needs two hex digits"),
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
    if std::str::from_utf8(&out).is_err() {
        runtime_fail("`url_decode`: the escapes are not valid UTF-8");
    }
    alloc_block(&out)
}

/// Print an integer and a newline.
#[no_mangle]
pub extern "C" fn midad_rt_print_i64(v: i64) {
    out(v.to_string().as_bytes());
}

/// Print a float and a newline.
#[no_mangle]
pub extern "C" fn midad_rt_print_f64(v: f64) {
    out(format!("{v}").as_bytes());
}

/// Print true/false and a newline.
#[no_mangle]
pub extern "C" fn midad_rt_print_bool(b: i64) {
    out(if b != 0 { b"true" } else { b"false" });
}

/// Print a string block and a newline.
#[no_mangle]
pub extern "C" fn midad_rt_print_str(p: i64) {
    out(&str_of(p));
}

/// Print a list of numbers as `[1,2,3]`.
#[no_mangle]
pub extern "C" fn midad_rt_print_list(p: i64) {
    let n = midad_rt_list_len(p);
    let mut s = String::from("[");
    for i in 0..n {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&midad_rt_list_at(p, i).to_string());
    }
    s.push(']');
    out(s.as_bytes());
}

/// Print a list of floats in the interpreter's JSON-ish shape: `[1.5,2]`.
#[no_mangle]
pub extern "C" fn midad_rt_print_f64_list(p: i64) {
    let n = midad_rt_list_len(p);
    let mut s = String::from("[");
    for i in 0..n {
        if i > 0 {
            s.push(',');
        }
        let bits = midad_rt_list_at(p, i) as u64;
        s.push_str(&format!("{}", f64::from_bits(bits)));
    }
    s.push(']');
    out(s.as_bytes());
}

// ---- String lists: split, join, map keys ----
//
// A list of strings uses the same block layout as a list of numbers: each slot
// holds a pointer to a string block, and the list owns one reference to every
// element. Releasing one therefore needs midad_rt_str_list_decref, which releases
// the elements before freeing the block itself.

fn list_from_owned(items: Vec<i64>) -> i64 {
    let n = items.len() as i64;
    let p = list_alloc(n, n.max(1));
    for (i, v) in items.into_iter().enumerate() {
        list_write(p, i as i64, v);
    }
    p
}

fn find_sub(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() || from > hay.len() - needle.len() {
        return None;
    }
    // A one-byte separator (by far the common case) is a plain byte scan, which
    // the compiler can vectorise; the general loop below compares slices.
    if needle.len() == 1 {
        let c = needle[0];
        return hay[from..].iter().position(|&b| b == c).map(|i| i + from);
    }
    (from..=hay.len() - needle.len()).find(|&i| &hay[i..i + needle.len()] == needle)
}

/// Trap: split() with an empty separator would never advance.
#[no_mangle]
pub extern "C" fn midad_rt_bad_split() -> ! {
    runtime_fail("`split`: expected (string, non-empty string)")
}

/// Split `s` on every occurrence of `sep`; returns a list the caller owns.
#[no_mangle]
pub extern "C" fn midad_rt_split(s: i64, sep: i64) -> i64 {
    let hay = unsafe { block_bytes(s) };
    let needle = unsafe { block_bytes(sep) };
    if needle.is_empty() {
        midad_rt_bad_split();
    }
    let mut parts = Vec::new();
    let mut start = 0usize;
    while let Some(i) = find_sub(hay, needle, start) {
        parts.push(alloc_block(&hay[start..i]));
        start = i + needle.len();
    }
    parts.push(alloc_block(&hay[start..]));
    list_from_owned(parts)
}

/// Join a list of strings with `sep`; returns a fresh string block.
#[no_mangle]
pub extern "C" fn midad_rt_join(l: i64, sep: i64) -> i64 {
    let sep_bytes = unsafe { block_bytes(sep) };
    let n = midad_rt_list_len(l);
    let mut total = 0usize;
    for i in 0..n {
        total += unsafe { block_bytes(list_read(l, i)) }.len();
        if i > 0 {
            total += sep_bytes.len();
        }
    }
    let mut buf = Vec::with_capacity(total);
    for i in 0..n {
        if i > 0 {
            buf.extend_from_slice(sep_bytes);
        }
        buf.extend_from_slice(unsafe { block_bytes(list_read(l, i)) });
    }
    alloc_block(&buf)
}

// --- strings the Cranelift backend needs in emitted code ---------------------
// Each one calls the same std method the interpreter calls, so the bytes match
// on every path; `four_paths.rs` pins the vectors.

/// 1 when `a` starts with the bytes of `b`, else 0.
#[no_mangle]
pub extern "C" fn midad_rt_starts_with(a: i64, b: i64) -> i64 {
    let hay = unsafe { block_bytes(a) };
    let pre = unsafe { block_bytes(b) };
    i64::from(hay.starts_with(pre))
}

/// 1 when `a` holds `b` as a byte substring, else 0. An empty `b` is present
/// in every string, which is what `str::contains` answers too.
#[no_mangle]
pub extern "C" fn midad_rt_contains(a: i64, b: i64) -> i64 {
    let hay = unsafe { block_bytes(a) };
    let needle = unsafe { block_bytes(b) };
    if needle.is_empty() {
        return 1;
    }
    i64::from(find_sub(hay, needle, 0).is_some())
}

/// `s.trim()`: leading and trailing whitespace removed, in a new block.
#[no_mangle]
pub extern "C" fn midad_rt_trim(s: i64) -> i64 {
    alloc_block(block_to_string(s).trim().as_bytes())
}

/// Unicode upper case, the mapping the interpreter's `to_uppercase` uses.
#[no_mangle]
pub extern "C" fn midad_rt_upper(s: i64) -> i64 {
    alloc_block(block_to_string(s).to_uppercase().as_bytes())
}

/// Unicode lower case, the mapping the interpreter's `to_lowercase` uses.
#[no_mangle]
pub extern "C" fn midad_rt_lower(s: i64) -> i64 {
    alloc_block(block_to_string(s).to_lowercase().as_bytes())
}

/// `crypto.sha256(s)`: the lowercase hex digest of the string's bytes, in a new
/// block. Same answer as the interpreter's `crypto.sha256`, which is the only
/// thing the paths are required to share.
#[no_mangle]
pub extern "C" fn midad_rt_sha256_hex(s: i64) -> i64 {
    let bytes = unsafe { block_bytes(s) };
    alloc_block(sha256::to_hex(&sha256::sha256(bytes)).as_bytes())
}

/// `crypto.hmac_sha256(key, msg)`: the lowercase hex HMAC-SHA-256, in a new
/// block. The interpreter's answer is the one every path has to print.
#[no_mangle]
pub extern "C" fn midad_rt_hmac_sha256_hex(key: i64, msg: i64) -> i64 {
    let k = unsafe { block_bytes(key) };
    let m = unsafe { block_bytes(msg) };
    alloc_block(sha256::to_hex(&sha256::hmac_sha256(k, m)).as_bytes())
}

#[no_mangle]
pub extern "C" fn midad_rt_bad_replace() -> ! {
    runtime_fail("`replace`: expected (string, non-empty string, string)")
}

/// `s.replace(from, to)`, with the interpreter's 64 MiB cap on the result.
#[no_mangle]
pub extern "C" fn midad_rt_replace(s: i64, from: i64, to: i64) -> i64 {
    let hay = block_to_string(s);
    let f = block_to_string(from);
    if f.is_empty() {
        midad_rt_bad_replace();
    }
    let t = block_to_string(to);
    if t.len() > f.len() && (hay.len() / f.len()).saturating_mul(t.len()) > 64 * 1024 * 1024 {
        runtime_fail("string would exceed the 64 MiB limit");
    }
    alloc_block(hay.replace(&f, &t).as_bytes())
}

#[no_mangle]
pub extern "C" fn midad_rt_bad_substr() -> ! {
    runtime_fail("`substr`: expected (string, non-negative int, non-negative int)")
}

/// `substr(s, start, count)` counted in characters, out-of-range clamped.
#[no_mangle]
pub extern "C" fn midad_rt_substr(s: i64, start: i64, count: i64) -> i64 {
    if start < 0 || count < 0 {
        midad_rt_bad_substr();
    }
    let text = block_to_string(s);
    let out: String = text
        .chars()
        .skip(start as usize)
        .take(count as usize)
        .collect();
    alloc_block(out.as_bytes())
}

/// `chars(s)`: one single-character string per character, owned by the list.
#[no_mangle]
pub extern "C" fn midad_rt_chars(s: i64) -> i64 {
    let text = block_to_string(s);
    let mut items = Vec::with_capacity(text.chars().count());
    for c in text.chars() {
        let mut buf = [0u8; 4];
        items.push(alloc_block(c.encode_utf8(&mut buf).as_bytes()));
    }
    list_from_owned(items)
}

/// Every key of a map, in order, as a list the caller owns.
#[no_mangle]
pub extern "C" fn midad_rt_map_keys(m: i64) -> i64 {
    let mut items = Vec::new();
    for k in map_sorted_keys(m) {
        midad_rt_str_incref(k);
        items.push(k);
    }
    list_from_owned(items)
}

/// Release a list of strings: elements first, then the block.
#[no_mangle]
pub extern "C" fn midad_rt_str_list_decref(p: i64) {
    let rc = refcount(p);
    if rc == -1 {
        return;
    }
    if rc > 1 {
        unsafe { std::ptr::write_unaligned(p as *mut i64, rc - 1) };
        return;
    }
    let n = midad_rt_list_len(p);
    for i in 0..n {
        midad_rt_str_decref(list_read(p, i));
    }
    let (_, cap) = unsafe { list_parts(p) };
    let total = LIST_HDR + 8 * cap as usize;
    drop(unsafe { Vec::from_raw_parts(p as *mut u8, total, total) });
}

/// Print a string-keyed map of numbers as `{"a":1}`.
#[no_mangle]
pub extern "C" fn midad_rt_print_map(p: i64) {
    // sorted by key, matching the interpreter's BTreeMap order
    let mut s = String::from("{");
    for (i, k) in map_sorted_keys(p).into_iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let key = String::from_utf8_lossy(&str_of(k)).replace('\\', "\\\\").replace('"', "\\\"");
        s.push('"');
        s.push_str(&key);
        s.push_str("\":");
        let v = map_find(p, k).map(|slot| map_slot(p, slot).1).unwrap_or(0);
        s.push_str(&v.to_string());
    }
    s.push('}');
    out(s.as_bytes());
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    //! Exercises the unsafe block layouts: every test either checks a value or
    //! leaves a block to be freed, so running these under Miri (or a sanitizer)
    //! checks the header arithmetic, the copy-on-write paths and the refcounts.
    use super::*;

    fn text(p: i64) -> String {
        String::from_utf8(str_of(p)).expect("utf8")
    }

    #[test]
    fn the_grant_decision_has_three_states() {
        // No grants at all: a target whose directory is not there and one that
        // exists are the same refusal, so the sentence they print cannot tell
        // a program whether a path it was not granted exists.
        set_fs_grants(&[], &[]);
        let missing = "midad-no-such-dir-grant/x.txt";
        assert_eq!(grant_decision(missing, true), Grant::Unresolvable);
        assert_eq!(grant_decision("Cargo.toml", true), Grant::Refused);
        assert_ne!(grant_decision(missing, true), grant_decision("Cargo.toml", true));
        // A granted name whose directory is not there is allowed: the write
        // would create it, and a failure is the OS's to report.
        set_fs_grants(&[], &[missing.to_string()]);
        assert_eq!(grant_decision(missing, true), Grant::Allowed);
        // A granted path that is there resolves to its slot.
        set_fs_grants(&[], &["Cargo.toml".to_string()]);
        assert_eq!(grant_decision("Cargo.toml", true), Grant::Allowed);
        // The read table is separate: a write grant does not open a read.
        assert_ne!(grant_decision("Cargo.toml", false), Grant::Allowed);
        set_fs_grants(&[], &[]);
    }

    #[test]
    fn strings_round_trip_and_free() {
        let a = midad_rt_int_to_str(42);
        assert_eq!(text(a), "42");
        let b = midad_rt_bool_to_str(1);
        assert_eq!(text(b), "true");
        let c = midad_rt_concat(a, b);
        assert_eq!(text(c), "42true");
        midad_rt_str_decref(a);
        midad_rt_str_decref(b);
        midad_rt_str_decref(c);
        let e = midad_rt_empty();
        assert_eq!(text(e), "");
    }

    #[test]
    fn list_grows_in_place_when_unique_and_copies_when_shared() {
        let mut l = midad_rt_list_new();
        for i in 0..5 {
            // push borrows its input and returns an owned list, so the old
            // reference has to be released here
            let old = l;
            l = midad_rt_list_push(l, i);
            midad_rt_str_decref(old);
        }
        assert_eq!(midad_rt_list_len(l), 5);
        assert_eq!(midad_rt_list_at(l, 4), 4);
        // shared: the push must not touch the original
        midad_rt_str_incref(l);
        let copy = midad_rt_list_push(l, 99);
        assert_eq!(midad_rt_list_len(l), 5);
        assert_eq!(midad_rt_list_len(copy), 6);
        let old_copy = copy;
        let set = midad_rt_list_set(copy, 0, 7);
        midad_rt_str_decref(old_copy);
        assert_eq!(midad_rt_list_at(set, 0), 7);
        // l still holds the extra reference taken for the sharing check
        midad_rt_str_decref(l);
        midad_rt_str_decref(l);
        midad_rt_str_decref(set);
    }

    #[test]
    fn map_put_get_has_and_keys() {
        let mut m = midad_rt_map_new();
        let k = midad_rt_int_to_str(1);
        let old = m;
        m = midad_rt_map_put(m, k, 10);
        midad_rt_map_decref(old);
        assert_eq!(midad_rt_map_len(m), 1);
        assert_eq!(midad_rt_map_has(m, k), 1);
        assert_eq!(midad_rt_map_get(m, k), 10);
        assert_eq!(text(midad_rt_map_key_at(m, 0)), "1");
        assert_eq!(midad_rt_map_val_at(m, 0), 10);
        let missing = midad_rt_int_to_str(2);
        assert_eq!(midad_rt_map_has(m, missing), 0);
        midad_rt_str_decref(missing);
        midad_rt_str_decref(k);
        midad_rt_map_decref(m);
    }

    #[test]
    fn options_and_results_round_trip() {
        let some = midad_rt_box_i64(7);
        assert_eq!(midad_rt_opt_is_some(some), 1);
        assert_eq!(midad_rt_box_value(some), 7);
        assert_eq!(midad_rt_opt_unwrap_or_i64(some, 0), 7);
        let none = midad_rt_opt_none();
        assert_eq!(midad_rt_opt_is_some(none), 0);
        assert_eq!(midad_rt_opt_unwrap_or_i64(none, 3), 3);
        midad_rt_str_decref(some);

        let ok = midad_rt_res_ok_i64(11);
        assert_eq!(midad_rt_res_is_err(ok), 0);
        assert_eq!(midad_rt_res_payload(ok), 11);
        midad_rt_res_decref(ok);
        let msg = midad_rt_int_to_str(5);
        let err = midad_rt_res_err(msg);
        assert_eq!(midad_rt_res_is_err(err), 1);
        assert_eq!(text(midad_rt_res_payload(err)), "5");
        midad_rt_res_decref(err);
    }

    #[test]
    fn printing_reads_only_its_own_block() {
        let s = midad_rt_int_to_str(123);
        midad_rt_print_i64(1);
        midad_rt_print_f64(1.5);
        midad_rt_print_bool(1);
        midad_rt_print_bool(0);
        midad_rt_print_str(s);
        let mut l = midad_rt_list_new();
        let old = l;
        l = midad_rt_list_push(l, 1);
        midad_rt_str_decref(old);
        let old = l;
        l = midad_rt_list_push(l, 2);
        midad_rt_str_decref(old);
        midad_rt_print_list(l);
        let mut m = midad_rt_map_new();
        let k = midad_rt_int_to_str(9);
        let old = m;
        m = midad_rt_map_put(m, k, 3);
        midad_rt_map_decref(old);
        midad_rt_print_map(m);
        midad_rt_str_decref(k);
        midad_rt_str_decref(s);
        midad_rt_str_decref(l);
        midad_rt_map_decref(m);
    }
}
