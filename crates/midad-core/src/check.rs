//! Static analysis: name resolution, gradual type checking, capability checking.
//! `any` is compatible with every type; the runtime checks it dynamically.
use crate::ast::*;
use crate::diag::Diagnostic;
use std::collections::HashMap;

struct Sig {
    params: Vec<Type>,
    ret: Type,
}

struct Ctx<'p, 'a> {
    prog: &'p Program<'a>,
    fns: HashMap<&'a str, Sig>,
    globals: HashMap<&'a str, Type>,
    diags: Vec<Diagnostic>,
    cur_ret: Type,
    /// True while the expression being checked is a statement of its own, where
    /// a void result is the whole point (`push(xs, 1);`). False everywhere a
    /// value is required, where the mutating builtins are refused (E0260).
    stmt_pos: bool,
    /// How many `while` loops enclose the statement being checked. `break` and
    /// `continue` are only legal when this is above zero.
    loop_depth: usize,
}

use Type::*;
const ALL: &[Type] = &[Int, Float, Str, Bool, List, Map, Opt, Res, Any];

/// (parameter type sets, return type). `None` if `name` is not a builtin.
/// Every name `builtin` answers for, so a tool can list them.
///
/// The match in `builtin` is the authority for what a name means; this list is
/// the authority for what exists. `tests/builtins.rs` reads the match out of the
/// source and fails if the two disagree in either direction, because a spec that
/// silently omits `fs.read` teaches a model that `fs.read` is not a function.
pub const BUILTIN_NAMES: &[&str] = &[
    "len", "read_file", "write_file", "upload", "http_get", "http_post", "json_get", "html", "str", "int", "int.parse", "float.parse",
    "int_or", "float_or", "float", "float.fixed", "abs", "min", "max", "round", "floor", "ceil", "print", "push", "at", "idiv", "set_at", "remove_at", "get", "has", "put",
    "del", "keys", "Some", "Ok", "Err", "is_some", "is_none", "unwrap_or", "is_ok", "is_err", "json.parse",
    "json.at", "json.stringify", "respond", "respond_html", "eval_source", "split", "trim", "contains", "is_null",
    "type_of", "chars", "join", "upper", "lower", "replace", "substr", "sort", "starts_with", "ends_with", "lines", "url_encode", "url_decode", "at_or", "sort_by", "db.open",
    "db.close", "db.query", "db.exec", "db.begin", "db.commit", "db.rollback", "crypto.sha256",
    "crypto.hmac_sha256", "crypto.pbkdf2_sha256", "hex.encode", "hex.decode", "random.hex", "time.now", "time.iso",
    "time.date", "time.parse", "time.add_days", "time.zone", "time.parse_zone", "fs.read", "fs.write", "env.get",
];

/// One builtin that changes a collection its caller already holds.
pub struct InPlace {
    pub name: &'static str,
    /// The kind it changes: a list, or (never, today) a map.
    pub list: bool,
    /// True when the call answers nothing at all, so using its result is a
    /// compile error (E0260) and the only form it has is a statement.
    pub only_statement: bool,
}

/// The builtins that change their first argument in place, and the two
/// questions every path asks about them: may a call take the in-place path
/// (the interpreter's fast path and the VM compiler both branch on it), and is
/// the result a value at all (the checker's E0260 rule, and the note
/// `midad spec` prints).
///
/// One table, because four copies of this name list is what made `sort_by`
/// answer "unknown function" in statement position while `midad spec` listed
/// it: the runtime's in-place path did not know the name, so the call fell
/// through to the dispatcher for calls it does not cover. A new name belongs
/// here and nowhere else; `tests/statement_builtins.rs` fails if a name in this
/// table is not accepted as a bare statement call or is missing from
/// `midad spec`.
///
/// `put` and `del` are not here: since 2026-12-08 a map value is copied on put
/// and on del, so the map you pass is left alone and the answer is a new map.
pub const IN_PLACE: &[InPlace] = &[
    InPlace { name: "push", list: true, only_statement: true },
    InPlace { name: "set_at", list: true, only_statement: true },
    InPlace { name: "remove_at", list: true, only_statement: false },
    InPlace { name: "sort", list: true, only_statement: true },
    InPlace { name: "sort_by", list: true, only_statement: true },
];

/// The table entry for `name`, when the call changes its first argument.
pub fn in_place(name: &str) -> Option<&'static InPlace> {
    IN_PLACE.iter().find(|e| e.name == name)
}

/// Whether a call changes its first argument in place.
pub fn mutates(name: &str) -> bool {
    in_place(name).is_some()
}

/// The ones whose result is not a value at all.
pub fn mutates_only(name: &str) -> bool {
    in_place(name).is_some_and(|e| e.only_statement)
}

/// Which collection an in-place call edits: `Some(true)` a list, `Some(false)`
/// a map, `None` when the call is not one of them.
pub fn in_place_kind(name: &str) -> Option<bool> {
    in_place(name).map(|e| e.list)
}

pub fn builtin(name: &str) -> Option<(Vec<&'static [Type]>, Type)> {
    Some(match name {
        "len" => (vec![&[List, Str, Map]], Int),
        "read_file" => (vec![&[Str]], Opt),
        "write_file" => (vec![&[Str], &[Str]], Res),
        // The part is a number: a handle the server issued for this request,
        // because a file part's bytes cannot be a string.
        "upload" => (vec![&[Int], &[Str]], Bool),
        "http_get" => (vec![&[Str]], Opt),
        "http_post" => (vec![&[Str], &[Str], &[Str]], Opt),
        "json_get" => (vec![&[Str], &[Str]], Opt),
        "html" => (vec![&[Str]], Str),
        "str" => (vec![ALL], Str),
        "int" => (vec![&[Int, Float, Str]], Int),
        "int.parse" => (vec![&[Str]], Opt),
        "float.parse" => (vec![&[Str]], Opt),
        "int_or" => (vec![&[Str], &[Int]], Int),
        "float_or" => (vec![&[Str], &[Float, Int]], Float),
        "float" => (vec![&[Int, Float, Str]], Float),
        "float.fixed" => (vec![&[Int, Float], &[Int]], Str),
        // `abs` keeps the type it was given. `min` and `max` answer the type
        // they were given too, so the table says `any`: a signature carries one
        // return type, and the two halves (int, int) and (float, float) do not
        // fit in it. Mixing the two is refused by every backend rather than
        // widened, because the language has no implicit numeric conversion
        // (`1 == 1.0` is an error as well).
        "abs" => (vec![&[Int, Float]], Any),
        "min" | "max" => (vec![&[Int, Float], &[Int, Float]], Any),
        // The three rounding calls answer a whole number, so a page count is an
        // int without a second conversion. `int()` truncates; these round.
        "round" | "floor" | "ceil" => (vec![&[Int, Float]], Int),
        "print" => (vec![ALL], Void),
        "push" => (vec![&[List], ALL], Void),
        "at" => (vec![&[List], &[Int]], Any),
        // The escape hatch for `at`, which stops the program on an index outside
        // the list: the default comes back instead.
        "at_or" => (vec![&[List], &[Int], ALL], Any),
        "idiv" => (vec![&[Int], &[Int]], Int),
        "set_at" => (vec![&[List], &[Int], ALL], Void),
        "remove_at" => (vec![&[List], &[Int]], Any),
        "get" => (vec![&[Map], &[Str]], Any),
        "has" => (vec![&[Map], &[Str]], Bool),
        "put" => (vec![&[Map], &[Str], ALL], Map),
        "del" => (vec![&[Map], &[Str]], Map),
        "keys" => (vec![&[Map]], List),
        "Some" => (vec![ALL], Opt),
        "Ok" => (vec![ALL], Res),
        "Err" => (vec![ALL], Res),
        "is_some" => (vec![&[Opt]], Bool),
        "is_none" => (vec![&[Opt]], Bool),
        "unwrap_or" => (vec![&[Opt, Res], ALL], Any),
        "is_ok" => (vec![&[Res]], Bool),
        "is_err" => (vec![&[Res]], Bool),
        "json.parse" => (vec![&[Str]], Any),
        "json.at" => (vec![ALL, &[Str]], Any),
        "json.stringify" => (vec![ALL], Str),
        // `respond(status, body)` and `respond(status, body, headers)` are the
        // same builtin; the third slot is optional and the arity check below
        // accepts the short form. The table carries the full signature because
        // `midad spec` prints it, and a signature the checker does not know is
        // a signature a reader cannot rely on.
        "respond" => (vec![&[Int], ALL, ALL], Map),
        "respond_html" => (vec![&[Int], &[Str]], Map),
        "eval_source" => (vec![&[Str]], Map),
        "split" => (vec![&[Str], &[Str]], List),
        "trim" => (vec![&[Str]], Str),
        "contains" => (vec![&[Str, List], ALL], Bool),
        "is_null" => (vec![ALL], Bool),
        "type_of" => (vec![ALL], Str),
        "chars" => (vec![&[Str]], List),
        "join" => (vec![&[List], &[Str]], Str),
        "upper" | "lower" => (vec![&[Str]], Str),
        "replace" => (vec![&[Str], &[Str], &[Str]], Str),
        "substr" => (vec![&[Str], &[Int], &[Int]], Str),
        "sort" => (vec![&[List]], Void),
        // Sorts in place by a named field on each map, because the language has no
        // closures to pass a key. Refused when a field is missing or the values are
        // not one comparable type.
        "sort_by" => (vec![&[List], &[Str]], Void),
        "starts_with" => (vec![&[Str], &[Str]], Bool),
        "ends_with" => (vec![&[Str], &[Str]], Bool),
        // Percent-encoding for a query string or a path segment: the unreserved
        // set passes through and every other byte becomes %XX, uppercase. The
        // decoder is its inverse and reads `+` as a space, which is what a
        // query string means by it.
        "url_encode" => (vec![&[Str]], Str),
        "url_decode" => (vec![&[Str]], Str),
        // The other half of `split`: a file read as text, one line per element,
        // with the `\r` of a CRLF file already off and no empty last line for a
        // file that ends in a newline.
        "lines" => (vec![&[Str]], List),
        "db.open" => (vec![&[Str]], Int),
        "db.close" => (vec![&[Int]], Any),
        "db.query" => (vec![&[Int], &[Str], &[List]], List),
        "db.exec" => (vec![&[Int], &[Str], &[List]], Int),
        "db.begin" | "db.commit" | "db.rollback" => (vec![&[Int]], Any),
        "crypto.sha256" => (vec![&[Str]], Str),
        "crypto.hmac_sha256" => (vec![&[Str], &[Str]], Str),
        "crypto.pbkdf2_sha256" => (vec![&[Str], &[Str], &[Int], &[Int]], Str),
        "hex.encode" => (vec![&[Str]], Str),
        "hex.decode" => (vec![&[Str]], Opt),
        "random.hex" => (vec![&[Int]], Str),
        "time.now" => (vec![], Int),
        // `time.iso(ms)` and `time.iso(ms, "+02:00")` are the same builtin; the
        // offset is optional and the arity check below accepts the short form.
        // The table carries the full signature because `midad spec` prints it,
        // and a reader of the spec should see that an offset can be named.
        "time.iso" => (vec![&[Int], &[Str]], Str),
        "time.date" => (vec![&[Int], &[Str]], Str),
        "time.parse" => (vec![&[Str]], Opt),
        "time.add_days" => (vec![&[Int], &[Int]], Int),
        // A zone name, resolved against the machine's database at run time:
        // the checker cannot know which zones a machine has, so a name that is
        // not there is a runtime refusal that names it.
        "time.zone" => (vec![&[Int], &[Str]], Str),
        "time.parse_zone" => (vec![&[Str], &[Str]], Opt),
        "fs.read" => (vec![&[Str]], Str),
        "fs.write" => (vec![&[Str], &[Str]], Res),
        "env.get" => (vec![&[Str]], Str),
        _ => return None,
    })
}

