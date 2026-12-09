//! A C backend: emit the typed subset as C and let an optimizing compiler do
//! the instruction selection.
//!
//! The measured problem it targets: Cranelift does not strength-reduce integer
//! division by a constant, so `x % 7` costs a hardware `idiv` and the `heavy`
//! benchmark runs 1.45x behind Go. GCC at `-O2` does that transform and runs
//! the same program about 2x faster than Go.
//!
//! Coverage: numbers, booleans, strings, lists, maps, `print`, `if`/`while`,
//! `par` loops (pthreads), assignment, calls between functions, and the builtins `len`, `str`, `int`,
//! `float`, `split`, `join`, `push`, `at`, `put`, `get`, `keys`, `json_get` and
//! `unwrap_or`. Options, results, `?`, `if let`, `state` blocks, routes and
//! commands are refused by name, never silently miscompiled.
//!
//! Runtime values inside collections are a tagged `MxVal`; scalars stay plain
//! C types (`long`, `double`, `MxStr *`) so the numeric benchmarks keep the
//! straight-line code the C compiler optimizes.

use midad_core::ast::{BinOp, Expr, ExprKind, Program, Stmt, UnOp};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use crate::NativeError;

const RUNTIME: &str = include_str!("c_runtime.h");
const LIB_BRIDGE: &str = include_str!("c_lib.h");
/// Shortest-round-trip double formatting, shared with the `--native FN` entry.
pub(crate) const FMT_F64: &str = include_str!("c_fmt.h");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cty {
    Int,
    Float,
    Bool,
    Str,
    List,
    Map,
    Val,
}

impl Cty {
    fn c(self) -> &'static str {
        match self {
            Cty::Int => "long",
            Cty::Float => "double",
            Cty::Bool => "long",
            Cty::Str => "MxStr *",
            Cty::List => "MxList *",
            Cty::Map => "MxMap *",
            Cty::Val => "MxVal",
        }
    }
}

impl Cty {
    /// Whether a value of this type is a reference-counted heap object.
    fn heap(self) -> bool {
        matches!(self, Cty::Str | Cty::List | Cty::Map | Cty::Val)
    }
    /// Take a reference: the expression's value, with its count raised.
    fn retain(self, code: &str) -> String {
        match self {
            Cty::Str => format!("mx_rs({code})"),
            Cty::List => format!("mx_rl({code})"),
            Cty::Map => format!("mx_rm({code})"),
            Cty::Val => format!("mx_rv({code})"),
            _ => code.to_string(),
        }
    }
    /// Give a reference back (a statement, not an expression).
    fn release(self, code: &str) -> String {
        match self {
            Cty::Str => format!("mx_rel_s({code});"),
            Cty::List => format!("mx_rel_l({code});"),
            Cty::Map => format!("mx_rel_m({code});"),
            Cty::Val => format!("mx_rel_v({code});"),
            _ => String::new(),
        }
    }
    /// A returned value's reference, handed to the caller's pool.
    fn ret_wrap(self, code: &str) -> String {
        match self {
            Cty::Str => format!("mx_ret_s({code})"),
            Cty::List => format!("mx_ret_l({code})"),
            Cty::Map => format!("mx_ret_m({code})"),
            Cty::Val => format!("mx_ret_v({code})"),
            _ => code.to_string(),
        }
    }
    /// A read of a shared cell (a `state` variable) that the rest of the
    /// statement could reassign: the read keeps its own reference until the
    /// statement ends.
    fn hold(self, code: &str) -> String {
        match self {
            Cty::Str => format!("mx_hold_s({code})"),
            Cty::List => format!("mx_hold_l({code})"),
            Cty::Map => format!("mx_hold_m({code})"),
            Cty::Val => format!("mx_hold({code})"),
            _ => code.to_string(),
        }
    }
}

/// Builtins that only read their arguments and return a number or a boolean:
/// a statement made of nothing else allocates nothing, so it needs no drain.
const SCALAR_BUILTINS: &[&str] = &[
    "len", "idiv", "is_some", "is_none", "is_ok", "is_err", "has", "contains", "int_or", "float_or", "int", "float",
];

fn ty_of_ast(t: midad_core::ast::Type) -> Option<Cty> {
    match t {
        midad_core::ast::Type::Int => Some(Cty::Int),
        midad_core::ast::Type::Float => Some(Cty::Float),
        midad_core::ast::Type::Bool => Some(Cty::Bool),
        midad_core::ast::Type::Str => Some(Cty::Str),
        midad_core::ast::Type::List => Some(Cty::List),
        midad_core::ast::Type::Map => Some(Cty::Map),
        midad_core::ast::Type::Opt | midad_core::ast::Type::Res | midad_core::ast::Type::Any => Some(Cty::Val),
        _ => None,
    }
}

/// The C type an `extern "C"` signature uses. A `boolean` crosses as an `int`
/// holding 0 or 1, which is what the build side guarantees.
fn extern_cty(t: midad_core::ast::Type) -> &'static str {
    match t {
        midad_core::ast::Type::Int => "long",
        midad_core::ast::Type::Float => "double",
        midad_core::ast::Type::Bool => "int",
        _ => "void",
    }
}