/// The argument that names the target a permission covers.
///
/// Every builtin that needs a grant names its target first except `upload`,
/// which names the part's handle first and the path second. The check itself is
/// one function for all of them; this is only where to look, and it lives in one
/// place so a second builtin with an unusual shape has one line to change rather
/// than a second copy of the check.
fn target_index(name: &str) -> usize {
    if name == "upload" {
        1
    } else {
        0
    }
}

fn capability(name: &str) -> Option<&'static str> {    Some(match name {
        "fs.read" | "read_file" => "fs_read",
        "fs.write" | "write_file" | "upload" => "fs_write",
        "env.get" => "env",
        "db.open" => "db",
        "http_get" => "net",
        "http_post" => "net",
        _ => return None,
    })
}

/// `net` grants name a scheme and host (`https://example.com`) and cover every
/// path under it; the full URL and `"*"` also match. File grants stay exact.
pub fn net_ok(list: &[String], url: &str) -> bool {
    if list.iter().any(|p| p == "*" || p == url) {
        return true;
    }
    // A grant that ends in `/` carries a path, so it is a prefix: every URL
    // built under it is covered. The checker already promises that to a
    // computed target (`"http://h:1/" + path`), and the runtime checks the URL
    // it actually requests through this same function, so the promise has to
    // hold here too (#54). A grant without the trailing `/` is an origin and is
    // matched exactly below, because a text prefix would also cover a longer
    // host that merely starts with the same letters.
    if list.iter().any(|p| p.ends_with('/') && url.starts_with(p.as_str())) {
        return true;
    }
    let base = match url.split_once("://") {
        Some((scheme, rest)) => {
            let host = rest.split(['/', '?', '#']).next().unwrap_or("");
            format!("{scheme}://{host}")
        }
        None => return false,
    };
    list.contains(&base)
}

pub fn perm_ok(cap: &str, list: &[String], target: &str, dir: &std::path::Path) -> bool {
    if cap == "net" {
        return net_ok(list, target);
    }
    if cap == "fs_read" || cap == "fs_write" {
        return fs_ok_lexical(list, target, dir);
    }
    // A `db` grant names a database file, so it is decided on real paths the
    // same way a file grant is: `./data/app.db` and `data/app.db` are one file,
    // and a symlink standing at the granted name is not the file it points at.
    if cap == "db" {
        return fs_ok_runtime(list, target, dir);
    }
    has_perm(list, target)
}

/// The leftmost literal of a `+` chain: what a computed URL is built on.
fn literal_prefix_of<'a>(e: &'a Expr<'a>) -> Option<&'a str> {
    match &e.kind {
        ExprKind::Str(s) => Some(s.as_str()),
        ExprKind::Binary(BinOp::Add, l, _) => literal_prefix_of(l),
        _ => None,
    }
}

/// Whether a URL's literal prefix ends after its authority, so nothing a suffix
/// adds can change the host. `"http://h:1" + "@evil.test"` parses as userinfo
/// and a host of `evil.test`, and a native build has no net check at run time
/// to catch that, so the prefix has to carry the `/`.
fn authority_closed(u: &str) -> bool {
    u.split_once("://").is_some_and(|(_, rest)| rest.contains('/'))
}

/// A file grant that ends in `/` or `/**` names a directory: every path under it
/// is allowed, nothing outside it.
pub fn is_dir_grant(grant: &str) -> bool {
    grant.ends_with('/') || grant.ends_with("/**")
}

fn dir_of_grant(grant: &str) -> &str {
    let g = grant.strip_suffix("/**").unwrap_or(grant);
    if g.is_empty() { "/" } else { g }
}

/// Path components with `.` dropped; `None` when a `..` appears (a target that
/// climbs is never matched by text, the runtime decides with real paths).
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

/// The text-level check the checker applies to a literal path: an exact grant,
/// `*`, or a directory grant the path sits under. It never allows a path with a
/// `..` through a directory grant. The runtime repeats the decision on the real,
/// canonical paths, so symlinks cannot widen it.
/// A path as the program means it: an absolute path stands as written, and a
/// relative one resolves against the directory of the `.md` file, so a program
/// means the same files wherever the process was started. An empty directory (a
/// program that did not come from a file, such as a string source in a test)
/// means the working directory, which is what those sources always used.
pub fn anchored(dir: &std::path::Path, p: &str) -> std::path::PathBuf {
    let path = std::path::Path::new(p);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    let base = if dir.as_os_str().is_empty() { std::path::Path::new(".") } else { dir };
    base.join(path)
}

/// The directory a path names that is not there, as the program wrote it, or
/// `None` when the parent directory exists. A target the grant refuses *and*
/// whose parent is missing is a missing directory rather than a missing
/// permission: the runtime check resolves the part of the path that exists, so
/// a path that is not there yet cannot resolve, and the refusal it produces
/// would send the reader looking for a grant that is already in the
/// frontmatter. The message keeps the path as written so every path says the
/// same thing.
pub fn missing_parent(list: &[String], target: &str, dir: &std::path::Path) -> Option<String> {
    let raw = std::path::Path::new(target).parent()?;
    if raw.as_os_str().is_empty() {
        return None;
    }
    // Only a path the grant covers by text can be a missing directory. A path
    // outside the grant is a permission refusal whatever its directory looks
    // like, and saying otherwise would both mislead the reader and tell them
    // whether a directory they were never granted exists.
    if !fs_ok_lexical(list, target, dir) {
        return None;
    }
    let parent = anchored(dir, target);
    if parent.parent().map(|p| p.exists()).unwrap_or(true) {
        return None;
    }
    Some(raw.to_string_lossy().into_owned())
}

/// Every grant and the target as the program means them, then the text-level
/// check. A relative grant is anchored exactly like a relative target, which is
/// what makes the pair mean one directory instead of whichever one the process
/// happened to start in.
pub fn fs_ok_lexical(list: &[String], target: &str, dir: &std::path::Path) -> bool {
    let target = anchored(dir, target).to_string_lossy().into_owned();
    let list: Vec<String> = list
        .iter()
        .map(|g| if g == "*" { g.clone() } else { anchored(dir, g).to_string_lossy().into_owned() })
        .collect();
    fs_ok_lexical_inner(&list, &target)
}

fn fs_ok_lexical_inner(list: &[String], target: &str) -> bool {
    if has_perm(list, target) {
        return true;
    }
    if target.contains('\0') {
        return false;
    }
    let Some(t) = plain_components(target) else { return false };
    list.iter().filter(|g| is_dir_grant(g)).any(|g| {
        let dir = dir_of_grant(g);
        if dir.starts_with('/') != target.starts_with('/') {
            return false;
        }
        match plain_components(dir) {
            Some(d) => t.len() > d.len() && t[..d.len()] == d[..],
            None => false,
        }
    })
}

/// The decision the runtime makes before touching a file. A `*` grant covers
/// everything. Every other grant is compared on canonical paths: the target is
/// resolved (for a write that does not exist yet, its parent is resolved and
/// the name appended), and the grant must name that same file as a slot, which
/// is its parent resolved and its own name kept. A symlink at the granted path
/// therefore refuses instead of reading what it points at, while a grant under
/// a symlinked directory still works because the parent is resolved on both
/// sides. A target that cannot be resolved is refused.
pub fn fs_ok_runtime(list: &[String], target: &str, dir: &std::path::Path) -> bool {
    if list.iter().any(|g| g == "*") {
        return true;
    }
    let target = anchored(dir, target).to_string_lossy().into_owned();
    let list: Vec<String> = list
        .iter()
        .map(|g| if g == "*" { g.clone() } else { anchored(dir, g).to_string_lossy().into_owned() })
        .collect();
    fs_ok_runtime_inner(&list, &target)
}

fn fs_ok_runtime_inner(list: &[String], target: &str) -> bool {
    if list.iter().any(|g| g == "*") {
        return true;
    }
    if target.contains('\0') {
        return false;
    }
    let resolved = resolve_for_grant(target);
    if resolved.as_ref().is_some_and(|p| p.file_name().is_some_and(|n| n == "..")) {
        return false;
    }
    list.iter().any(|g| {
        if is_dir_grant(g) {
            // The granted directory is a slot too. Resolving both sides is what
            // makes a grant under a symlinked *parent* work, but it also let a
            // symlink standing at the granted directory name rewrite the grant
            // to cover whatever tree it points at, so that one is refused.
            let dir = dir_of_grant(g);
            // The trailing `/` is what makes a grant a directory grant; it also
            // makes `symlink_metadata` follow the link, so it is dropped here.
            let slot = dir.trim_end_matches('/');
            let slot = if slot.is_empty() { "/" } else { slot };
            let link = std::fs::symlink_metadata(slot)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false);
            if link {
                return false;
            }
            // The target's final component is a slot too. When the target does
            // not exist yet, `resolve_for_grant` keeps the name it was given, so
            // a symlink standing there stays textually inside the grant while
            // the open lands wherever the link points. A dangling link is the
            // shape that reached this far, so the name is refused the same way a
            // symlink at an exact grant is.
            let target_link = std::fs::symlink_metadata(target)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false);
            if target_link {
                return false;
            }
            match (resolved.as_ref(), std::fs::canonicalize(dir)) {
                (Some(r), Ok(d)) => r.starts_with(&d) && r != &d,
                _ => false,
            }
        } else {
            match (resolved.as_ref(), grant_slot(g)) {
                (Some(r), Some(slot)) => {
                    // A symlink standing at the granted name is refused even when
                    // its target does not exist yet: resolving the target then
                    // fails, and the fallback would otherwise compare the link
                    // against itself and let the call create the file it points
                    // at, which the grant never named.
                    let link = std::fs::symlink_metadata(&slot)
                        .map(|m| m.file_type().is_symlink())
                        .unwrap_or(false);
                    !link && slot == *r
                }
                // Neither side resolves, so there is no file there to read or
                // write: the text the checker already compared is all there is,
                // and a read of a missing granted file answers None.
                _ => match (plain_components(g), plain_components(target)) {
                    (Some(a), Some(b)) => a == b,
                    _ => false,
                },
            }
        }
    })
}

/// The canonical form of a path: symlinks followed, and for a path that does
/// not exist yet the parent resolved with the name appended.
fn resolve_for_grant(target: &str) -> Option<std::path::PathBuf> {
    let path = std::path::Path::new(target);
    if let Ok(p) = std::fs::canonicalize(path) {
        return Some(p);
    }
    let (parent, name) = (path.parent()?, path.file_name()?);
    let parent = if parent.as_os_str().is_empty() { std::path::Path::new(".") } else { parent };
    Some(std::fs::canonicalize(parent).ok()?.join(name))
}

/// The path a grant names, as a slot: the parent resolved, the last component
/// kept as written, so a symlink standing at that name is not followed.
fn grant_slot(grant: &str) -> Option<std::path::PathBuf> {
    let path = std::path::Path::new(grant);
    let name = path.file_name()?;
    let parent = path.parent()?;
    let parent = if parent.as_os_str().is_empty() { std::path::Path::new(".") } else { parent };
    Some(std::fs::canonicalize(parent).ok()?.join(name))
}

/// A list or a map, typed or bare. Two collections are not compared by value,
/// so this is what the operator rules ask about.
fn is_collection(t: &Type) -> bool {
    matches!(t, List | ListOf(_) | Map | MapOf(_, _))
}

fn compat(want: Type, got: Type) -> bool {
    if want == got || want == Any || got == Any {
        return true;
    }
    match (want, got) {
        // A bare `list` is `list<any>`, so it accepts a typed one and a typed
        // one accepts it: the element type is only enforced where a value is
        // read out or put in. Two different element types are a real mismatch.
        (List, ListOf(_)) | (ListOf(_), List) | (Map, MapOf(_, _)) | (MapOf(_, _), Map) => true,
        (ListOf(a), ListOf(b)) => compat(*a, *b),
        (MapOf(ak, av), MapOf(bk, bv)) => compat(*ak, *bk) && compat(*av, *bv),
        _ => false,
    }
}

/// The types an `extern "C"` signature can carry: a 64-bit integer, a double,
/// and a boolean as an int 0/1. Anything else has no conversion yet.
fn crosses(t: Type) -> bool {
    matches!(t, Type::Int | Type::Float | Type::Bool)
}

/// A name without its module prefix: `store__add` reads as `add` in a message
/// about the name itself, because the module is not what is being criticized.
fn unmodule(n: &str) -> &str {
    match n.rsplit_once("__") {
        Some((_, rest)) if !rest.is_empty() => rest,
        _ => n,
    }
}

/// If `full` is `module__short`, the module. Used to point at the qualified
/// spelling when a plain name does not resolve.
fn module_of<'s>(full: &'s str, short: &str) -> Option<&'s str> {
    full.strip_suffix(short)?.strip_suffix("__").filter(|m| !m.is_empty())
}