struct Emitter<'a> {
    out: String,
    /// Emit checked integer arithmetic (`MIDAD_C_CHECKS=1`). Measured, not free.
    checks: bool,
    funcs: HashMap<&'a str, (Vec<Cty>, Option<Cty>)>,
    vars: HashMap<&'a str, Cty>,
    /// String literals, emitted as file-scope `MxStr` objects. They must not be
    /// compound literals: a literal's `MxStr *` can outlive the block it was
    /// created in (stored in a list, a map, or an error payload), and an
    /// automatic object would dangle there.
    lits: &'a HashMap<String, usize>,
    /// `Set` statements (keyed by their address) that may append in place:
    /// `s = s + x` where a whole-function analysis proves `s` is the only
    /// holder of its buffer at that point. Any other read of `s` clears the
    /// proof, so `let t = s; s = s + "x";` keeps `t`'s value intact.
    grow: HashSet<usize>,
    /// `state` block variables: emitted as file-scope `static st_NAME` so a
    /// function and the `exec` block share one cell, the way the interpreter
    /// shares one global. `st_` keeps a state named like a C keyword spellable.
    states: &'a HashMap<&'a str, Cty>,
    /// `ai:intent` blocks. A native build has no model to call, so a call to an
    /// intent lowers to the intent's own `fallback` value, which is exactly what
    /// the interpreter returns when no model is configured. An intent with no
    /// fallback is refused by name instead of guessing.
    intents: &'a [midad_core::ast::AiIntent<'a>],
    /// `extern "C"` declarations: symbols the build links in. A call is the C
    /// name itself, so the file needs a prototype for it and nothing else.
    natives: &'a [midad_core::ast::NativeBridge<'a>],
    /// The program's `html:NAME` templates. `html("NAME")` compiles one to a
    /// flat plan (crate::html::plan) and emits a concat chain over its escaped
    /// literal text and escaped hole values.
    html: &'a [midad_core::ast::HtmlTemplate<'a>],
    /// Forward declarations for the `par` worker functions, emitted before any
    /// function body so a `par` inside one can call its worker.
    par_decls: String,
    /// Worker function definitions, emitted after `main`.
    par_defs: String,
    /// `par` statement address to its worker id.
    par_ids: HashMap<usize, usize>,
    par_next: usize,
    /// Worker bodies collected while emitting, defined after `main`.
    par_work: Vec<(usize, &'a str, &'a str, Cty, &'a [Stmt<'a>])>,
    /// Counter for the temporaries an `html` call emits: its buffer, and one
    /// list and one index per template loop.
    temps: usize,
    /// Open scopes, innermost last: the reference-counted variables each one
    /// declared so far, released when the scope ends, or earlier by a `break`,
    /// `continue` or `return` that leaves it.
    scopes: Vec<Vec<(String, Cty)>>,
    /// Open loops: the name of the loop's pool mark, and the index of the scope
    /// its body opened.
    loops: Vec<(String, usize)>,
    /// Counter for block marks.
    marks: usize,
    /// Whether to emit the loop budget: a shared library a server calls is
    /// bounded, a program built into an executable is not.
    budget: bool,
    /// The return type of the function being emitted, and whether the code
    /// being emitted is inside a function at all (`exec` and commands are
    /// `main`, which returns an int and never needs the epilogue).
    in_fn: bool,
    ret: Option<Cty>,
    /// Counter for the temporaries that pin an operand or an argument, so C
    /// evaluates it where the interpreter does (see `has_side_effects`).
    ord: usize,
    /// Expressions an enclosing binary operation or call has already pinned,
    /// keyed by address: `expr` answers the pinned name instead of re-emitting.
    bound: HashMap<usize, String>,
}

/// Why the C backend cannot compile this construct, as one clause the caller
/// puts after a colon.
///
/// The caller names the backend. Naming it here too is how a build message came
/// to read "the C backend does not cover it (the C backend does not cover this
/// yet: argument 1 of `split` has the wrong type is not supported there)": two
/// sentences welded together, and the backend named twice.
fn refuse(what: &str) -> NativeError {
    NativeError::Unsupported(what.to_string())
}

/// Whether evaluating `e` can change something another expression can see. A
/// call is the only way to change anything (a `state` write hides inside one),
/// so a binary operation or a call whose operands are all reads keeps C's own
/// order, and one with a call in it is pinned left to right.
fn has_side_effects(e: &Expr<'_>) -> bool {
    match &e.kind {
        ExprKind::Call(..) => true,
        ExprKind::Try(inner) | ExprKind::Unary(_, inner) => has_side_effects(inner),
        ExprKind::Binary(_, l, r) => has_side_effects(l) || has_side_effects(r),
        ExprKind::List(items) => items.iter().any(has_side_effects),
        ExprKind::Map(pairs) => pairs.iter().any(|(k, v)| has_side_effects(k) || has_side_effects(v)),
        _ => false,
    }
}

/// Wrap a scalar C expression as an `MxVal` for storage in a collection.
fn to_val(t: Cty, code: &str) -> String {
    match t {
        Cty::Int => format!("mx_int({code})"),
        Cty::Bool => format!("mx_bool({code})"),
        Cty::Float => format!("mx_float({code})"),
        Cty::Str => format!("mx_str({code})"),
        Cty::List => format!("mx_list_val({code})"),
        Cty::Map => format!("mx_map_val({code})"),
        Cty::Val => code.to_string(),
    }
}

mod analyze;
mod build;
mod builtin;
mod expr;
mod stmt;

pub use build::{
    build_library_c, build_program_c, build_program_c_flags, build_program_c_native,
    build_program_c_project, build_program_c_with, emit_library_c, emit_program_c, route_symbol,
};