pub fn check<'a>(prog: &Program<'a>) -> Vec<Diagnostic> {
    let mut cx = Ctx { prog, fns: HashMap::new(), globals: HashMap::new(), diags: vec![], cur_ret: Void, stmt_pos: false, loop_depth: 0 };
    let perms = &prog.front.permissions;

    for n in &prog.natives {
        // A `native:` block names a library to open; an `extern "C" fn` names a
        // symbol the build links in. Both are the `ffi` grant, keyed by whatever
        // the declaration named.
        let key = if n.lib.is_empty() { n.symbol } else { n.lib };
        if !has_perm(&perms.ffi, key) {
            let what = if n.lib.is_empty() { "linked symbol" } else { "native library" };
            cx.diags.push(
                Diagnostic::new("E0301", format!("{what} `{key}` requires the `ffi` permission"), n.span.start, n.span.len)
                    .help(format!("add `ffi: [\"{key}\"]` under `permissions:` in the frontmatter")),
            );
        }
        // What crosses: a 64-bit number, a double, and a boolean as an int 0/1.
        // A string has no conversion yet (a midad string is a reference-counted
        // object, not a `char *`), and a list or map has no C shape at all, so a
        // signature naming one is refused here rather than passed as a pointer
        // that would be wrong.
        if n.lib.is_empty() {
            for (i, t) in n.params.iter().enumerate() {
                if !crosses(t.clone()) {
                    cx.diags.push(
                        Diagnostic::new(
                            "E0306",
                            format!("argument {} of `{}` is a `{}`, and a `{}` cannot cross into C", i + 1, n.name, t.name(), t.name()),
                            n.span.start,
                            n.span.len,
                        )
                        .help("an `extern \"C\"` signature takes `number`, `float` and `boolean`: a string has no C conversion yet"),
                    );
                }
            }
            if n.ret != Type::Void && !crosses(n.ret.clone()) {
                cx.diags.push(
                    Diagnostic::new(
                        "E0306",
                        format!("`{}` returns a `{}`, and a `{}` cannot cross back from C", n.name, n.ret.name(), n.ret.name()),
                        n.span.start,
                        n.span.len,
                    )
                    .help("an `extern \"C\"` signature takes `number`, `float` and `boolean`: a string has no C conversion yet"),
                );
            }
        }
        cx.define(n.name, Sig { params: n.params.clone(), ret: n.ret.clone() }, n.span);
    }
    for i in &prog.intents {
        if !perms.ai {
            cx.diags.push(
                Diagnostic::new("E0302", format!("ai:intent `{}` requires `ai: true` in permissions", i.name), i.span.start, i.span.len)
                    .help("add `ai: true` under `permissions:` in the frontmatter"),
            );
        }
        cx.define(i.name, Sig { params: i.params.iter().map(|p| p.1.clone()).collect(), ret: i.output.clone() }, i.span);
    }
    for f in &prog.functions {
        cx.define(f.name, Sig { params: f.params.iter().map(|p| p.1.clone()).collect(), ret: f.ret.clone() }, f.span);
        // A warning, not an error: `myFunc` runs, it just reads badly next to
        // every other name in a midad program. An imported function is judged
        // on the name its author wrote, not on `module__name`.
        let shown = unmodule(f.name);
        if f.with.is_empty() && first_upper(shown).is_some() {
            cx.diags.push(
                Diagnostic::warn("W005", format!("function `{shown}` is not snake_case"), f.span.start, f.span.len)
                    .help(format!("write `{}`", snake(shown))),
            );
        }
    }
    for s in &prog.states {
        let shown = unmodule(s.name);
        if first_upper(shown).is_some() {
            cx.diags.push(
                Diagnostic::warn("W006", format!("state `{shown}` is not snake_case"), s.span.start, s.span.len)
                    .help(format!("write `{}`", snake(shown))),
            );
        }
        if cx.globals.insert(s.name, s.ty.clone()).is_some() {
            cx.diags.push(Diagnostic::new("E0201", format!("state `{}` is declared twice", s.name), s.span.start, s.span.len));
        }
    }
    for s in &prog.states {
        let mut scope = vec![HashMap::new()];
        if let Some(t) = cx.expr(&s.init, &mut scope) {
            if !compat(s.ty.clone(), t.clone()) {
                cx.mismatch(s.ty.clone(), t, &s.init);
            }
        }
        if !is_const(&s.init) {
            cx.diags.push(Diagnostic::new("E0202", "state initializers must be constant literals", s.init.span.start, s.init.span.len));
        }
    }
    for f in &prog.functions {
        let mut scope = vec![f.params.iter().map(|(n, t)| (*n, (t.clone(), true))).collect::<HashMap<_, _>>()];
        let before = cx.diags.len();
        cx.stmts(&f.body, &mut scope, f.ret.clone());
        if f.ret != Void && !always_returns(&f.body) {
            cx.diags.push(Diagnostic::new("E0210", format!("function `{}` returns {} but not every path returns a value", f.name, f.ret.name()), f.span.start, f.span.len));
        }
        // A copy made for `fn` arguments is checked as ordinary code, so say
        // which arguments this report is about.
        if !f.with.is_empty() {
            let who = f.with.iter().map(|(p, g)| format!("`{p}` = `{}`", unmodule(g))).collect::<Vec<_>>().join(", ");
            for d in cx.diags.iter_mut().skip(before) {
                let note = format!("this is the copy of the function made for {who}");
                d.help = Some(match d.help.take() {
                    Some(h) => format!("{h}\n{note}"),
                    None => note,
                });
            }
        }
    }
    for i in &prog.intents {
        if let Some(fb) = &i.fallback {
            let mut scope = vec![i.params.iter().map(|(n, t)| (*n, (t.clone(), true))).collect::<HashMap<_, _>>()];
            if let Some(t) = cx.expr(fb, &mut scope) {
                if !compat(i.output.clone(), t.clone()) {
                    cx.mismatch(i.output.clone(), t, fb);
                }
            }
        }
    }
    let mut scope = vec![HashMap::new()];
    cx.stmts(&prog.exec, &mut scope, Void);

    // `before` blocks run on every matched request, in the same scope the route
    // body then runs in, so checking them in one shared scope is what makes
    // their declarations the route's starting scope: that is per-request state.
    let mut before_scope: Scope = vec![HashMap::from([("req", (Map, true))])];
    for b in &prog.before {
        cx.stmts(&b.body, &mut before_scope, Map);
    }
    if let Some(b) = prog.before.first() {
        if prog.routes.is_empty() {
            cx.diags.push(
                Diagnostic::new("E0255", "a `before` block runs before a route, and this program has no routes", b.span.start, b.span.len)
                    .help("add a `route:` block, or move this code into `exec`"),
            );
        }
    }
    let mut seen_routes: Vec<(&str, &str)> = vec![];
    for r in &prog.routes {
        if seen_routes.contains(&(r.method, r.path)) {
            cx.diags.push(Diagnostic::new("E0204", format!("route {} {} is defined twice", r.method, r.path), r.span.start, r.span.len));
        }
        seen_routes.push((r.method, r.path));
        // The middleware's declarations are in scope, and a fresh level lets a
        // route shadow one of those names without a duplicate-declaration error.
        if let Some(h) = r.handler {
            // A handler is a function the entry file mounts: one request in,
            // one response out, so a library can offer a route without
            // deciding that it is served.
            if !r.body.is_empty() {
                cx.diags.push(
                    Diagnostic::new("E0173", format!("route {} {} names handler `{}` and also has statements", r.method, r.path, unmodule(h)), r.span.start, r.span.len)
                        .help("keep one: either the handler name in the fence, or the statements in the body"),
                );
            }
            match cx.fns.get(h) {
                None => cx.diags.push(
                    Diagnostic::new("E0256", format!("route handler `{}` is not a function in this program", unmodule(h)), r.span.start, r.span.len)
                        .help("a handler must be declared in a `fn` block and imported if it lives in a library"),
                ),
                Some(sig) => {
                    if sig.params.as_slice() != [Map] || sig.ret != Map {
                        cx.diags.push(
                            Diagnostic::new("E0257", format!("route handler `{}` must take one map and return a map", unmodule(h)), r.span.start, r.span.len)
                                .help("write `function it(req: map): map { ... return respond(status, body); }`"),
                        );
                    }
                }
            }
            continue;
        }
        let mut scope = before_scope.clone();
        scope.push(HashMap::new());
        cx.stmts(&r.body, &mut scope, Map);
        if !always_returns(&r.body) {
            cx.diags.push(Diagnostic::new("E0210", format!("route {} {} must return a response (use `return respond(status, body)`)", r.method, r.path), r.span.start, r.span.len));
        }
    }
    let mut seen_cmds: Vec<&str> = vec![];
    for c in &prog.commands {
        if seen_cmds.contains(&c.name) {
            cx.diags.push(Diagnostic::new("E0204", format!("command `{}` is defined twice", c.name), c.span.start, c.span.len));
        }
        seen_cmds.push(c.name);
        let mut scope = vec![HashMap::from([("args", (List, true))])];
        cx.stmts(&c.body, &mut scope, Void);
    }
    if let Some(r) = prog.routes.first() {
        if perms.listen.is_empty() {
            cx.diags.push(
                Diagnostic::new("E0303", "routes require the `listen` permission", r.span.start, r.span.len)
                    .help("add `listen: [\"127.0.0.1:8080\"]` under `permissions:` in the frontmatter"),
            );
        }
    }
    if let Some(p) = &prog.front.persist {
        if !has_grant(&perms.fs_read, p, &prog.dir) || !has_grant(&perms.fs_write, p, &prog.dir) {
            cx.diags.push(
                Diagnostic::new("E0304", format!("`persist: {p}` needs both `fs_read` and `fs_write` permission for that path"), 0, 3)
                    .help(format!("add \"{p}\" to `fs_read` and `fs_write`")),
            );
        }
    }

    if let Some(dir) = &prog.front.static_dir {
        // `static:` serves a directory over HTTP, so it is a filesystem read and
        // the permission block has to name it. Without this a program that
        // declares no filesystem access could publish the whole machine with one
        // line of frontmatter.
        let served = anchored(&prog.dir, dir).to_string_lossy().into_owned();
        let covered = perms.fs_read.iter().any(|p| p == "*" || covers_dir(&anchored(&prog.dir, p).to_string_lossy(), &served));
        if !covered {
            // A root of `/` or `.` has no directory grant that names it, so the
            // hint asks for the wildcard instead of `//` or `./`.
            let base = dir.trim_end_matches('/');
            let hint = if base.is_empty() {
                "add `fs_read: [\"*\"]` under `permissions:` in the frontmatter".to_string()
            } else {
                format!("add `fs_read: [\"{base}/\"]` under `permissions:` in the frontmatter")
            };
            cx.diags.push(
                Diagnostic::new("E0305", format!("`static: \"{dir}\"` serves a directory, so it needs an `fs_read` grant that covers it"), 0, 3)
                    .help(hint),
            );
        }
    }

    match &prog.front.entry {
        Some(e) => match prog.functions.iter().find(|f| f.name == e) {
            None => cx.diags.push(Diagnostic::new("E0220", format!("entry point `{e}` is not defined by any fn block"), 0, 3)),
            Some(f) if !f.params.is_empty() => cx.diags.push(Diagnostic::new("E0221", format!("entry point `{e}` must take no parameters"), f.span.start, f.span.len)),
            _ => {}
        },
        None => {
            if prog.exec.is_empty() && !prog.exec_seen && prog.routes.is_empty() && prog.commands.is_empty() && !prog.functions.iter().any(|f| f.name == "main") {
                cx.diags.push(Diagnostic::new("E0222", "no entry point: set `entry:` in the frontmatter, define fn:main, a route, a command, or an exec block", 0, 3));
            }
        }
    }
    cx.diags
}

pub fn has_perm(list: &[String], target: &str) -> bool {
    list.iter().any(|p| p == "*" || p == target)
}

/// True when one of the grants names this path, both read as the program means
/// them: an absolute grant names itself, a relative one is anchored to the
/// program's directory, the same way the path is.
fn has_grant(list: &[String], target: &str, dir: &std::path::Path) -> bool {
    let target = anchored(dir, target);
    list.iter().any(|g| g == "*" || anchored(dir, g) == target)
}

/// True when an `fs_read` grant covers the directory a `static:` root serves.
///
/// A grant is a file, a directory (`"data/"`, or `"data/**"`, the same thing),
/// or `*`. A `static:` root of `/` or `.` is covered by `*` only: no directory
/// grant names the whole machine.
pub fn covers_dir(grant: &str, dir: &str) -> bool {
    let grant = grant.trim_end_matches("/**").trim_end_matches('/');
    let dir = dir.trim_end_matches('/');
    if grant.is_empty() || dir.is_empty() {
        return false;
    }
    dir == grant || dir.starts_with(&format!("{grant}/"))
}

fn is_const(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) | ExprKind::Bool(_) | ExprKind::OptNone | ExprKind::Null => true,
        ExprKind::List(v) => v.iter().all(is_const),
        ExprKind::Map(v) => v.iter().all(|(k, x)| is_const(k) && is_const(x)),
        ExprKind::Unary(UnOp::Neg, i) => is_const(i),
        ExprKind::Try(_) => false,
        _ => false,
    }
}

fn always_returns(body: &[Stmt]) -> bool {
    body.iter().any(|s| match s {
        Stmt::Return { .. } => true,
        Stmt::If { then, els, .. } | Stmt::IfLet { then, els, .. } => always_returns(then) && always_returns(els),
        _ => false,
    })
}

type Scope<'a> = Vec<HashMap<&'a str, (Type, bool)>>;

impl<'p, 'a> Ctx<'p, 'a> {
    fn define(&mut self, name: &'a str, sig: Sig, span: Span) {
        if self.fns.contains_key(name) || builtin(name).is_some() {
            self.diags.push(Diagnostic::new("E0200", format!("`{name}` is already defined"), span.start, span.len));
        } else {
            self.fns.insert(name, sig);
        }
    }
    fn mismatch(&mut self, want: Type, got: Type, e: &Expr) {
        let (w, g) = (want.shown(), got.shown());
        let mut d = Diagnostic::new("E0230", format!("type mismatch: expected {w}, found {g}"), e.span.start, e.span.len);
        // Set in place: this is called once per expression node in a recursive
        // check, so a builder chain here is frame size times the depth.
        d.set_sides(&w, &g);
        if want == Float && got == Int {
            d = d.help("write the literal with a decimal point, e.g. `1.0`");
        }
        if want == Bool && got == Res {
            d = d.help("a result is not a boolean: test it with `is_ok(...)`, or handle both sides with `if let Ok(v) = ...` and `if let Err(e) = ...`");
        }
        // The hidden list a `for` loop binds is named by the parser; say what
        // the programmer wrote, not the spelled-out form.
        if matches!(&e.kind, ExprKind::Ident(n) if n.starts_with("__for_l")) {
            d = Diagnostic::new("E0230", format!("`for` loops over a list, but this is {} {}", if got == Any { "an" } else { "a" }, got.name()), e.span.start, e.span.len)
                .help("write `for x in xs {` where `xs` is a list, or use `while` to count");
        }
        // Not pushed twice when a loop's hidden list is checked by both
        // `len` and `at`.
        if !self.diags.contains(&d) {
            self.diags.push(d);
        }
    }
    fn lookup(&self, scope: &Scope<'a>, n: &str) -> Option<Type> {
        scope.iter().rev().find_map(|m| m.get(n).map(|v| v.0.clone())).or_else(|| self.globals.get(n).cloned())
    }

    fn stmts(&mut self, body: &[Stmt<'a>], scope: &mut Scope<'a>, ret: Type) {
        self.cur_ret = ret.clone();
        for s in body {
            match s {
                Stmt::Let { name, expr, span, mutable, ty } => {
                    if let Some(t) = self.expr(expr, scope) {
                        if t == Void {
                            self.diags.push(Diagnostic::new("E0231", "cannot bind a void value", expr.span.start, expr.span.len));
                        }
                        if scope.last().is_some_and(|m| m.contains_key(name)) {
                            self.diags.push(Diagnostic::new("E0203", format!("`{name}` is already declared in this scope"), span.start, span.len));
                        }
                        // The annotation is checked against the initializer, and
                        // it is the type the name carries afterwards: that is what
                        // makes `let xs: list<number> = [1, 2]` answer `number`
                        // from `at(xs, 0)` instead of `any`.
                        let bound = match ty {
                            Some(decl) => {
                                if !compat(decl.clone(), t.clone()) {
                                    self.mismatch(decl.clone(), t, expr);
                                }
                                decl.clone()
                            }
                            None => t,
                        };
                        if let Some(m) = scope.last_mut() {
                            m.insert(name, (bound, *mutable));
                        }
                    } else if let Some(m) = scope.last_mut() {
                        // The initializer was already reported. Bind the name
                        // anyway so each later use is not another error.
                        m.insert(name, (Any, *mutable));
                    }
                }
                Stmt::Set { name, expr, span } => {
                    if let Some((_, false)) = scope.iter().rev().find_map(|m| m.get(name)) {
                        self.diags.push(Diagnostic::new("E0234", format!("cannot assign to `{name}`: it is a `const`"), span.start, span.len).help(format!("declare it with `let {name} = ...` to make it mutable")));
                    }
                    let want = self.lookup(scope, name);
                    let got = self.expr(expr, scope);
                    match (want, got) {
                        (None, _) => self.diags.push(Diagnostic::new("E0240", format!("assignment to undeclared variable `{name}`"), span.start, span.len).help(format!("declare it first with `let {name} = ...`"))),
                        (Some(w), Some(g)) if !compat(w.clone(), g.clone()) => self.mismatch(w, g, expr),
                        _ => {}
                    }
                }
                Stmt::Return { expr, span } => match (expr, ret.clone()) {
                    (None, Void) => {}
                    (None, r) => self.diags.push(Diagnostic::new("E0232", format!("`return` needs a {} value", r.name()), span.start, span.len)),
                    (Some(e), Void) => self.diags.push(Diagnostic::new("E0233", "this block returns no value", e.span.start, e.span.len)),
                    (Some(e), r) => {
                        if let Some(t) = self.expr(e, scope) {
                            if !compat(r.clone(), t.clone()) {
                                self.mismatch(r, t, e);
                            }
                        }
                    }
                },
                Stmt::If { cond, then, els, .. } => {
                    self.cond(cond, scope);
                    scope.push(HashMap::new());
                    self.stmts(then, scope, ret.clone());
                    scope.pop();
                    scope.push(HashMap::new());
                    self.stmts(els, scope, ret.clone());
                    scope.pop();
                }
                Stmt::IfLet { pat, name, expr, then, els, span } => {
                    let pat_name = match pat {
                        IfLetPat::Some => ("Some", Opt, "an option"),
                        IfLetPat::Ok => ("Ok", Res, "a result"),
                        IfLetPat::Err => ("Err", Res, "a result"),
                    };
                    match self.expr(expr, scope) {
                        Some(t) if t == pat_name.1 || t == Any => {}
                        Some(t) => self.diags.push(Diagnostic::new(
                            "E0243",
                            format!("`if let {}` needs {}, found {}", pat_name.0, pat_name.2, t.name()),
                            expr.span.start,
                            expr.span.len,
                        )),
                        None => {}
                    }
                    scope.push(HashMap::new());
                    if let Some(m) = scope.last_mut() {
                        m.insert(name, (Any, false));
                    }
                    self.stmts(then, scope, ret.clone());
                    scope.pop();
                    let _ = span;
                    scope.push(HashMap::new());
                    self.stmts(els, scope, ret.clone());
                    scope.pop();
                }
                Stmt::While { cond, body, .. } => {
                    self.cond(cond, scope);
                    scope.push(HashMap::new());
                    self.loop_depth += 1;
                    self.stmts(body, scope, ret.clone());
                    self.loop_depth -= 1;
                    scope.pop();
                }
                Stmt::Break { span } | Stmt::Continue { span } => {
                    if self.loop_depth == 0 {
                        let word = if matches!(s, Stmt::Break { .. }) { "break" } else { "continue" };
                        self.diags.push(
                            Diagnostic::new("E0235", format!("`{word}` outside a loop"), span.start, span.len)
                                .help("`break` and `continue` only work inside a `while` loop"),
                        );
                    }
                }
                Stmt::Par { var, lo, hi, acc, body, span } => {
                    for e in [lo, hi] {
                        match self.expr(e, scope) {
                            Some(t) if compat(Int, t.clone()) => {}
                            Some(t) => self.mismatch(Int, t, e),
                            None => {}
                        }
                    }
                    let acc_ty = match self.lookup(scope, acc) {
                        Some(t) if t == Int || t == Float || t == Any => t,
                        Some(t) => {
                            self.diags.push(
                                Diagnostic::new(
                                    "E0247",
                                    format!("the `par` accumulator `{acc}` is {}; only a number can be summed across threads", t.name()),
                                    span.start,
                                    span.len,
                                )
                                .help("declare it as a number first: `let total = 0;`"),
                            );
                            return;
                        }
                        None => {
                            self.diags.push(
                                Diagnostic::new("E0240", format!("the `par` accumulator `{acc}` is not declared"), span.start, span.len)
                                    .help(format!("declare it before the loop with `let {acc} = 0;`")),
                            );
                            return;
                        }
                    };
                    // the body sees the loop variable and the accumulator only:
                    // anything from outside would be shared between threads
                    let mut inner: Scope<'a> = vec![HashMap::new()];
                    if let Some(m) = inner.last_mut() {
                        m.insert(var, (Int, false));
                        m.insert(acc, (acc_ty, true));
                    }
                    self.stmts(body, &mut inner, ret.clone());
                    self.par_body_rules(acc, body);
                }
                Stmt::Call { expr, .. } => {
                    let was = self.stmt_pos;
                    self.stmt_pos = true;
                    let ty = self.expr(expr, scope);
                    self.stmt_pos = was;
                    // `put` and `del` answer the new map and copy, so their result
                    // is the only place the change lives: dropping it does nothing
                    // at all. Say that here, on every path, instead of letting one
                    // backend mutate the caller's map and another not.
                    if let ExprKind::Call(name, _) = &expr.kind {
                        if matches!(*name, "put" | "del") {
                            self.diags.push(
                                Diagnostic::new(
                                    "E0261",
                                    format!("the new map `{name}(...)` answers is thrown away, so this statement changes nothing"),
                                    expr.span.start,
                                    expr.span.len,
                                )
                                .help(format!("`{name}(...)` copies the map and answers the copy: assign it, as in `m = {name}(m, ...)`")),
                            );
                        }
                    }
                    // A result thrown away is a failure thrown away: `?`, `if let`
                    // and `is_ok` are the three ways to spend one. An option is
                    // not held to this rule; ignoring a missing file is a choice
                    // the language has always allowed.
                    if ty == Some(Res) {
                        self.diags.push(
                            Diagnostic::new("E0244", "the result of this call is unused", expr.span.start, expr.span.len)
                                .help("test it with `is_ok(...)`, or handle both sides with `if let Err(e) = ...`"),
                        );
                    }
                }
            }
        }
    }

    /// What a `par` body may not do: return, nest another `par`, or update the
    /// accumulator any way other than adding to it.
    fn par_body_rules(&mut self, acc: &'a str, body: &[Stmt<'a>]) {
        for s in body {
            match s {
                Stmt::Set { name, expr, span } if *name == acc => {
                    let additive = match &expr.kind {
                        ExprKind::Binary(BinOp::Add, l, r) => {
                            matches!(&l.kind, ExprKind::Ident(n) if *n == acc)
                                || matches!(&r.kind, ExprKind::Ident(n) if *n == acc)
                        }
                        _ => false,
                    };
                    if !additive {
                        self.diags.push(
                            Diagnostic::new(
                                "E0248",
                                format!("in a `par` body `{acc}` can only be updated as `{acc} = {acc} + value`"),
                                span.start,
                                span.len,
                            )
                            .help("each thread keeps its own copy and the copies are added together at the end"),
                        );
                    }
                }
                Stmt::Return { span, .. } => {
                    self.diags.push(Diagnostic::new("E0249", "`return` is not allowed inside a `par` body".to_string(), span.start, span.len));
                }
                Stmt::Par { span, .. } => {
                    self.diags.push(Diagnostic::new("E0250", "a `par` body cannot contain another `par`".to_string(), span.start, span.len));
                }
                Stmt::If { then, els, .. } | Stmt::IfLet { then, els, .. } => {
                    self.par_body_rules(acc, then);
                    self.par_body_rules(acc, els);
                }
                Stmt::While { body, .. } => self.par_body_rules(acc, body),
                _ => {}
            }
        }
    }

    fn cond(&mut self, e: &Expr<'a>, scope: &mut Scope<'a>) {
        if let Some(t) = self.expr(e, scope) {
            if !compat(Bool, t.clone()) {
                self.mismatch(Bool, t, e);
            }
        }
    }

    /// Returns None when an error was already reported inside the expression.
    fn expr(&mut self, e: &Expr<'a>, scope: &mut Scope<'a>) -> Option<Type> {
        let err = |cx: &mut Self, code: &'static str, msg: String| {
            cx.diags.push(Diagnostic::new(code, msg, e.span.start, e.span.len));
            None
        };
        match &e.kind {
            ExprKind::Int(_) => Some(Int),
            ExprKind::Float(_) => Some(Float),
            ExprKind::Str(_) => Some(Str),
            ExprKind::Bool(_) => Some(Bool),
            ExprKind::OptNone => Some(Opt),
            // A hole is `str` with no call in sight, so an option or a result
            // here is an error rather than the warning `str(...)` carries: there
            // is no written call to explain the `Some(1)` it would print.
            ExprKind::Hole(inner) => match self.expr(inner, scope) {
                Some(Opt) | Some(Res) => {
                    self.diags.push(
                        Diagnostic::new(
                            "E0262",
                            "a hole cannot print an option or a result: it would show `Some(1)` or `None`"
                                .to_string(),
                            e.span.start,
                            e.span.len,
                        )
                        .help("bind the text first: `let t = unwrap_or(o, \"\");` then `{t}`"),
                    );
                    None
                }
                Some(_) => Some(Str),
                None => None,
            },
            ExprKind::Null => Some(Any),
            ExprKind::Try(inner) => {
                match self.expr(inner, scope) {
                    Some(Opt) | Some(Res) | Some(Any) => {}
                    Some(t) => {
                        return err(self, "E0245", format!("`?` needs an option or result value, found {}", t.name()));
                    }
                    None => return None,
                }
                if self.cur_ret != Opt && self.cur_ret != Res {
                    return err(self, "E0246", format!("`?` can only be used in a function that returns an option or result (this one returns {})", self.cur_ret.name()));
                }
                Some(Any)
            }
            ExprKind::Ident(n) => match self.lookup(scope, n) {
                Some(t) => Some(t),
                None if self.prog.failed.contains(n) => None,
                None => {
                    let mut d = Diagnostic::new("E0241", format!("unknown variable `{n}`"), e.span.start, e.span.len);
                    if let Some(module) = self.prog.states.iter().find_map(|s| module_of(s.name, n)) {
                        d = d.help(format!("state `{n}` is declared in module `{module}`: write `{module}.{n}`"));
                    }
                    if self.fns.contains_key(n) {
                        d = Diagnostic::new("E0341", format!("`{n}` is a function, and a function name is not a value here"), e.span.start, e.span.len)
                            .help(format!("a function name can only be an argument for a `fn` parameter; to call it, write `{n}(...)`"));
                    }
                    // `none` is the spelling everyone reaches for, and the
                    // plain unknown-variable message sends them looking for a
                    // missing import instead of the predicate (#47).
                    if *n == "none" {
                        d = Diagnostic::new("E0241", "`none` is not a value", e.span.start, e.span.len)
                            .help("use `is_none(x)` to ask whether an option is empty, or `None` for the empty option itself");
                    }
                    self.diags.push(d);
                    None
                }
            },
            ExprKind::List(items) => {
                // A literal carries its element type when its elements agree on
                // one, so `[1, 2]` is a `list<number>` and `at(xs, 0)` is a
                // number. Elements that disagree make it `list<any>`, which is
                // what a mixed list is.
                let mut ok = true;
                let mut elem: Option<Type> = None;
                let mut agree = true;
                for i in items {
                    match self.expr(i, scope) {
                        Some(t) => match &elem {
                            None => elem = Some(t),
                            Some(e) => {
                                if !compat(e.clone(), t) {
                                    agree = false;
                                }
                            }
                        },
                        None => ok = false,
                    }
                }
                match (ok, elem) {
                    (false, _) => None,
                    (true, Some(e)) if agree => Some(ListOf(Box::new(e))),
                    _ => Some(List),
                }
            }
            ExprKind::Map(pairs) => {
                // Keys are strings, so a map literal carries the type its values
                // agree on: `{"a": 1}` is a `map<string, number>` and `get` on it
                // answers a number. Values that disagree make it a bare `map`.
                let mut ok = true;
                let mut val: Option<Type> = None;
                let mut agree = true;
                for (k, v) in pairs {
                    match self.expr(k, scope) {
                        Some(t) if compat(Str, t.clone()) => {}
                        Some(t) => {
                            self.mismatch(Str, t, k);
                            ok = false;
                        }
                        None => ok = false,
                    }
                    match self.expr(v, scope) {
                        Some(t) => match &val {
                            None => val = Some(t),
                            Some(e) => {
                                if !compat(e.clone(), t) {
                                    agree = false;
                                }
                            }
                        },
                        None => ok = false,
                    }
                }
                match (ok, val) {
                    (false, _) => None,
                    (true, Some(v)) if agree => Some(MapOf(Box::new(Str), Box::new(v))),
                    _ => Some(Map),
                }
            }
            ExprKind::Unary(op, inner) => {
                let t = self.expr(inner, scope)?;
                match (op, &t) {
                    (UnOp::Neg, Int | Float | Any) => Some(t.clone()),
                    (UnOp::Not, Bool | Any) => Some(Bool),
                    _ => err(self, "E0230", format!("operator cannot be applied to {}", t.name())),
                }
            }
            ExprKind::Binary(op, l, r) => {
                let lt = self.expr(l, scope);
                let rt = self.expr(r, scope);
                let (lt, rt) = (lt?, rt?);
                use BinOp::*;
                let any = lt == Any || rt == Any;
                let num = |t: &Type| matches!(t, Int | Float);
                match op {
                    Add if lt == Str && rt == Str => Some(Str),
                    // `/` is real division, whatever the operand types, so
                    // `7 / 2` is 3.5 and not 3. Integer division is `idiv`.
                    Div if lt == Int && rt == Int => {
                        self.diags.push(
                            Diagnostic::warn(
                                "W008",
                                "`/` now yields a float, so this is not integer division",
                                e.span.start,
                                e.span.len,
                            )
                            .help("write `idiv(a, b)` for integer division; it floors, so `idiv(-7, 2)` is -4"),
                        );
                        Some(Float)
                    }
                    Div if lt == Float || rt == Float => Some(Float),
                    Add | Sub | Mul | Div | Rem if lt == rt && num(&lt) => Some(lt.clone()),
                    Add | Sub | Mul | Div | Rem if any && (num(&lt) || num(&rt) || lt == Str || rt == Str || (lt == Any && rt == Any)) => Some(Any),
                    Eq | Ne if (lt == rt && !is_collection(&lt) && lt != Void) || any => Some(Bool),
                    Lt | Le | Gt | Ge if (lt == rt && (num(&lt) || lt == Str)) || (any && (num(&lt) || num(&rt) || lt == Str || rt == Str || (lt == Any && rt == Any))) => Some(Bool),
                    And | Or if compat(Bool, lt.clone()) && compat(Bool, rt.clone()) => Some(Bool),
                    _ if (lt == Int && rt == Float) || (lt == Float && rt == Int) => {
                        self.diags.push(
                            Diagnostic::new("E0230", format!("operator cannot combine {} and {}", lt.name(), rt.name()), e.span.start, e.span.len)
                                .help("numbers and floats never mix implicitly; convert one side, for example `float(a) == b` or `int(b)`"),
                        );
                        None
                    }
                    _ => err(self, "E0230", format!("operator cannot combine {} and {}", lt.name(), rt.name())),
                }
            }
            ExprKind::Call(name, args) => self.call(e, name, args, scope),
        }
    }

    fn call(&mut self, e: &Expr<'a>, name: &str, args: &[Expr<'a>], scope: &mut Scope<'a>) -> Option<Type> {
        // An argument is a value position even when the call is a statement:
        // `push(xs, push(ys, 1))` is the inner call's result being used.
        let stmt_pos = self.stmt_pos;
        self.stmt_pos = false;
        let arg_types: Vec<Option<Type>> = args.iter().map(|a| self.expr(a, scope)).collect();
        // (accepts, ret) per parameter
        let (params, ret): (Vec<Vec<Type>>, Type) = if let Some(s) = self.fns.get(name) {
            (s.params.iter().map(|t| vec![t.clone()]).collect(), s.ret.clone())
        } else if let Some((p, r)) = builtin(name) {
            (p.iter().map(|s| s.to_vec()).collect(), r)
        } else {
            let mut d = Diagnostic::new("E0242", format!("unknown function `{name}`"), e.span.start, e.span.len);
            // The most common mistake after namespacing: calling a function
            // that is there, under its module. Say where it lives.
            if let Some(module) = self.prog.functions.iter().find_map(|f| module_of(f.name, name)) {
                d = d.help(format!("`{name}` is declared in module `{module}`: call it as `{module}.{name}`"));
            }
            self.diags.push(d);
            return None;
        };
        self.stmt_pos = stmt_pos;
        // A typed collection answers its element type: `at(xs, 0)` on a
        // `list<number>` is a number, and `keys(m)` on a `map<string, number>`
        // is a `list<string>`. A bare `list` is `list<any>`, so nothing that
        // compiles today changes meaning.
        //
        // `get` is deliberately not here. It answers an option at runtime, and
        // `Opt` carries no payload type, so the most the checker could say is
        // `option`, which would refuse the programs that read its result as a
        // value today. It stays `any` until the option type can name what it
        // holds.
        let ret = match (name, arg_types.first()) {
            ("at", Some(Some(ListOf(t)))) => (**t).clone(),
            ("keys", Some(Some(MapOf(k, _)))) => ListOf(k.clone()),
            _ => ret,
        };
        // A typed collection only takes values of its element type, so
        // `push(xs, "a")` on a `list<number>` fails at the argument rather than
        // surprising whatever reads it back as a number.
        if matches!(name, "push" | "set_at") {
            let val_at = if name == "push" { 1 } else { 2 };
            if let (Some(Some(ListOf(elem))), Some(Some(t))) = (arg_types.first(), arg_types.get(val_at)) {
                if !compat((**elem).clone(), t.clone()) {
                    if let Some(a) = args.get(val_at) {
                        self.mismatch((**elem).clone(), t.clone(), a);
                    }
                }
            }
        }
        if mutates_only(name) && !stmt_pos {
            // push/set_at/sort change the list in place and answer nothing.
            self.diags.push(
                Diagnostic::new(
                    "E0260",
                    format!("`{name}(...)` changes its first argument in place and answers nothing, so it has no value to use here"),
                    e.span.start,
                    e.span.len,
                )
                .help(format!("write `{name}(...)` as a statement of its own instead of `x = {name}(...)`")),
            );
            return Some(Any);
        }
        if name == "html" {
            // The template language lives in `crate::html`; the only thing the
            // checker does here is type-check its interpolations in the scope
            // where the template is rendered.
            //
            // `html("page", {"notes": xs})` binds those names for the holes.
            // The keys are leaked: they come from the source, so the leak is
            // bounded by the size of the program, and the hole check needs a
            // name that outlives the call.
            let mut bound: Vec<(&'a str, (Type, bool))> = Vec::new();
            let mut check_holes = true;
            if let Some(m) = args.get(1) {
                if let Some(t) = self.expr(m, scope) {
                    if !compat(Map, t.clone()) {
                        self.mismatch(Map, t, m);
                    }
                }
                match &m.kind {
                    ExprKind::Map(pairs) => {
                        for (k, _) in pairs {
                            if let ExprKind::Str(key) = &k.kind {
                                bound.push((Box::leak(key.clone().into_boxed_str()), (Any, true)));
                            }
                        }
                    }
                    // A map held in a variable: its names are not known here,
                    // so the holes go unchecked rather than being reported as
                    // unknown variables.
                    _ => check_holes = false,
                }
            }
            if let Some(ExprKind::Str(t)) = args.first().map(|a| &a.kind) {
                let prog = self.prog;
                match prog.html.iter().find(|h| h.name == *t) {
                    Some(h) => {
                        // A bound hole is typed `any`: the value comes from a
                        // map at runtime, so its type is checked there.
                        let pushed = !bound.is_empty();
                        if pushed {
                            scope.push(bound.iter().cloned().collect::<HashMap<_, _>>());
                        }
                        if check_holes {
                            // A `for` in the template binds its variable for the
                            // holes in its body. The type is `any`: the element
                            // type of a list is not tracked, the same reason
                            // `at(xs, i)` is `any`.
                            for site in crate::html::sites(&h.nodes) {
                                let mut pushed_binds = false;
                                if !site.binds.is_empty() {
                                    scope.push(
                                        site.binds.iter().map(|n| (*n, (Any, false))).collect::<HashMap<_, _>>(),
                                    );
                                    pushed_binds = true;
                                }
                                self.expr(site.expr, scope);
                                if pushed_binds {
                                    scope.pop();
                                }
                            }
                        }
                        if pushed {
                            scope.pop();
                        }
                    }
                    None => self.diags.push(
                        Diagnostic::new("E0254", format!("no `html:{t}` block in this program"), e.span.start, e.span.len)
                            .help("add a ```html:NAME block with that name"),
                    ),
                }
            }
        }
        if name == "eval_source" && !self.prog.front.permissions.eval {
            self.diags.push(
                Diagnostic::new("E0300", "`eval_source` requires `eval: true` under `permissions:`", e.span.start, e.span.len)
                    .help("add `eval: true` in the frontmatter; the evaluated code gets no permissions of its own"),
            );
        }
        if let Some(cap) = capability(name) {
            let perms = &self.prog.front.permissions;
            let list = match cap {
                "fs_read" => &perms.fs_read,
                "fs_write" => &perms.fs_write,
                "net" => &perms.net,
                "db" => &perms.db,
                _ => &perms.env,
            };
            // `upload(part, path)` names its target second: the first argument
            // is the handle the server issued, which is not a path, so reading
            // it as one made every literal target look computed.
            let target = args.get(target_index(name));
            match target.map(|a| &a.kind) {
                Some(ExprKind::Str(t)) => {
                    if !perm_ok(cap, list, t.as_str(), &self.prog.dir) {
                        let mut d = Diagnostic::new("E0300", format!("`{name}` on \"{t}\" is not permitted: missing `{cap}` permission"), e.span.start, e.span.len)
                            .help(format!("add `{cap}: [\"{t}\"]` under `permissions:` in the frontmatter"));
                        // The two sides for a reader that is not a person: what
                        // is granted today, and the target the call needs.
                        d.set_sides(&format!("{cap}: {list:?}"), t.as_str());
                        self.diags.push(d);
                    }
                }
                _ => {
                    // a directory grant covers a computed file path: the runtime
                    // checks the real path against it before touching the file
                    let dir_ok = matches!(cap, "fs_read" | "fs_write" | "db") && list.iter().any(|p| is_dir_grant(p));
                    // `"http://h:8811/" + path` can only change the path, and the
                    // runtime checks the URL it actually requests against the
                    // same grant, so a granted prefix covers every URL the
                    // concatenation can build (#45).
                    let net_prefix_ok = cap == "net"
                        && literal_prefix_of(target.unwrap_or(e)).is_some_and(|pre| {
                            authority_closed(pre) && perm_ok("net", list, pre, &self.prog.dir)
                        });
                    if !dir_ok && !net_prefix_ok && !list.iter().any(|p| p == "*") {
                        self.diags.push(
                            Diagnostic::new("E0300", format!("`{name}` with a computed target needs `{cap}: [\"*\"]` or a directory grant such as `{cap}: [\"data/\"]`"), e.span.start, e.span.len)
                                .help(if cap == "net" {
                                "either use a literal target, grant the wildcard explicitly, or build the URL from a granted prefix that ends after the host, e.g. `\"https://api.example.test/\" + path`"
                            } else {
                                "either use a literal target, grant a directory, or grant the wildcard explicitly"
                            }),
                        );
                    }
                }
            }
        }
        // `respond(status, body)` and `respond(status, body, headers)` are both valid
        let arity_ok = args.len() == params.len()
            || (name == "respond" && args.len() == 2 && params.len() == 3)
            // `html("page", {"notes": xs})` binds names for the template's holes
            || (name == "html" && args.len() == 2 && params.len() == 1)
            // `time.iso(ms, "+02:00")`: the offset is optional
            || (matches!(name, "time.iso" | "time.date") && args.len() == 1 && params.len() == 2);
        if !arity_ok {
            let msg = if name == "html" {
                format!("`html` takes a template name and an optional map of holes, got {} argument(s)", args.len())
            } else if matches!(name, "time.iso" | "time.date") {
                format!("`{name}` takes a millisecond count and an optional offset, got {} argument(s)", args.len())
            } else {
                format!("`{name}` takes {} argument(s), got {}", params.len(), args.len())
            };
            self.diags.push(Diagnostic::new("E0243", msg, e.span.start, e.span.len));
            return Some(ret);
        }
        for (i, (want, got)) in params.iter().zip(arg_types.iter()).enumerate() {
            let Some(got) = got else { continue };
            // An option and a result have no text of their own, and printing
            // `Some(12)` or `None` into a page is how a missing value reaches a
            // reader looking like data. This is checked before `compat`,
            // because `any` in the list would otherwise accept them.
            // The output does not change: a program that prints an option
            // today keeps printing it. What it gets is the sentence that says
            // so, because `Some(12)` in a page is how a missing value reaches a
            // reader looking like data.
            if name == "str" && i == 0 && matches!(got, Opt | Res) {
                if let Some(a) = args.get(i) {
                    self.diags.push(
                        Diagnostic::warn(
                            "W011",
                            format!("`str` prints the {} itself, so this shows `Some(12)` or `None`", got.name()),
                            a.span.start,
                            a.span.len,
                        )
                        .help("write `unwrap_or(o, \"\")` for the text, or `is_some(o)` to test it first"),
                    );
                }
            }
            // `compat`, not equality: a parameter declared `any` accepts a
            // value of any type. Membership alone made `function ok(x: any)`
            // reject a list, which is the one thing `any` exists to allow.
            if want.iter().any(|w| compat(w.clone(), got.clone())) {
                continue;
            }
            if let Some(a) = args.get(i) {
                // A call to an imported function is mangled `x__has`, so the
                // name to compare with a builtin is the last segment of either
                // spelling.
                let short = name.rsplit("__").next().unwrap_or(name).rsplit('.').next().unwrap_or(name);
                let want = want.first().cloned().unwrap_or(Any);
                // A function of your own whose name is a builtin's takes the
                // name: `has(m, k)` then means your function, and the type
                // error blames the argument (#46).
                if self.fns.contains_key(name) && builtin(short).is_some() {
                    let mut d = Diagnostic::new(
                        "E0230",
                        format!("type mismatch: expected {}, found {}", want.name(), got.name()),
                        a.span.start,
                        a.span.len,
                    );
                    d.set_sides(want.name(), got.name());
                    d = d.help(format!(
                        "`{name}` here is your own function, and its name shadows the builtin `{short}(...)`: rename one of them"
                    ));
                    self.diags.push(d);
                } else {
                    self.mismatch(want, got.clone(), a);
                }
            }
        }
        Some(ret)
    }
}

/// Whether the name has an uppercase letter, which is the whole snake_case
/// rule as far as a reader is concerned.
fn first_upper(name: &str) -> Option<usize> {
    name.char_indices().find(|(_, c)| c.is_uppercase()).map(|(i, _)| i)
}

/// A snake_case rendering of `name`, splitting at every lower-to-upper
/// boundary.
fn snake(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut prev_lower = false;
    for c in name.chars() {
        if c.is_uppercase() {
            if prev_lower || !out.is_empty() {
                out.push('_');
            }
            for l in c.to_lowercase() {
                out.push(l);
            }
            prev_lower = false;
        } else {
            out.push(c);
            prev_lower = c.is_lowercase() || c.is_ascii_digit();
        }
    }
    out
}
