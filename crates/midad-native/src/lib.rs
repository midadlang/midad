//! Native (Cranelift JIT + AOT) compilation for the statically typed subset of midad.
//! The interpreter stays the fallback for everything else.
//!
//! Subset v3: functions whose params and return type are `number`, `float`,
//! `boolean`, `string` or `void`; bodies may use let/const/set/return/if/while,
//! numeric/boolean/string literals, identifiers, unary -/!/not, binary
//! arithmetic/comparison/&&/||, string `+` (concat) and `==`/`!=`, `len(s)`,
//! and calls to other compiled functions.
//! No implicit int/float conversion (matches the language rule).
//! Anything outside the subset is reported as `NativeError::Unsupported` so
//! the caller can fall back to the interpreter.
//!
//! Strings are reference-counted heap blocks (see midad-rt). Literals live in
//! compiled data sections with refcount -1 (never freed). Codegen tracks
//! ownership per value: borrowed uses (idents, literals) are incref'd when
//! stored or passed on, owned temporaries (concat/call results) are decref'd
//! by their consumer when not stored.
#![deny(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{HashMap, HashSet};

/// The phase a long build is in, when a caller wants to say so. The CLI
/// installs a hook so its progress line can name the step; a library caller
/// leaves it empty and pays nothing.
static PHASE_HOOK: std::sync::OnceLock<fn(&'static str)> = std::sync::OnceLock::new();

/// Report the steps of a native build to `hook`. Set once per process.
pub fn set_phase_hook(hook: fn(&'static str)) {
    let _ = PHASE_HOOK.set(hook);
}

/// Name the step the build is in, if anyone is listening.
pub(crate) fn phase(name: &'static str) {
    if let Some(hook) = PHASE_HOOK.get() {
        hook(name);
    }
}

use cranelift_codegen::ir::{types, AbiParam, BlockArg, Function, InstBuilder, MemFlags, Signature};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::isa::CallConv;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};

pub mod c_backend;
pub mod native_sources;

use midad_core::ast::{HtmlTemplate, IfLetPat, BinOp, Expr, ExprKind, FunctionBlock, Program, Stmt, Type, UnOp};

// --- string runtime ---------------------------------------------------------
// Helpers and the arena live in the midad-rt crate so AOT executables can link
// the same code (libmidad_rt.a). Literals also live in compiled data sections.

use midad_rt::block_of;

static DATA_N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[derive(Debug, PartialEq)]
pub enum NativeError {
    /// A function uses something outside the supported subset.
    Unsupported(String),
    /// Cranelift or module failure.
    Backend(String),
    /// Asked to call a function that was not compiled.
    UnknownFunction(String),
}

impl std::fmt::Display for NativeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Each message is the reason on its own, and the caller says which
            // backend refused and what the build did about it. A prefix here
            // put "unsupported in native subset: " in front of messages that
            // already end "in native subset", and "native backend error: " in
            // front of a compiler error that names its own file and line.
            NativeError::Unsupported(m) | NativeError::Backend(m) => write!(f, "{m}"),
            NativeError::UnknownFunction(m) => write!(f, "unknown native function: {m}"),
        }
    }
}

impl std::error::Error for NativeError {}

/// A function's name as the source writes it.
///
/// A command compiles under a symbol name (`midad_cmd_remote`). A refusal that
/// asks someone to change their program has to name the function their program
/// has, so the compiled prefix never reaches a message.
fn source_name(name: &str) -> &str {
    // The whole-program entry is a name the compiler makes up for `exec`, not a
    // function anyone wrote, so it is left out of the message rather than shown.
    if name == "midad_program_main" {
        return "";
    }
    name.strip_prefix("midad_cmd_").unwrap_or(name)
}

/// Value carried through compilation: a Cranelift value plus its midad type.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ty {
    Int,
    Float,
    Bool,
    Str,
    /// Option with a string payload: the None value is the sentinel from
    /// midad_rt_opt_none(); Some(s) is the string block pointer itself.
    OptS,
    /// Option<number>: None is the shared sentinel; Some(n) is an
    /// midad_rt_box_i64 block holding the value.
    OptI,
    /// Option<float>: boxed f64 bits, same block layout as OptI.
    OptF,
    /// Option<boolean>: boxed 0/1, same block layout as OptI.
    OptB,
    /// List of numbers: an midad_rt_list block (locals only in native v1).
    ListI,
    /// List of strings: the same block layout, each slot holding a string
    /// block pointer the list owns one reference to.
    ListS,
    /// List of floats: the same block layout, each slot holding the f64 bit
    /// pattern, so length, decref and the list block are shared with ListI and
    /// only element reads and writes bitcast.
    ListF,
    /// Map with string keys and number values (locals only in native v1).
    MapS,
    /// Map with string keys and string values: the same block layout as MapS,
    /// each value slot holding a string block pointer the map owns one
    /// reference to. Its own type, because `get` has to answer a string and the
    /// release path has to free the values as well as the keys.
    MapStr,
    /// Result with a number Ok payload and a string Err: an midad_rt_res block.
    ResI,
    /// Result with a float Ok payload and a string Err.
    ResF,
    /// Result with a boolean Ok payload and a string Err.
    ResB,
    /// Result with string Ok payload and string Err.
    ResS,
    /// A result whose Ok payload type the backend was not told: `Err(x)` used
    /// where neither the expected parameter type nor the enclosing function's
    /// return type is a result. Every value of this type comes from `Err`, so
    /// the tag is always Err and the block is laid out like any other result;
    /// reading an Ok payload out of one is refused by name, because the type of
    /// that payload is genuinely unknown here.
    ResAny,
}

impl Ty {
    /// Pointer-with-refcount types managed by incref/decref.
    fn is_ptr(self) -> bool {
        matches!(
            self,
            Ty::Str
                | Ty::OptS
                | Ty::OptI
                | Ty::OptF
                | Ty::OptB
                | Ty::ListI
                | Ty::ListS
                | Ty::ListF
                | Ty::MapS
                | Ty::MapStr
                | Ty::ResI
                | Ty::ResF
                | Ty::ResB
                | Ty::ResS
                | Ty::ResAny
        )
    }
    /// Result types (tagged midad_rt_res blocks).
    fn is_res(self) -> bool {
        matches!(self, Ty::ResI | Ty::ResF | Ty::ResB | Ty::ResS | Ty::ResAny)
    }
    /// Option types (None sentinel or payload block).
    fn is_opt(self) -> bool {
        matches!(self, Ty::OptS | Ty::OptI | Ty::OptF | Ty::OptB)
    }
}

/// The option Ty carrying payload `p`.
fn opt_ty_of(p: Ty) -> Option<Ty> {
    Some(match p {
        Ty::Int => Ty::OptI,
        Ty::Float => Ty::OptF,
        Ty::Bool => Ty::OptB,
        Ty::Str => Ty::OptS,
        _ => return None,
    })
}

/// Resolved native return types: absent = not resolved yet / not native,
/// Some(None) = void, Some(Some(t)) = returns t.
type RetMap<'s> = HashMap<&'s str, Option<Ty>>;

/// The result Ty carrying Ok payload `p` (Err is always a string natively).
fn res_ty_of(p: Ty) -> Option<Ty> {
    Some(match p {
        Ty::Int => Ty::ResI,
        Ty::Float => Ty::ResF,
        Ty::Bool => Ty::ResB,
        Ty::Str => Ty::ResS,
        _ => return None,
    })
}

/// Classify a scalar expression's native type from literals, locals,
/// arithmetic, calls to resolved functions and `?` unwrapping. Used to
/// infer option payloads; unknown forms give None.
fn scalar_ty(e: &Expr<'_>, env: &HashMap<&str, Ty>, rets: &RetMap<'_>) -> Option<Ty> {
    match &e.kind {
        ExprKind::Int(_) => Some(Ty::Int),
        ExprKind::Float(_) => Some(Ty::Float),
        ExprKind::Bool(_) => Some(Ty::Bool),
        ExprKind::Str(_) => Some(Ty::Str),
        ExprKind::Ident(n) => env.get(n).copied(),
        ExprKind::Call(name, args) => {
            if *name == "unwrap_or" && args.len() == 2 {
                if let Some(t) = payload_ty(&args[0], env, rets) {
                    return Some(t);
                }
                return scalar_ty(&args[1], env, rets);
            }
            if *name == "str" && args.len() == 1 {
                return Some(Ty::Str);
            }
            // The conversions an `Ok(...)` payload is usually built from: without
            // them a result whose payload is an expression rather than a bare
            // variable was not in the native subset, so `Ok(int(text))` refused
            // while `let n = int(text); Ok(n)` compiled.
            if (*name == "int" || *name == "len") && args.len() == 1 {
                return Some(Ty::Int);
            }
            if *name == "float" && args.len() == 1 {
                return Some(Ty::Float);
            }
            if *name == "split" && args.len() == 2 {
                return Some(Ty::ListS);
            }
            if *name == "keys" && args.len() == 1 {
                return Some(Ty::ListS);
            }
            // A JSON string, whatever the argument's type: the formatting is the
            // runtime's, the choice of which formatter is the static type's.
            if *name == "json.stringify" && args.len() == 1 {
                return Some(Ty::Str);
            }
            if *name == "join" && args.len() == 2 {
                return Some(Ty::Str);
            }
            if *name == "idiv" && args.len() == 2 {
                return Some(Ty::Int);
            }
            match rets.get(name) {
                Some(Some(t)) if !t.is_ptr() => Some(*t),
                Some(Some(Ty::Str)) => Some(Ty::Str),
                _ => None,
            }
        }
        ExprKind::Try(inner) => payload_ty(inner, env, rets),
        ExprKind::Unary(UnOp::Neg, i) => scalar_ty(i, env, rets),
        ExprKind::Binary(op, l, r) => {
            use BinOp::*;
            match op {
                // `/` is real division, so an integer pair is a float here too.
                Div => match (scalar_ty(l, env, rets)?, scalar_ty(r, env, rets)?) {
                    (Ty::Int | Ty::Float, Ty::Int | Ty::Float) => Some(Ty::Float),
                    _ => None,
                },
                Add | Sub | Mul | Rem => {
                    let lt = scalar_ty(l, env, rets)?;
                    let rt_ = scalar_ty(r, env, rets)?;
                    match (lt, rt_) {
                        (Ty::Int, Ty::Int) => Some(Ty::Int),
                        (Ty::Float, Ty::Int | Ty::Float) | (Ty::Int, Ty::Float) => Some(Ty::Float),
                        _ => None,
                    }
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// The native type of an expression including block types (lists, maps,
/// options, results). Used to type `Err(...)` payloads; unknown forms give
/// None.
fn any_ty(e: &Expr<'_>, env: &HashMap<&str, Ty>, rets: &RetMap<'_>) -> Option<Ty> {
    if let Some(t) = scalar_ty(e, env, rets) {
        return Some(t);
    }
    match &e.kind {
        ExprKind::List(items) => Some(match items.first().map(|e| scalar_ty(e, env, rets)) {
            Some(Some(Ty::Str)) => Ty::ListS,
            Some(Some(Ty::Float)) => Ty::ListF,
            _ => Ty::ListI,
        }),
        ExprKind::Map(_) => Some(Ty::MapS),
        ExprKind::Call(name, args) if *name == "Some" && args.len() == 1 => {
            scalar_ty(&args[0], env, rets).and_then(opt_ty_of)
        }
        ExprKind::Call(name, _) => rets.get(name).and_then(|r| *r),
        ExprKind::Ident(n) => env.get(n).copied(),
        _ => None,
    }
}

/// The payload type of an option or result expression, when statically
/// known (for results this is the Ok payload; Err payloads are strings).
fn payload_ty(e: &Expr<'_>, env: &HashMap<&str, Ty>, rets: &RetMap<'_>) -> Option<Ty> {
    match &e.kind {
        ExprKind::Ident(n) => match env.get(n) {
            Some(t) if t.is_opt() || t.is_res() => Some(match t {
                Ty::OptS | Ty::ResS => Ty::Str,
                Ty::OptI | Ty::ResI => Ty::Int,
                Ty::OptF | Ty::ResF => Ty::Float,
                Ty::OptB | Ty::ResB => Ty::Bool,
                _ => return None,
            }),
            _ => None,
        },
        ExprKind::Call(name, args) => {
            if (*name == "Some" || *name == "Ok") && args.len() == 1 {
                return scalar_ty(&args[0], env, rets);
            }
            match rets.get(name) {
                Some(Some(t)) if t.is_opt() || t.is_res() => Some(match t {
                    Ty::OptS | Ty::ResS => Ty::Str,
                    Ty::OptI | Ty::ResI => Ty::Int,
                    Ty::OptF | Ty::ResF => Ty::Float,
                    Ty::OptB | Ty::ResB => Ty::Bool,
                    _ => return None,
                }),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Infer the payload type of a flat `option`- or `result`-returning
/// function from the `Some(...)`/`Ok(...)` values it returns. None when
/// unknown or mixed. Tracks let-bound locals and `if let` payloads so
/// `?` chains infer.
/// The payload type of an option/result type.
fn payload_of(t: Ty) -> Option<Ty> {
    match t {
        Ty::OptS | Ty::ResS => Some(Ty::Str),
        Ty::OptI | Ty::ResI => Some(Ty::Int),
        Ty::OptF | Ty::ResF => Some(Ty::Float),
        Ty::OptB | Ty::ResB => Some(Ty::Bool),
        _ => None,
    }
}

fn infer_ctor_payload<'s>(f: &FunctionBlock<'s>, params: &[Ty], rets: &RetMap<'s>, ctor: &str) -> Option<Ty> {
    fn collect<'s>(
        stmts: &[Stmt<'s>],
        env: &mut HashMap<&'s str, Ty>,
        renv: &mut HashMap<&'s str, Ty>,
        rets: &RetMap<'s>,
        ctor: &str,
        out: &mut Vec<Ty>,
    ) {
        // does a resolved callee return type pass this ctor's payload through?
        let passthrough = |t: Ty| -> Option<Ty> {
            let matches_kind = (ctor == "Some" && t.is_opt()) || (ctor == "Ok" && t.is_res());
            if matches_kind {
                payload_of(t)
            } else {
                None
            }
        };
        for st in stmts {
            match st {
                Stmt::Return { expr: Some(e), .. } => match &e.kind {
                    ExprKind::Call(name, args) if *name == ctor && args.len() == 1 => {
                        if let Some(t) = scalar_ty(&args[0], env, rets) {
                            out.push(t);
                        }
                    }
                    ExprKind::Call(name, _) => {
                        if let Some(Some(t)) = rets.get(name) {
                            if let Some(p) = passthrough(*t) {
                                out.push(p);
                            }
                        }
                    }
                    ExprKind::Ident(n) => {
                        if let Some(p) = renv.get(n) {
                            out.push(*p);
                        }
                    }
                    _ => {}
                },
                Stmt::Let { name, expr, .. } | Stmt::Set { name, expr, .. } => {
                    if let Some(t) = scalar_ty(expr, env, rets) {
                        env.insert(name, t);
                    }
                    if let ExprKind::Call(cn, _) = &expr.kind {
                        if let Some(Some(t)) = rets.get(cn) {
                            if let Some(p) = passthrough(*t) {
                                renv.insert(name, p);
                            }
                        }
                    }
                }
                Stmt::If { then, els, .. } => {
                    let mut e1 = env.clone();
                    let mut r1 = renv.clone();
                    collect(then, &mut e1, &mut r1, rets, ctor, out);
                    let mut e2 = env.clone();
                    let mut r2 = renv.clone();
                    collect(els, &mut e2, &mut r2, rets, ctor, out);
                }
                Stmt::IfLet { pat, name, expr, then, els, .. } => {
                    let mut e1 = env.clone();
                    let mut r1 = renv.clone();
                    match pat {
                        midad_core::ast::IfLetPat::Some | midad_core::ast::IfLetPat::Ok => {
                            if let Some(t) = payload_ty(expr, env, rets) {
                                e1.insert(name, t);
                            }
                        }
                        // Err bindings: string payload assumption (scalar Err
                        // flows are inferred by fn_err_ty instead)
                        midad_core::ast::IfLetPat::Err => {
                            e1.insert(name, Ty::Str);
                        }
                    }
                    collect(then, &mut e1, &mut r1, rets, ctor, out);
                    let mut e2 = env.clone();
                    let mut r2 = renv.clone();
                    collect(els, &mut e2, &mut r2, rets, ctor, out);
                }
                Stmt::While { body, .. } => {
                    let mut e1 = env.clone();
                    let mut r1 = renv.clone();
                    collect(body, &mut e1, &mut r1, rets, ctor, out);
                }
                _ => {}
            }
        }
    }
    let mut env: HashMap<&str, Ty> = f
        .params
        .iter()
        .zip(params.iter())
        .map(|((n, _), t)| (*n, *t))
        .collect();
    let mut renv: HashMap<&str, Ty> = f
        .params
        .iter()
        .zip(params.iter())
        .filter_map(|((n, _), t)| {
            let matches_kind = (ctor == "Some" && t.is_opt()) || (ctor == "Ok" && t.is_res());
            if matches_kind {
                payload_of(*t).map(|p| (*n, p))
            } else {
                None
            }
        })
        .collect();
    let mut found = Vec::new();
    collect(&f.body, &mut env, &mut renv, rets, ctor, &mut found);
    let first = *found.first()?;
    if found.iter().all(|t| *t == first) {
        Some(first)
    } else {
        None
    }
}

/// The native return type of a function, inferring option payloads.
fn fn_ret_ty<'s>(f: &FunctionBlock<'s>, params: &[Ty], rets: &RetMap<'s>) -> Option<Option<Ty>> {
    if f.ret == Type::Void {
        return Some(None);
    }
    if f.ret == Type::Opt {
        return infer_ctor_payload(f, params, rets, "Some").and_then(opt_ty_of).map(Some);
    }
    if f.ret == Type::Res {
        return infer_ctor_payload(f, params, rets, "Ok").and_then(res_ty_of).map(Some);
    }
    Ty::of(f.ret.clone()).map(Some)
}

/// Infer the Ok payload of a `result`-typed parameter. Sources, all of
/// which must agree:
/// - `unwrap_or(param, default)` defaults,
/// - uses of payload bindings (`let v = param?`, `if let Ok(v) = param`)
///   pinned by arithmetic, comparisons against literals, `len(v)`,
///   `unwrap_or(v, default)`, or `return v` under a scalar return
///   annotation.
///
/// No pins means no inference and the function stays interpreter-only.
fn infer_payload_param<'s>(
    f: &FunctionBlock<'s>,
    name: &str,
    env: &HashMap<&str, Ty>,
    rets: &RetMap<'s>,
    is_opt: bool,
) -> Option<Ty> {
    let pats: &[IfLetPat] = if is_opt {
        &[IfLetPat::Some]
    } else {
        &[IfLetPat::Ok]
    };
    let mut bindings = Vec::new();
    payload_bindings(&f.body, name, pats, &mut bindings);
    let mut names = vec![name.to_string()];
    names.extend(bindings);
    let mut found = Vec::new();
    pin_stmts(&f.body, &names, f.ret.clone(), env, rets, &mut found, false);
    let first = *found.first()?;
    if !found.iter().all(|t| *t == first) {
        return None;
    }
    if is_opt {
        opt_ty_of(first)
    } else {
        res_ty_of(first)
    }
}

/// Infer the Err payload type of a `result`-typed parameter from uses of its
/// `if let Err(e)` bindings. Defaults to a string payload when nothing pins
/// it; conflicting pins keep the function out of the native subset.
fn infer_param_err<'s>(
    f: &FunctionBlock<'s>,
    name: &str,
    env: &HashMap<&str, Ty>,
    rets: &RetMap<'s>,
) -> Option<Ty> {
    let mut bindings = Vec::new();
    payload_bindings(&f.body, name, &[IfLetPat::Err], &mut bindings);
    if bindings.is_empty() {
        return Some(Ty::Str);
    }
    let mut found = Vec::new();
    pin_stmts(&f.body, &bindings, f.ret.clone(), env, rets, &mut found, true);
    let first = match found.first() {
        Some(t) => *t,
        None => return Some(Ty::Str),
    };
    if found.iter().all(|t| *t == first) {
        Some(first)
    } else {
        None
    }
}

/// Names bound to a parameter's payload by `if let` patterns whose uses pin
/// the payload type.
fn payload_bindings(stmts: &[Stmt<'_>], param: &str, pats: &[IfLetPat], out: &mut Vec<String>) {
    for st in stmts {
        match st {
            Stmt::Let { name, expr, .. } => {
                if matches!(pats, [IfLetPat::Ok] | [IfLetPat::Some]) {
                    if let ExprKind::Try(inner) = &expr.kind {
                        if let ExprKind::Ident(n) = &inner.kind {
                            if *n == param {
                                out.push((*name).to_string());
                            }
                        }
                    }
                }
            }
            Stmt::IfLet { pat, name, expr, then, els, .. } => {
                if let ExprKind::Ident(n) = &expr.kind {
                    if *n == param && pats.contains(pat) {
                        out.push((*name).to_string());
                    }
                }
                payload_bindings(then, param, pats, out);
                payload_bindings(els, param, pats, out);
            }
            Stmt::If { then, els, .. } => {
                payload_bindings(then, param, pats, out);
                payload_bindings(els, param, pats, out);
            }
            Stmt::While { body, .. } => payload_bindings(body, param, pats, out),
            _ => {}
        }
    }
}

/// Pin a name's scalar type from one expression. In `for_err` mode the
/// name is an Err payload, where `len` and `unwrap_or` are ambiguous (both
/// lists and strings have a length; options and results both unwrap), so
/// only unambiguous pins apply and list/map uses pin their block type.
fn pin_expr(
    e: &Expr<'_>,
    names: &[String],
    env: &HashMap<&str, Ty>,
    rets: &RetMap<'_>,
    out: &mut Vec<Ty>,
    for_err: bool,
) {
    let is_name = |x: &Expr<'_>| matches!(&x.kind, ExprKind::Ident(n) if names.iter().any(|m| m == n));
    match &e.kind {
        ExprKind::Call(c, args) => {
            if !for_err && *c == "unwrap_or" && args.len() == 2 && is_name(&args[0]) {
                if let Some(t) = scalar_ty(&args[1], env, rets) {
                    out.push(t);
                }
            }
            if !for_err && *c == "len" && args.len() == 1 && is_name(&args[0]) {
                out.push(Ty::Str);
            }
            if for_err && matches!(*c, "at" | "push" | "set_at") && !args.is_empty() && is_name(&args[0]) {
                out.push(Ty::ListI);
            }
            if for_err && matches!(*c, "get" | "has" | "put") && !args.is_empty() && is_name(&args[0]) {
                out.push(Ty::MapS);
            }
            for a in args {
                pin_expr(a, names, env, rets, out, for_err);
            }
        }
        ExprKind::Binary(op, l, r) => {
            use BinOp::*;
            match op {
                Add | Sub | Mul | Div | Rem => {
                    if is_name(l) && !is_name(r) {
                        let t = scalar_ty(r, env, rets);
                        out.push(if t == Some(Ty::Float) { Ty::Float } else { Ty::Int });
                    }
                    if is_name(r) && !is_name(l) {
                        let t = scalar_ty(l, env, rets);
                        out.push(if t == Some(Ty::Float) { Ty::Float } else { Ty::Int });
                    }
                }
                Eq | Ne | Lt | Le | Gt | Ge => {
                    if is_name(l) {
                        if let Some(t @ (Ty::Int | Ty::Float | Ty::Str | Ty::Bool)) =
                            scalar_ty(r, env, rets)
                        {
                            out.push(t);
                        }
                    }
                    if is_name(r) {
                        if let Some(t @ (Ty::Int | Ty::Float | Ty::Str | Ty::Bool)) =
                            scalar_ty(l, env, rets)
                        {
                            out.push(t);
                        }
                    }
                }
                _ => {}
            }
            pin_expr(l, names, env, rets, out, for_err);
            pin_expr(r, names, env, rets, out, for_err);
        }
        ExprKind::List(items) => {
            for i in items {
                pin_expr(i, names, env, rets, out, for_err);
            }
        }
        ExprKind::Map(pairs) => {
            for (k, v) in pairs {
                pin_expr(k, names, env, rets, out, for_err);
                pin_expr(v, names, env, rets, out, for_err);
            }
        }
        ExprKind::Unary(_, i) => pin_expr(i, names, env, rets, out, for_err),
        ExprKind::Try(i) => pin_expr(i, names, env, rets, out, for_err),
        _ => {}
    }
}

fn pin_stmts(
    stmts: &[Stmt<'_>],
    names: &[String],
    ret: Type,
    env: &HashMap<&str, Ty>,
    rets: &RetMap<'_>,
    out: &mut Vec<Ty>,
    for_err: bool,
) {
    for st in stmts {
        match st {
            Stmt::Let { expr, .. } | Stmt::Set { expr, .. } | Stmt::Call { expr, .. } => {
                pin_expr(expr, names, env, rets, out, for_err)
            }
            Stmt::Return { expr: Some(e), .. } => {
                if let ExprKind::Ident(n) = &e.kind {
                    if names.iter().any(|m| m == n) {
                        if let Some(t @ (Ty::Int | Ty::Float | Ty::Str | Ty::Bool)) = Ty::of(ret.clone()) {
                            out.push(t);
                        }
                    }
                }
                pin_expr(e, names, env, rets, out, for_err);
            }
            Stmt::If { cond, then, els, .. } => {
                pin_expr(cond, names, env, rets, out, for_err);
                pin_stmts(then, names, ret.clone(), env, rets, out, for_err);
                pin_stmts(els, names, ret.clone(), env, rets, out, for_err);
            }
            Stmt::IfLet { expr, then, els, .. } => {
                pin_expr(expr, names, env, rets, out, for_err);
                pin_stmts(then, names, ret.clone(), env, rets, out, for_err);
                pin_stmts(els, names, ret.clone(), env, rets, out, for_err);
            }
            Stmt::While { cond, body, .. } => {
                pin_expr(cond, names, env, rets, out, for_err);
                pin_stmts(body, names, ret.clone(), env, rets, out, for_err);
            }
            _ => {}
        }
    }
}

/// Resolved native Err payload types per function.
type ErrMap<'s> = HashMap<&'s str, Ty>;

/// Resolved Err payload types per function parameter (parallel to ParamMap).
type ParamErrMap<'s> = HashMap<&'s str, Vec<Ty>>;

/// Infer a function's native Err payload type. Sources, all of which must
/// agree: `return Err(x)` payload types, `?` propagations from native
/// callees, and `return r` of a result-typed local. No sources defaults to a
/// string Err. Returns None while waiting on an unresolved callee or when
/// sources conflict (which keeps the function out of the native subset).
fn fn_err_ty<'s>(
    f: &FunctionBlock<'s>,
    params: &[Ty],
    param_errs: &[Ty],
    rets: &RetMap<'s>,
    errs: &ErrMap<'s>,
) -> Option<Ty> {
    fn collect_try<'e>(
        e: &Expr<'e>,
        rets: &RetMap<'_>,
        errs: &ErrMap<'_>,
        out: &mut Vec<Ty>,
        waiting: &mut bool,
    ) {
        match &e.kind {
            ExprKind::Try(inner) => {
                if let ExprKind::Call(cn, _) = &inner.kind {
                    match errs.get(cn) {
                        Some(t) => out.push(*t),
                        None => {
                            if matches!(rets.get(cn), Some(Some(t)) if t.is_res()) {
                                *waiting = true;
                            }
                        }
                    }
                }
                collect_try(inner, rets, errs, out, waiting);
            }
            ExprKind::Call(_, args) => {
                for a in args {
                    collect_try(a, rets, errs, out, waiting);
                }
            }
            ExprKind::List(items) => {
                for i in items {
                    collect_try(i, rets, errs, out, waiting);
                }
            }
            ExprKind::Map(pairs) => {
                for (k, v) in pairs {
                    collect_try(k, rets, errs, out, waiting);
                    collect_try(v, rets, errs, out, waiting);
                }
            }
            ExprKind::Unary(_, i) => collect_try(i, rets, errs, out, waiting),
            ExprKind::Binary(_, l, r) => {
                collect_try(l, rets, errs, out, waiting);
                collect_try(r, rets, errs, out, waiting);
            }
            _ => {}
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn walk<'e>(
        stmts: &[Stmt<'e>],
        env: &mut HashMap<&'e str, Ty>,
        eenv: &mut HashMap<&'e str, Ty>,
        rets: &RetMap<'e>,
        errs: &ErrMap<'e>,
        out: &mut Vec<Ty>,
        waiting: &mut bool,
        unknown_opt: &mut bool,
    ) {
        for st in stmts {
            match st {
                Stmt::Return { expr: Some(e), .. } => {
                    match &e.kind {
                        ExprKind::Call(name, args) if *name == "Err" && args.len() == 1 => {
                            match any_ty(&args[0], env, rets) {
                                Some(t) => out.push(t),
                                None => {
                                    if matches!(args[0].kind, ExprKind::OptNone) {
                                        // a bare None names no payload type; it
                                        // agrees with any option-typed sibling
                                        *unknown_opt = true;
                                    } else {
                                        *waiting = true;
                                    }
                                }
                            }
                        }
                        ExprKind::Call(cn, _) => {
                            match errs.get(cn) {
                                Some(t) => out.push(*t),
                                None => {
                                    if matches!(rets.get(cn), Some(Some(t)) if t.is_res()) {
                                        *waiting = true;
                                    }
                                }
                            }
                        }
                        ExprKind::Ident(n) => {
                            if let Some(t) = eenv.get(n) {
                                out.push(*t);
                            }
                        }
                        _ => {}
                    }
                    collect_try(e, rets, errs, out, waiting);
                }
                Stmt::Let { name, expr, .. } | Stmt::Set { name, expr, .. } => {
                    if let Some(t) = any_ty(expr, env, rets) {
                        env.insert(name, t);
                    }
                    match &expr.kind {
                        ExprKind::Call(cn, args) if *cn == "Err" && args.len() == 1 => {
                            if let Some(t) = any_ty(&args[0], env, rets) {
                                eenv.insert(name, t);
                            }
                        }
                        ExprKind::Call(cn, _) => {
                            if let Some(t) = errs.get(cn) {
                                eenv.insert(name, *t);
                            } else if matches!(rets.get(cn), Some(Some(t)) if t.is_res()) {
                                *waiting = true;
                            }
                        }
                        ExprKind::Try(inner) => {
                            if let ExprKind::Ident(src) = &inner.kind {
                                if let Some(t) = eenv.get(src).copied() {
                                    eenv.insert(name, t);
                                }
                            }
                        }
                        _ => {}
                    }
                    collect_try(expr, rets, errs, out, waiting);
                }
                Stmt::Call { expr, .. } => collect_try(expr, rets, errs, out, waiting),
                Stmt::If { cond, then, els, .. } => {
                    collect_try(cond, rets, errs, out, waiting);
                    let mut e1 = env.clone();
                    let mut r1 = eenv.clone();
                    walk(then, &mut e1, &mut r1, rets, errs, out, waiting, unknown_opt);
                    let mut e2 = env.clone();
                    let mut r2 = eenv.clone();
                    walk(els, &mut e2, &mut r2, rets, errs, out, waiting, unknown_opt);
                }
                Stmt::IfLet { pat, name, expr, then, els, .. } => {
                    collect_try(expr, rets, errs, out, waiting);
                    let mut e1 = env.clone();
                    let mut r1 = eenv.clone();
                    if matches!(pat, IfLetPat::Err) {
                        let t = match &expr.kind {
                            ExprKind::Ident(n) => r1.get(n).copied(),
                            ExprKind::Call(cn, _) => errs.get(cn).copied(),
                            _ => None,
                        };
                        if let Some(t) = t {
                            e1.insert(name, t);
                        }
                    }
                    walk(then, &mut e1, &mut r1, rets, errs, out, waiting, unknown_opt);
                    let mut e2 = env.clone();
                    let mut r2 = eenv.clone();
                    walk(els, &mut e2, &mut r2, rets, errs, out, waiting, unknown_opt);
                }
                Stmt::While { cond, body, .. } => {
                    collect_try(cond, rets, errs, out, waiting);
                    let mut e1 = env.clone();
                    let mut r1 = eenv.clone();
                    walk(body, &mut e1, &mut r1, rets, errs, out, waiting, unknown_opt);
                }
                _ => {}
            }
        }
    }
    let mut env: HashMap<&str, Ty> = f
        .params
        .iter()
        .zip(params.iter())
        .map(|((n, _), t)| (*n, *t))
        .collect();
    let mut eenv: HashMap<&str, Ty> = f
        .params
        .iter()
        .zip(params.iter().zip(param_errs.iter()))
        .filter_map(|((n, _), (t, e))| {
            if t.is_res() {
                Some((*n, *e))
            } else {
                None
            }
        })
        .collect();
    let mut found = Vec::new();
    let mut waiting = false;
    let mut unknown_opt = false;
    walk(&f.body, &mut env, &mut eenv, rets, errs, &mut found, &mut waiting, &mut unknown_opt);
    if waiting {
        return None;
    }
    let first = match found.first() {
        Some(t) => *t,
        None => {
            // an option payload of unknown type cannot be bound natively
            return if unknown_opt { None } else { Some(Ty::Str) };
        }
    };
    if !matches!(
        first,
        Ty::Str | Ty::Int | Ty::Float | Ty::Bool | Ty::ListI | Ty::MapS
            | Ty::OptS | Ty::OptI | Ty::OptF | Ty::OptB
    ) {
        return None;
    }
    if unknown_opt && !first.is_opt() {
        return None;
    }
    if found.iter().all(|t| *t == first) {
        Some(first)
    } else {
        None
    }
}

/// Resolve a function's native parameter types: annotated scalars, lists and
/// maps directly; `result` parameters by inference from their unwrap sites.
fn resolve_params<'s>(
    f: &FunctionBlock<'s>,
    rets: &RetMap<'s>,
) -> Option<(Vec<Ty>, Vec<Ty>)> {
    let mut out: Vec<Option<Ty>> = f.params.iter().map(|(_, t)| Ty::of(t.clone())).collect();
    // scalar params known so far feed default-type inference
    let env: HashMap<&str, Ty> = f
        .params
        .iter()
        .zip(out.iter())
        .filter_map(|((n, _), t)| t.map(|t| (*n, t)))
        .collect();
    for ((name, t), slot) in f.params.iter().zip(out.iter_mut()) {
        if slot.is_some() {
            continue;
        }
        if *t == Type::Res {
            *slot = infer_payload_param(f, name, &env, rets, false);
        } else if *t == Type::Opt {
            *slot = infer_payload_param(f, name, &env, rets, true);
        }
    }
    let types: Vec<Ty> = out.into_iter().collect::<Option<Vec<Ty>>>()?;
    let mut err_types = Vec::with_capacity(f.params.len());
    for ((name, _), t) in f.params.iter().zip(types.iter()) {
        if t.is_res() {
            err_types.push(infer_param_err(f, name, &env, rets)?);
        } else {
            err_types.push(Ty::Str);
        }
    }
    Some((types, err_types))
}

/// Resolved native parameter types per function.
type ParamMap<'s> = HashMap<&'s str, Vec<Ty>>;

/// Resolve every function's native parameter and return types with a
/// fixpoint, so cross-function option/result payloads and `?` chains infer.
fn resolve_all<'s>(program: &Program<'s>) -> (RetMap<'s>, ParamMap<'s>, ErrMap<'s>, ParamErrMap<'s>) {
    let mut rets: RetMap<'s> = HashMap::new();
    let mut params: ParamMap<'s> = HashMap::new();
    let mut errs: ErrMap<'s> = HashMap::new();
    let mut param_errs: ParamErrMap<'s> = HashMap::new();
    loop {
        let mut progress = false;
        for f in &program.functions {
            if !params.contains_key(f.name) {
                if let Some((ps, pe)) = resolve_params(f, &rets) {
                    params.insert(f.name, ps);
                    param_errs.insert(f.name, pe);
                    progress = true;
                }
            }
            let ps = match params.get(f.name) {
                Some(ps) => ps,
                None => continue,
            };
            if !rets.contains_key(f.name) {
                if let Some(r) = fn_ret_ty(f, ps, &rets) {
                    rets.insert(f.name, r);
                    progress = true;
                }
            }
            if rets.contains_key(f.name) && !errs.contains_key(f.name) {
                let pe = match param_errs.get(f.name) {
                    Some(pe) => pe,
                    None => continue,
                };
                if let Some(e) = fn_err_ty(f, ps, pe, &rets, &errs) {
                    errs.insert(f.name, e);
                    progress = true;
                }
            }
        }
        if !progress {
            break;
        }
    }
    (rets, params, errs, param_errs)
}

impl Ty {
    fn of(t: Type) -> Option<Ty> {
        match t {
            Type::Int => Some(Ty::Int),
            Type::Float => Some(Ty::Float),
            Type::Bool => Some(Ty::Bool),
            Type::Str => Some(Ty::Str),
            Type::List => Some(Ty::ListI),
            Type::Map => Some(Ty::MapS),
            _ => None,
        }
    }
    fn cl(self) -> cranelift_codegen::ir::Type {
        match self {
            Ty::Int => types::I64,
            Ty::Float => types::F64,
            Ty::Bool => types::I8,
            Ty::Str | Ty::OptS | Ty::OptI | Ty::OptF | Ty::OptB | Ty::ListI | Ty::ListS | Ty::ListF | Ty::MapS | Ty::MapStr | Ty::ResI | Ty::ResF | Ty::ResB | Ty::ResS | Ty::ResAny => types::I64, // block pointer / option sentinel / list / map / result block
        }
    }
}

#[derive(Clone, Copy)]
struct V {
    val: cranelift_codegen::ir::Value,
    ty: Ty,
    /// For Str: true when this value owns a fresh reference (concat/call
    /// result) that its consumer must store, return, or decref.
    owned: bool,
}

impl V {
    fn plain(val: cranelift_codegen::ir::Value, ty: Ty) -> V {
        V { val, ty, owned: false }
    }
}

/// True when a function is inside the statically typed scalar subset,
/// ignoring cross-function inference (a conservative single-function check).
pub fn is_native_subset(f: &FunctionBlock<'_>) -> bool {
    let ps: Vec<Ty> = f.params.iter().filter_map(|(_, t)| Ty::of(t.clone())).collect();
    ps.len() == f.params.len() && fn_ret_ty(f, &ps, &HashMap::new()).is_some()
}

/// True when a function is in the native subset under resolved type maps.
fn native_with(
    rets: &RetMap<'_>,
    params: &ParamMap<'_>,
    errs: &ErrMap<'_>,
    f: &FunctionBlock<'_>,
) -> bool {
    rets.contains_key(f.name) && params.contains_key(f.name) && errs.contains_key(f.name)
}

pub struct FuncSig {
    id: FuncId,
    pub params: Vec<Ty>,
    pub ret: Option<Ty>, // None = void
    /// Err payload type when `ret` is a result type.
    pub ret_err: Option<Ty>,
    /// Err payload type per result-typed parameter (None otherwise).
    pub param_errs: Vec<Option<Ty>>,
}

/// The Err payload of a result crossing the JIT boundary: a string or a
/// scalar. `Err("msg".into())` keeps working through `From<&str>`.
#[derive(Debug, Clone, PartialEq)]
pub enum ErrVal {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    List(Vec<i64>),
    Map(Vec<(String, i64)>),
    OptInt(Option<i64>),
    OptFloat(Option<f64>),
    OptBool(Option<bool>),
    OptStr(Option<String>),
}

impl From<&str> for ErrVal {
    fn from(s: &str) -> Self {
        ErrVal::Str(s.to_string())
    }
}

impl From<String> for ErrVal {
    fn from(s: String) -> Self {
        ErrVal::Str(s)
    }
}

/// A JIT-compiled set of scalar functions from one program.
pub struct Jit {
    module: JITModule,
    funcs: HashMap<String, FuncSig>,
}

/// Runtime helper functions the compiled code can call.
#[derive(Clone, Copy)]
struct Helpers {
    concat: FuncId,
    strlen: FuncId,
    streq: FuncId,
    str_cmp: FuncId,
    int_to_str: FuncId,
    float_to_str: FuncId,
    float_fixed: FuncId,
    buf_new: FuncId,
    buf_put: FuncId,
    buf_put_escaped: FuncId,
    buf_done: FuncId,
    /// A float as JSON writes one (the fraction kept, `null` for a non-finite).
    json_float: FuncId,
    /// A string as JSON writes one: quoted and escaped, one block.
    json_string: FuncId,
    /// A list of numbers as JSON text: `[1,2,3]`, one block.
    json_list_int: FuncId,
    /// A list of floats as JSON text: `[1.5,2.0]`.
    json_list_float: FuncId,
    /// A list of strings as JSON text: `["a","b"]`.
    json_list_str: FuncId,
    /// A map of string keys to numbers as JSON text: `{"a":1}`.
    json_map_s: FuncId,
    /// A map of string keys to strings as JSON text: `{"x":"y"}`.
    json_map_str: FuncId,
    /// An option as JSON text: `null` or the payload, one helper per payload type.
    json_opt_str: FuncId,
    json_opt_int: FuncId,
    json_opt_float: FuncId,
    json_opt_bool: FuncId,
    /// A result as JSON text: its Ok or Err payload, one helper per payload type.
    json_res_str: FuncId,
    json_res_int: FuncId,
    json_res_float: FuncId,
    json_res_bool: FuncId,
    bool_to_str: FuncId,
    incref: FuncId,
    decref: FuncId,
    empty: FuncId,
    read_file: FuncId,
    write_file: FuncId,
    db_open: FuncId,
    db_close: FuncId,
    db_exec: FuncId,
    db_exec_args: FuncId,
    db_begin: FuncId,
    db_commit: FuncId,
    db_rollback: FuncId,
    http_get: FuncId,
    http_post: FuncId,
    json_get: FuncId,
    div_zero: FuncId,
    depth_enter: FuncId,
    depth_leave: FuncId,
    overflow: FuncId,
    opt_none: FuncId,
    opt_is_some: FuncId,
    opt_unwrap_or: FuncId,
    box_i64: FuncId,
    box_value: FuncId,
    opt_unwrap_or_i64: FuncId,
    list_new: FuncId,
    list_push: FuncId,
    list_set: FuncId,
    list_len: FuncId,
    list_at: FuncId,
    list_at_or: FuncId,
    split: FuncId,
    join: FuncId,
    starts_with: FuncId,
    ends_with: FuncId,
    lines: FuncId,
    url_encode: FuncId,
    url_decode: FuncId,
    contains: FuncId,
    trim: FuncId,
    upper: FuncId,
    lower: FuncId,
    replace: FuncId,
    substr: FuncId,
    chars: FuncId,
    abs_i64: FuncId,
    abs_f64: FuncId,
    min_i64: FuncId,
    max_i64: FuncId,
    min_f64: FuncId,
    max_f64: FuncId,
    round_i64: FuncId,
    floor_i64: FuncId,
    ceil_i64: FuncId,
    sha256_hex: FuncId,
    hmac_sha256_hex: FuncId,
    str_list_decref: FuncId,
    map_keys: FuncId,
    map_new: FuncId,
    map_put: FuncId,
    map_del: FuncId,
    map_get: FuncId,
    map_get_opt: FuncId,
    map_has: FuncId,
    map_len: FuncId,
    map_decref: FuncId,
    map_decref_str: FuncId,
    res_ok_i64: FuncId,
    res_ok_str: FuncId,
    res_err: FuncId,
    res_err_scalar: FuncId,
    res_err_list: FuncId,
    res_err_map: FuncId,
    res_err_opt: FuncId,
    res_is_err: FuncId,
    res_payload: FuncId,
    res_unwrap_or_i64: FuncId,
    res_unwrap_or_str: FuncId,
    res_decref: FuncId,
    print_i64: FuncId,
    print_f64: FuncId,
    print_bool: FuncId,
    print_str: FuncId,
    print_list: FuncId,
    print_f64_list: FuncId,
    print_map: FuncId,
    parse_int: FuncId,
    float_to_int: FuncId,
}

/// Return value from a native call.
#[derive(Debug, Clone, PartialEq)]
pub enum Ret {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    OptInt(Option<i64>),
    OptFloat(Option<f64>),
    OptBool(Option<bool>),
    OptStr(Option<String>),
    ResInt(Result<i64, ErrVal>),
    ResFloat(Result<f64, ErrVal>),
    ResBool(Result<bool, ErrVal>),
    ResStr(Result<String, ErrVal>),
    List(Vec<i64>),
    StrList(Vec<String>),
    Map(Vec<(String, i64)>),
    Void,
}

impl Jit {
    /// Call a compiled function by name. Trapping code (e.g. integer division
    /// by zero) traps the process for now; the interpreter handles those
    /// checks, so keep native calls to validated hot paths.
    /// Call a compiled function through the JIT shim.
    ///
    /// # Safety contract
    ///
    /// The shim transmutes a code pointer to a Rust `fn` pointer, so it may
    /// only call a function whose exact signature it knows:
    ///
    /// - the callee was compiled by `compile_object`, which rejects anything
    ///   outside the native subset;
    /// - the arity is at most 3 (checked below) and matches `sig.params`;
    /// - float parameters are rejected before the call;
    /// - strings are passed as owned blocks and the shim releases what the
    ///   callee returns once it has copied the bytes out.
    pub fn call(&mut self, name: &str, args: &[Ret]) -> Result<Ret, NativeError> {
        let sig = self
            .funcs
            .get(name)
            .ok_or_else(|| NativeError::UnknownFunction(name.to_string()))?;
        if args.len() != sig.params.len() {
            return Err(NativeError::Unsupported(format!(
                "arity mismatch calling {name}: want {}, got {}",
                sig.params.len(),
                args.len()
            )));
        }
        for (i, (a, want)) in args.iter().zip(&sig.params).enumerate() {
            let ok = matches!(
                (a, want),
                (Ret::Int(_), Ty::Int)
                    | (Ret::Float(_), Ty::Float)
                    | (Ret::Bool(_), Ty::Bool)
                    | (Ret::Str(_), Ty::Str)
                    | (Ret::List(_), Ty::ListI)
                    | (Ret::StrList(_), Ty::ListS)
                    | (Ret::Map(_), Ty::MapS)
                    | (Ret::ResInt(_), Ty::ResI)
                    | (Ret::ResFloat(_), Ty::ResF)
                    | (Ret::ResBool(_), Ty::ResB)
                    | (Ret::ResStr(_), Ty::ResS)
                    | (Ret::OptInt(_), Ty::OptI)
                    | (Ret::OptFloat(_), Ty::OptF)
                    | (Ret::OptBool(_), Ty::OptB)
                    | (Ret::OptStr(_), Ty::OptS)
            );
            if !ok {
                return Err(NativeError::Unsupported(format!(
                    "type mismatch calling {name}: expected {want:?}, got {a:?}"
                )));
            }
            if want.is_res() {
                if let Some(Some(want_err)) = sig.param_errs.get(i) {
                    if let Some(got) = ret_err_val(a).and_then(err_val_ty) {
                        if got != *want_err {
                            return Err(NativeError::Unsupported(format!(
                                "Err payload mismatch calling {name}: expected {want_err:?}, got {got:?}"
                            )));
                        }
                    }
                }
            }
        }
        let ptr = self.module.get_finalized_function(sig.id);
        let ints: Vec<i64> = args
            .iter()
            .map(|a| match a {
                Ret::Int(v) => *v,
                Ret::Float(v) => v.to_bits() as i64,
                Ret::Bool(v) => i64::from(*v),
                Ret::Str(v) => midad_rt::str_new(v.as_bytes()),
                Ret::Void => 0,
                // scalar options are boxed payloads or the shared None sentinel
                Ret::OptInt(o) => match o {
                    Some(v) => midad_rt::midad_rt_box_i64(*v),
                    None => midad_rt::midad_rt_opt_none(),
                },
                Ret::OptFloat(o) => match o {
                    Some(v) => midad_rt::midad_rt_box_i64(v.to_bits() as i64),
                    None => midad_rt::midad_rt_opt_none(),
                },
                Ret::OptBool(o) => match o {
                    Some(v) => midad_rt::midad_rt_box_i64(i64::from(*v)),
                    None => midad_rt::midad_rt_opt_none(),
                },
                Ret::OptStr(o) => match o {
                    Some(v) => midad_rt::str_new(v.as_bytes()),
                    None => midad_rt::midad_rt_opt_none(),
                },
                // a list-of-strings argument becomes an owned list block whose
                // elements are owned by the list, as the callee expects
                Ret::StrList(items) => {
                    let mut l = midad_rt::midad_rt_list_new();
                    for v in items {
                        let e = midad_rt::str_new(v.as_bytes());
                        let n = midad_rt::midad_rt_list_push(l, e);
                        midad_rt::midad_rt_str_decref(l);
                        midad_rt::midad_rt_str_decref(e);
                        l = n;
                    }
                    l
                }
                // result arguments become result blocks; the callee owns them
                Ret::ResInt(r) => match r {
                    Ok(v) => midad_rt::midad_rt_res_ok_i64(*v),
                    Err(e) => err_to_block(e),
                },
                Ret::ResFloat(r) => match r {
                    Ok(v) => midad_rt::midad_rt_res_ok_i64(v.to_bits() as i64),
                    Err(e) => err_to_block(e),
                },
                Ret::ResBool(r) => match r {
                    Ok(v) => midad_rt::midad_rt_res_ok_i64(i64::from(*v)),
                    Err(e) => err_to_block(e),
                },
                Ret::ResStr(r) => match r {
                    Ok(v) => {
                        let vs = midad_rt::str_new(v.as_bytes());
                        midad_rt::midad_rt_res_ok_str(vs)
                    }
                    Err(e) => err_to_block(e),
                },
                Ret::List(items) => {
                    // the callee owns its parameters, so hand over one owned block
                    let mut l = midad_rt::midad_rt_list_new();
                    for v in items {
                        let n = midad_rt::midad_rt_list_push(l, *v);
                        midad_rt::midad_rt_str_decref(l);
                        l = n;
                    }
                    l
                }
                Ret::Map(entries) => {
                    let mut m = midad_rt::midad_rt_map_new();
                    for (k, v) in entries {
                        let ks = midad_rt::str_new(k.as_bytes());
                        let n = midad_rt::midad_rt_map_put(m, ks, *v);
                        midad_rt::midad_rt_str_decref(ks);
                        midad_rt::midad_rt_map_decref(m);
                        m = n;
                    }
                    m
                }
            })
            .collect();
        if sig.params.contains(&Ty::Float) {
            return Err(NativeError::Unsupported(
                "calling functions with float parameters is not supported by the JIT shim yet; \
                 floats can be computed and returned, or used inside compiled code"
                    .to_string(),
            ));
        }
        if ints.len() > 3 {
            return Err(NativeError::Unsupported(format!(
                "native calls support at most 3 args for now, got {}",
                ints.len()
            )));
        }
        // One dispatch on (return type, arity); integer args only.
        Ok(match (sig.ret, ints.len()) {
            (None, 0) => unsafe { let f: fn() = std::mem::transmute(ptr); f(); Ret::Void },
            (None, 1) => unsafe { let f: fn(i64) = std::mem::transmute(ptr); f(ints[0]); Ret::Void },
            (None, 2) => unsafe { let f: fn(i64, i64) = std::mem::transmute(ptr); f(ints[0], ints[1]); Ret::Void },
            (None, _) => unsafe { let f: fn(i64, i64, i64) = std::mem::transmute(ptr); f(ints[0], ints[1], ints[2]); Ret::Void },
            (Some(Ty::Int), 0) => Ret::Int(unsafe { let f: fn() -> i64 = std::mem::transmute(ptr); f() }),
            (Some(Ty::Int), 1) => Ret::Int(unsafe { let f: fn(i64) -> i64 = std::mem::transmute(ptr); f(ints[0]) }),
            (Some(Ty::Int), 2) => Ret::Int(unsafe { let f: fn(i64, i64) -> i64 = std::mem::transmute(ptr); f(ints[0], ints[1]) }),
            (Some(Ty::Int), _) => Ret::Int(unsafe { let f: fn(i64, i64, i64) -> i64 = std::mem::transmute(ptr); f(ints[0], ints[1], ints[2]) }),
            (Some(Ty::Bool), 0) => Ret::Bool(unsafe { let f: fn() -> i8 = std::mem::transmute(ptr); f() } != 0),
            (Some(Ty::Bool), 1) => Ret::Bool(unsafe { let f: fn(i64) -> i8 = std::mem::transmute(ptr); f(ints[0]) } != 0),
            (Some(Ty::Bool), 2) => Ret::Bool(unsafe { let f: fn(i64, i64) -> i8 = std::mem::transmute(ptr); f(ints[0], ints[1]) } != 0),
            (Some(Ty::Bool), _) => Ret::Bool(unsafe { let f: fn(i64, i64, i64) -> i8 = std::mem::transmute(ptr); f(ints[0], ints[1], ints[2]) } != 0),
            (Some(Ty::Float), 0) => Ret::Float(unsafe { let f: fn() -> f64 = std::mem::transmute(ptr); f() }),
            (Some(Ty::Float), 1) => Ret::Float(unsafe { let f: fn(i64) -> f64 = std::mem::transmute(ptr); f(ints[0]) }),
            (Some(Ty::Float), 2) => Ret::Float(unsafe { let f: fn(i64, i64) -> f64 = std::mem::transmute(ptr); f(ints[0], ints[1]) }),
            (Some(Ty::Float), _) => Ret::Float(unsafe { let f: fn(i64, i64, i64) -> f64 = std::mem::transmute(ptr); f(ints[0], ints[1], ints[2]) }),
            (Some(Ty::Str), _) => {
                // SAFETY: arity > 3 is rejected above and the callee was
                // compiled with this exact signature; the returned block is
                // owned by us, so it is copied out and released here.
                let r = unsafe { call_any(ptr, &ints) };
                let s = unsafe { String::from_utf8_lossy(midad_rt::block_bytes(r)).into_owned() };
                midad_rt::midad_rt_str_decref(r);
                Ret::Str(s)
            }
            (Some(Ty::ListS), _) => {
                // SAFETY: same contract as the Str arm; every element is a
                // string block owned by the list, copied out before the list
                // (and with it the elements) is released.
                let r = unsafe { call_any(ptr, &ints) };
                let n = midad_rt::midad_rt_list_len(r);
                let mut items = Vec::with_capacity(n as usize);
                for i in 0..n {
                    let e = midad_rt::midad_rt_list_at(r, i);
                    items.push(String::from_utf8_lossy(unsafe { midad_rt::block_bytes(e) }).into_owned());
                }
                midad_rt::midad_rt_str_list_decref(r);
                Ret::StrList(items)
            }
            (Some(Ty::OptS), _) => {
                let r = unsafe { call_any(ptr, &ints) };
                if r == midad_rt::midad_rt_opt_none() {
                    Ret::OptStr(None)
                } else {
                    let v = unsafe { String::from_utf8_lossy(midad_rt::block_bytes(r)).into_owned() };
                    midad_rt::midad_rt_str_decref(r);
                    Ret::OptStr(Some(v))
                }
            }
            (Some(Ty::ListF), _) => {
                return Err(NativeError::Unsupported(
                    "a native function returning a list of floats is not callable from Rust yet"
                        .into(),
                ))
            }
            (Some(Ty::ListI), _) => {
                let r = unsafe { call_any(ptr, &ints) };
                let n = midad_rt::midad_rt_list_len(r);
                let items: Vec<i64> = (0..n).map(|i| midad_rt::midad_rt_list_at(r, i)).collect();
                // the shared decref frees list blocks
                midad_rt::midad_rt_str_decref(r);
                Ret::List(items)
            }
            (Some(Ty::MapStr), _) => {
                return Err(NativeError::Unsupported(
                    "a host function cannot answer a map of strings yet".into(),
                ))
            }
            (Some(Ty::MapS), _) => {
                let r = unsafe { call_any(ptr, &ints) };
                let n = midad_rt::midad_rt_map_len(r);
                let mut entries = Vec::new();
                for i in 0..n {
                    let k = midad_rt::midad_rt_map_key_at(r, i);
                    let v = midad_rt::midad_rt_map_val_at(r, i);
                    entries.push((unsafe { String::from_utf8_lossy(midad_rt::block_bytes(k)).into_owned() }, v));
                }
                midad_rt::midad_rt_map_decref(r);
                // the map stores entries in hash order; sort so the value that
                // crosses back matches the interpreter's BTreeMap order
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                Ret::Map(entries)
            }
            // A result whose Ok payload type is unknown cannot be the return
            // type of a call: every function's return type is declared.
            (Some(Ty::ResAny), _) => {
                return Err(NativeError::Backend(
                    "a native call returned a result whose Ok payload type is unknown".into(),
                ))
            }
            (Some(t @ (Ty::ResI | Ty::ResF | Ty::ResB | Ty::ResS)), _) => {
                let r = unsafe { call_any(ptr, &ints) };
                let tag = midad_rt::midad_rt_res_tag(r);
                let payload = midad_rt::midad_rt_res_payload(r);
                // copy any string payload before releasing the result block
                let s_copy = if tag == 1 || tag == 2 {
                    Some(unsafe { String::from_utf8_lossy(midad_rt::block_bytes(payload)).into_owned() })
                } else {
                    None
                };
                let list_copy = if tag == 4 {
                    let n = midad_rt::midad_rt_list_len(payload);
                    Some((0..n).map(|i| midad_rt::midad_rt_list_at(payload, i)).collect::<Vec<i64>>())
                } else {
                    None
                };
                let map_copy = if tag == 5 {
                    let n = midad_rt::midad_rt_map_len(payload);
                    let mut entries = Vec::new();
                    for i in 0..n {
                        let k = midad_rt::midad_rt_map_key_at(payload, i);
                        let v = midad_rt::midad_rt_map_val_at(payload, i);
                        entries.push((
                            unsafe { String::from_utf8_lossy(midad_rt::block_bytes(k)).into_owned() },
                            v,
                        ));
                    }
                    // hash order -> sorted, to match the interpreter's BTreeMap
                    entries.sort_by(|a: &(String, i64), b: &(String, i64)| a.0.cmp(&b.0));
                    Some(entries)
                } else {
                    None
                };
                // an option payload is the None sentinel or a boxed scalar /
                // string block; copy it before releasing the result
                let opt_copy: Option<Option<ErrVal>> = if tag == 6 {
                    if payload == midad_rt::midad_rt_opt_none() {
                        Some(None)
                    } else {
                        let inner = match sig.ret_err {
                            Some(Ty::OptS) => ErrVal::OptStr(Some(unsafe {
                                String::from_utf8_lossy(midad_rt::block_bytes(payload)).into_owned()
                            })),
                            Some(Ty::OptF) => ErrVal::OptFloat(Some(f64::from_bits(
                                midad_rt::midad_rt_box_value(payload) as u64,
                            ))),
                            Some(Ty::OptB) => {
                                ErrVal::OptBool(Some(midad_rt::midad_rt_box_value(payload) != 0))
                            }
                            _ => ErrVal::OptInt(Some(midad_rt::midad_rt_box_value(payload))),
                        };
                        Some(Some(inner))
                    }
                } else {
                    None
                };
                midad_rt::midad_rt_res_decref(r);
                let err_scalar = match sig.ret_err {
                    Some(Ty::Float) => ErrVal::Float(f64::from_bits(payload as u64)),
                    Some(Ty::Bool) => ErrVal::Bool(payload != 0),
                    _ => ErrVal::Int(payload),
                };
                let wrap_err = |e: ErrVal| match t {
                    Ty::ResI => Ret::ResInt(Err(e)),
                    Ty::ResF => Ret::ResFloat(Err(e)),
                    Ty::ResB => Ret::ResBool(Err(e)),
                    _ => Ret::ResStr(Err(e)),
                };
                match (tag, s_copy) {
                    (0, _) => match t {
                        Ty::ResI => Ret::ResInt(Ok(payload)),
                        Ty::ResF => Ret::ResFloat(Ok(f64::from_bits(payload as u64))),
                        Ty::ResB => Ret::ResBool(Ok(payload != 0)),
                        _ => return Err(NativeError::Backend("scalar Ok on string result".into())),
                    },
                    (1, Some(v)) => Ret::ResStr(Ok(v)),
                    (2, Some(m)) => match t {
                        Ty::ResI => Ret::ResInt(Err(ErrVal::Str(m))),
                        Ty::ResF => Ret::ResFloat(Err(ErrVal::Str(m))),
                        Ty::ResB => Ret::ResBool(Err(ErrVal::Str(m))),
                        _ => Ret::ResStr(Err(ErrVal::Str(m))),
                    },
                    (3, _) => match t {
                        Ty::ResI => Ret::ResInt(Err(err_scalar)),
                        Ty::ResF => Ret::ResFloat(Err(err_scalar)),
                        Ty::ResB => Ret::ResBool(Err(err_scalar)),
                        _ => Ret::ResStr(Err(err_scalar)),
                    },
                    (4, _) => wrap_err(ErrVal::List(list_copy.unwrap_or_default())),
                    (5, _) => wrap_err(ErrVal::Map(map_copy.unwrap_or_default())),
                    (6, _) => match opt_copy {
                        Some(Some(inner)) => wrap_err(inner),
                        Some(None) => {
                            let e = match sig.ret_err {
                                Some(Ty::OptS) => ErrVal::OptStr(None),
                                Some(Ty::OptF) => ErrVal::OptFloat(None),
                                Some(Ty::OptB) => ErrVal::OptBool(None),
                                _ => ErrVal::OptInt(None),
                            };
                            wrap_err(e)
                        }
                        None => return Err(NativeError::Backend("missing option Err payload".into())),
                    },
                    _ => return Err(NativeError::Backend("unreachable result shim state".into())),
                }
            }
            (Some(Ty::OptI), 0) => Ret::OptInt(opt_i64(unsafe { let f: fn() -> i64 = std::mem::transmute(ptr); f() })),
            (Some(Ty::OptI), 1) => Ret::OptInt(opt_i64(unsafe { let f: fn(i64) -> i64 = std::mem::transmute(ptr); f(ints[0]) })),
            (Some(Ty::OptI), _) => Ret::OptInt(opt_i64(unsafe { let f: fn(i64, i64) -> i64 = std::mem::transmute(ptr); f(ints[0], ints[1]) })),
            (Some(Ty::OptF), 0) => Ret::OptFloat(opt_f64(unsafe { let f: fn() -> i64 = std::mem::transmute(ptr); f() })),
            (Some(Ty::OptF), 1) => Ret::OptFloat(opt_f64(unsafe { let f: fn(i64) -> i64 = std::mem::transmute(ptr); f(ints[0]) })),
            (Some(Ty::OptF), _) => Ret::OptFloat(opt_f64(unsafe { let f: fn(i64, i64) -> i64 = std::mem::transmute(ptr); f(ints[0], ints[1]) })),
            (Some(Ty::OptB), 0) => Ret::OptBool(opt_i64(unsafe { let f: fn() -> i64 = std::mem::transmute(ptr); f() }).map(|v| v != 0)),
            (Some(Ty::OptB), 1) => Ret::OptBool(opt_i64(unsafe { let f: fn(i64) -> i64 = std::mem::transmute(ptr); f(ints[0]) }).map(|v| v != 0)),
            (Some(Ty::OptB), _) => Ret::OptBool(opt_i64(unsafe { let f: fn(i64, i64) -> i64 = std::mem::transmute(ptr); f(ints[0], ints[1]) }).map(|v| v != 0)),
        })
    }
}

/// The native type of an Err payload crossing the JIT boundary.
fn err_val_ty(e: &ErrVal) -> Option<Ty> {
    match e {
        ErrVal::Str(_) => Some(Ty::Str),
        ErrVal::Int(_) => Some(Ty::Int),
        ErrVal::Float(_) => Some(Ty::Float),
        ErrVal::Bool(_) => Some(Ty::Bool),
        ErrVal::List(_) => Some(Ty::ListI),
        ErrVal::Map(_) => Some(Ty::MapS),
        ErrVal::OptInt(_) => Some(Ty::OptI),
        ErrVal::OptFloat(_) => Some(Ty::OptF),
        ErrVal::OptBool(_) => Some(Ty::OptB),
        ErrVal::OptStr(_) => Some(Ty::OptS),
    }
}

/// The Err payload of a result argument, when it is an Err.
fn ret_err_val(a: &Ret) -> Option<&ErrVal> {
    match a {
        Ret::ResInt(r) => r.as_ref().err(),
        Ret::ResFloat(r) => r.as_ref().err(),
        Ret::ResBool(r) => r.as_ref().err(),
        Ret::ResStr(r) => r.as_ref().err(),
        _ => None,
    }
}

fn err_to_block(e: &ErrVal) -> i64 {
    match e {
        ErrVal::Str(m) => {
            let ms = midad_rt::str_new(m.as_bytes());
            midad_rt::midad_rt_res_err(ms)
        }
        ErrVal::Int(v) => midad_rt::midad_rt_res_err_scalar(*v),
        ErrVal::Float(v) => midad_rt::midad_rt_res_err_scalar(v.to_bits() as i64),
        ErrVal::Bool(v) => midad_rt::midad_rt_res_err_scalar(i64::from(*v)),
        ErrVal::List(items) => {
            let mut l = midad_rt::midad_rt_list_new();
            for v in items {
                let n = midad_rt::midad_rt_list_push(l, *v);
                midad_rt::midad_rt_str_decref(l);
                l = n;
            }
            midad_rt::midad_rt_res_err_list(l)
        }
        ErrVal::Map(entries) => {
            let mut m = midad_rt::midad_rt_map_new();
            for (k, v) in entries {
                let ks = midad_rt::str_new(k.as_bytes());
                let n = midad_rt::midad_rt_map_put(m, ks, *v);
                midad_rt::midad_rt_str_decref(ks);
                midad_rt::midad_rt_map_decref(m);
                m = n;
            }
            midad_rt::midad_rt_res_err_map(m)
        }
        ErrVal::OptInt(o) => midad_rt::midad_rt_res_err_opt(match o {
            Some(v) => midad_rt::midad_rt_box_i64(*v),
            None => midad_rt::midad_rt_opt_none(),
        }),
        ErrVal::OptFloat(o) => midad_rt::midad_rt_res_err_opt(match o {
            Some(v) => midad_rt::midad_rt_box_i64(v.to_bits() as i64),
            None => midad_rt::midad_rt_opt_none(),
        }),
        ErrVal::OptBool(o) => midad_rt::midad_rt_res_err_opt(match o {
            Some(v) => midad_rt::midad_rt_box_i64(i64::from(*v)),
            None => midad_rt::midad_rt_opt_none(),
        }),
        ErrVal::OptStr(o) => midad_rt::midad_rt_res_err_opt(match o {
            Some(v) => midad_rt::str_new(v.as_bytes()),
            None => midad_rt::midad_rt_opt_none(),
        }),
    }
}

fn opt_i64(raw: i64) -> Option<i64> {
    if raw == midad_rt::midad_rt_opt_none() {
        None
    } else {
        Some(midad_rt::midad_rt_box_value(raw))
    }
}

fn opt_f64(raw: i64) -> Option<f64> {
    opt_i64(raw).map(|b| f64::from_bits(b as u64))
}

/// Call a finalized function pointer with up to three i64 args.
///
/// # Safety
/// `ptr` must be a finalized function of the declared signature.
unsafe fn call_any(ptr: *const u8, ints: &[i64]) -> i64 {
    unsafe {
        match ints.len() {
            0 => {
                let f: fn() -> i64 = std::mem::transmute(ptr);
                f()
            }
            1 => {
                let f: fn(i64) -> i64 = std::mem::transmute(ptr);
                f(ints[0])
            }
            2 => {
                let f: fn(i64, i64) -> i64 = std::mem::transmute(ptr);
                f(ints[0], ints[1])
            }
            _ => {
                let f: fn(i64, i64, i64) -> i64 = std::mem::transmute(ptr);
                f(ints[0], ints[1], ints[2])
            }
        }
    }
}

fn native_isa(pic: bool) -> Result<std::sync::Arc<dyn cranelift_codegen::isa::TargetIsa>, NativeError> {
    let mut flags = settings::builder();
    flags
        .set("opt_level", "speed")
        .map_err(|e| NativeError::Backend(e.to_string()))?;
    // AOT objects link into PIE executables; cranelift-jit requires is_pic=false
    flags
        .set("is_pic", if pic { "true" } else { "false" })
        .map_err(|e| NativeError::Backend(e.to_string()))?;
    cranelift_native::builder()
        .map_err(|e| NativeError::Backend(e.to_string()))?
        .finish(settings::Flags::new(flags))
        .map_err(|e| NativeError::Backend(e.to_string()))
}

/// Compile every scalar-subset function in the program into one JIT module.
/// A native binary has no permission table of its own: the checker is the only
/// gate, so a wildcard grant would compile into unbounded access. Refuse it.
pub(crate) fn reject_wildcard_grants(program: &Program<'_>) -> Result<(), NativeError> {
    let p = &program.front.permissions;
    for (name, list) in [("fs_read", &p.fs_read), ("fs_write", &p.fs_write), ("net", &p.net), ("db", &p.db)] {
        if list.iter().any(|g| g == "*") {
            return Err(NativeError::Unsupported(format!(
                "a native build cannot enforce `{name}: [\"*\"]`: grant exact paths or hosts, or run the program interpreted"
            )));
        }
        // `fs_read` and `fs_write` resolve a directory grant in the runtime, the
        // way the interpreter does. The `db` runtime has no such resolution, so
        // a directory grant there is still refused by name rather than widened.
        if name == "db" && list.iter().any(|g| midad_core::check::is_dir_grant(g)) {
            return Err(NativeError::Unsupported(
                "a native build cannot enforce a directory grant in `db`: the database runtime opens one path, so grant the database file itself, or run the program interpreted".to_string(),
            ));
        }
    }
    Ok(())
}

/// A symbol the build links in has no call path in the Cranelift backends: the
/// JIT registers no symbol for it and the object pipeline emits no relocation
/// for it yet. Refuse by name and point at the backend that does call it,
/// rather than emitting a call to nothing.
fn reject_externs(program: &Program<'_>) -> Result<(), NativeError> {
    match program.natives.iter().find(|n| n.lib.is_empty()) {
        Some(n) => Err(NativeError::Unsupported(format!(
            "`{}` is an `extern \"C\"` function, and the Cranelift backend cannot call a linked symbol yet: build this program with --backend c",
            n.name
        ))),
        None => Ok(()),
    }
}

pub fn compile(program: &Program<'_>) -> Result<Jit, NativeError> {
    reject_wildcard_grants(program)?;
    reject_externs(program)?;
    // The JIT runs in this process, so the runtime takes the program's grants
    // from here. A whole-program build has its generated entry register them.
    // The directory first: a relative grant is anchored to it when the table is
    // built, the same rule the call path uses.
    midad_rt::set_program_dir(&program.dir.to_string_lossy());
    midad_rt::set_fs_grants(
        &program.front.permissions.fs_read,
        &program.front.permissions.fs_write,
    );
    let isa = native_isa(false)?;
    let mut jb = JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
    jb.symbol("midad_rt_concat", midad_rt::midad_rt_concat as *const u8);
    jb.symbol("midad_rt_strlen", midad_rt::midad_rt_strlen as *const u8);
    jb.symbol("midad_rt_streq", midad_rt::midad_rt_streq as *const u8);
    jb.symbol("midad_rt_str_incref", midad_rt::midad_rt_str_incref as *const u8);
    jb.symbol("midad_rt_str_decref", midad_rt::midad_rt_str_decref as *const u8);
    jb.symbol("midad_rt_empty", midad_rt::midad_rt_empty as *const u8);
    jb.symbol("midad_rt_read_file", midad_rt::midad_rt_read_file as *const u8);
    jb.symbol("midad_rt_db_open", midad_rt::midad_rt_db_open as *const u8);
    jb.symbol("midad_rt_db_close", midad_rt::midad_rt_db_close as *const u8);
    jb.symbol("midad_rt_db_exec", midad_rt::midad_rt_db_exec as *const u8);
    jb.symbol("midad_rt_db_exec_args", midad_rt::midad_rt_db_exec_args as *const u8);
    jb.symbol("midad_rt_db_begin", midad_rt::midad_rt_db_begin as *const u8);
    jb.symbol("midad_rt_db_commit", midad_rt::midad_rt_db_commit as *const u8);
    jb.symbol("midad_rt_db_rollback", midad_rt::midad_rt_db_rollback as *const u8);
    jb.symbol("midad_rt_write_file", midad_rt::midad_rt_write_file as *const u8);
    jb.symbol("midad_rt_http_get", midad_rt::midad_rt_http_get as *const u8);
    jb.symbol("midad_rt_http_post", midad_rt::midad_rt_http_post as *const u8);
    jb.symbol("midad_rt_json_get", midad_rt::midad_rt_json_get as *const u8);
    jb.symbol("midad_rt_div_zero", midad_rt::midad_rt_div_zero as *const u8);
    jb.symbol("midad_rt_depth_enter", midad_rt::midad_rt_depth_enter as *const u8);
    jb.symbol("midad_rt_depth_leave", midad_rt::midad_rt_depth_leave as *const u8);
    jb.symbol("midad_rt_overflow", midad_rt::midad_rt_overflow as *const u8);
    jb.symbol("midad_rt_opt_none", midad_rt::midad_rt_opt_none as *const u8);
    jb.symbol("midad_rt_opt_is_some", midad_rt::midad_rt_opt_is_some as *const u8);
    jb.symbol("midad_rt_opt_unwrap_or", midad_rt::midad_rt_opt_unwrap_or as *const u8);
    jb.symbol("midad_rt_box_i64", midad_rt::midad_rt_box_i64 as *const u8);
    jb.symbol("midad_rt_box_value", midad_rt::midad_rt_box_value as *const u8);
    jb.symbol("midad_rt_opt_unwrap_or_i64", midad_rt::midad_rt_opt_unwrap_or_i64 as *const u8);
    jb.symbol("midad_rt_list_new", midad_rt::midad_rt_list_new as *const u8);
    jb.symbol("midad_rt_list_push", midad_rt::midad_rt_list_push as *const u8);
    jb.symbol("midad_rt_list_set", midad_rt::midad_rt_list_set as *const u8);
    jb.symbol("midad_rt_list_len", midad_rt::midad_rt_list_len as *const u8);
    jb.symbol("midad_rt_list_at", midad_rt::midad_rt_list_at as *const u8);
    jb.symbol("midad_rt_list_at_or", midad_rt::midad_rt_list_at_or as *const u8);
    jb.symbol("midad_rt_split", midad_rt::midad_rt_split as *const u8);
    jb.symbol("midad_rt_join", midad_rt::midad_rt_join as *const u8);
    jb.symbol("midad_rt_starts_with", midad_rt::midad_rt_starts_with as *const u8);
    jb.symbol("midad_rt_ends_with", midad_rt::midad_rt_ends_with as *const u8);
    jb.symbol("midad_rt_lines", midad_rt::midad_rt_lines as *const u8);
    jb.symbol("midad_rt_url_encode", midad_rt::midad_rt_url_encode as *const u8);
    jb.symbol("midad_rt_url_decode", midad_rt::midad_rt_url_decode as *const u8);
    jb.symbol("midad_rt_contains", midad_rt::midad_rt_contains as *const u8);
    jb.symbol("midad_rt_trim", midad_rt::midad_rt_trim as *const u8);
    jb.symbol("midad_rt_upper", midad_rt::midad_rt_upper as *const u8);
    jb.symbol("midad_rt_lower", midad_rt::midad_rt_lower as *const u8);
    jb.symbol("midad_rt_replace", midad_rt::midad_rt_replace as *const u8);
    jb.symbol("midad_rt_substr", midad_rt::midad_rt_substr as *const u8);
    jb.symbol("midad_rt_chars", midad_rt::midad_rt_chars as *const u8);
    jb.symbol("midad_rt_abs_i64", midad_rt::midad_rt_abs_i64 as *const u8);
    jb.symbol("midad_rt_abs_f64", midad_rt::midad_rt_abs_f64 as *const u8);
    jb.symbol("midad_rt_min_i64", midad_rt::midad_rt_min_i64 as *const u8);
    jb.symbol("midad_rt_max_i64", midad_rt::midad_rt_max_i64 as *const u8);
    jb.symbol("midad_rt_min_f64", midad_rt::midad_rt_min_f64 as *const u8);
    jb.symbol("midad_rt_max_f64", midad_rt::midad_rt_max_f64 as *const u8);
    jb.symbol("midad_rt_round_i64", midad_rt::midad_rt_round_i64 as *const u8);
    jb.symbol("midad_rt_floor_i64", midad_rt::midad_rt_floor_i64 as *const u8);
    jb.symbol("midad_rt_ceil_i64", midad_rt::midad_rt_ceil_i64 as *const u8);
    jb.symbol("midad_rt_sha256_hex", midad_rt::midad_rt_sha256_hex as *const u8);
    jb.symbol("midad_rt_hmac_sha256_hex", midad_rt::midad_rt_hmac_sha256_hex as *const u8);
    jb.symbol("midad_rt_str_list_decref", midad_rt::midad_rt_str_list_decref as *const u8);
    jb.symbol("midad_rt_map_keys", midad_rt::midad_rt_map_keys as *const u8);
    jb.symbol("midad_rt_map_new", midad_rt::midad_rt_map_new as *const u8);
    jb.symbol("midad_rt_map_put", midad_rt::midad_rt_map_put as *const u8);
    jb.symbol("midad_rt_map_del", midad_rt::midad_rt_map_del as *const u8);
    jb.symbol("midad_rt_map_get", midad_rt::midad_rt_map_get as *const u8);
    jb.symbol("midad_rt_map_get_opt", midad_rt::midad_rt_map_get_opt as *const u8);
    jb.symbol("midad_rt_map_has", midad_rt::midad_rt_map_has as *const u8);
    jb.symbol("midad_rt_map_decref", midad_rt::midad_rt_map_decref as *const u8);
    jb.symbol("midad_rt_map_decref_str", midad_rt::midad_rt_map_decref_str as *const u8);
    jb.symbol("midad_rt_map_len", midad_rt::midad_rt_map_len as *const u8);
    jb.symbol("midad_rt_map_key_at", midad_rt::midad_rt_map_key_at as *const u8);
    jb.symbol("midad_rt_map_val_at", midad_rt::midad_rt_map_val_at as *const u8);
    jb.symbol("midad_rt_res_ok_i64", midad_rt::midad_rt_res_ok_i64 as *const u8);
    jb.symbol("midad_rt_res_ok_str", midad_rt::midad_rt_res_ok_str as *const u8);
    jb.symbol("midad_rt_res_err", midad_rt::midad_rt_res_err as *const u8);
    jb.symbol("midad_rt_res_err_scalar", midad_rt::midad_rt_res_err_scalar as *const u8);
    jb.symbol("midad_rt_res_err_list", midad_rt::midad_rt_res_err_list as *const u8);
    jb.symbol("midad_rt_str_cmp", midad_rt::midad_rt_str_cmp as *const u8);
    jb.symbol("midad_rt_int_to_str", midad_rt::midad_rt_int_to_str as *const u8);
    jb.symbol("midad_rt_float_to_str", midad_rt::midad_rt_float_to_str as *const u8);
    jb.symbol("midad_rt_float_fixed", midad_rt::midad_rt_float_fixed as *const u8);
    jb.symbol("midad_rt_json_float", midad_rt::midad_rt_json_float as *const u8);
    jb.symbol("midad_rt_json_string", midad_rt::midad_rt_json_string as *const u8);
    jb.symbol("midad_rt_json_list_int", midad_rt::midad_rt_json_list_int as *const u8);
    jb.symbol(
        "midad_rt_json_list_float",
        midad_rt::midad_rt_json_list_float as *const u8,
    );
    jb.symbol("midad_rt_json_list_str", midad_rt::midad_rt_json_list_str as *const u8);
    jb.symbol("midad_rt_json_map_s", midad_rt::midad_rt_json_map_s as *const u8);
    jb.symbol("midad_rt_json_map_str", midad_rt::midad_rt_json_map_str as *const u8);
    jb.symbol("midad_rt_json_option_str", midad_rt::midad_rt_json_option_str as *const u8);
    jb.symbol("midad_rt_json_option_int", midad_rt::midad_rt_json_option_int as *const u8);
    jb.symbol(
        "midad_rt_json_option_float",
        midad_rt::midad_rt_json_option_float as *const u8,
    );
    jb.symbol("midad_rt_json_option_bool", midad_rt::midad_rt_json_option_bool as *const u8);
    jb.symbol("midad_rt_json_result_str", midad_rt::midad_rt_json_result_str as *const u8);
    jb.symbol("midad_rt_json_result_int", midad_rt::midad_rt_json_result_int as *const u8);
    jb.symbol(
        "midad_rt_json_result_float",
        midad_rt::midad_rt_json_result_float as *const u8,
    );
    jb.symbol("midad_rt_json_result_bool", midad_rt::midad_rt_json_result_bool as *const u8);
    jb.symbol("midad_rt_buf_new", midad_rt::midad_rt_buf_new as *const u8);
    jb.symbol("midad_rt_buf_put", midad_rt::midad_rt_buf_put as *const u8);
    jb.symbol(
        "midad_rt_buf_put_escaped",
        midad_rt::midad_rt_buf_put_escaped as *const u8,
    );
    jb.symbol("midad_rt_buf_done", midad_rt::midad_rt_buf_done as *const u8);
    jb.symbol("midad_rt_bool_to_str", midad_rt::midad_rt_bool_to_str as *const u8);
    jb.symbol("midad_rt_res_err_map", midad_rt::midad_rt_res_err_map as *const u8);
    jb.symbol("midad_rt_res_err_opt", midad_rt::midad_rt_res_err_opt as *const u8);
    jb.symbol("midad_rt_res_is_err", midad_rt::midad_rt_res_is_err as *const u8);
    jb.symbol("midad_rt_res_payload", midad_rt::midad_rt_res_payload as *const u8);
    jb.symbol("midad_rt_res_unwrap_or_i64", midad_rt::midad_rt_res_unwrap_or_i64 as *const u8);
    jb.symbol("midad_rt_res_unwrap_or_str", midad_rt::midad_rt_res_unwrap_or_str as *const u8);
    jb.symbol("midad_rt_res_decref", midad_rt::midad_rt_res_decref as *const u8);
    jb.symbol("midad_rt_print_i64", midad_rt::midad_rt_print_i64 as *const u8);
    jb.symbol("midad_rt_print_f64", midad_rt::midad_rt_print_f64 as *const u8);
    jb.symbol("midad_rt_print_bool", midad_rt::midad_rt_print_bool as *const u8);
    jb.symbol("midad_rt_print_str", midad_rt::midad_rt_print_str as *const u8);
    jb.symbol("midad_rt_print_list", midad_rt::midad_rt_print_list as *const u8);
    jb.symbol("midad_rt_print_f64_list", midad_rt::midad_rt_print_f64_list as *const u8);
    jb.symbol("midad_rt_print_map", midad_rt::midad_rt_print_map as *const u8);
    jb.symbol("midad_rt_parse_int", midad_rt::midad_rt_parse_int as *const u8);
    jb.symbol("midad_rt_float_to_int", midad_rt::midad_rt_float_to_int as *const u8);
    let mut module = JITModule::new(jb);
    let funcs = compile_into(program, &mut module, None, &[], &HashMap::new(), None)?;
    module
        .finalize_definitions()
        .map_err(|e| NativeError::Backend(e.to_string()))?;
    Ok(Jit { module, funcs })
}

/// Compile to a native object file (AOT). `entry` is exported under its own
/// name so a small C main can call it; every other function stays local.
pub fn compile_object(
    program: &Program<'_>,
    entry: &str,
) -> Result<(Vec<u8>, HashMap<String, FuncSig>), NativeError> {
    compile_object_with(program, entry, &[], &HashMap::new())
}

/// [`compile_object`] with the resolved type of named function parameters
/// supplied rather than inferred. A command body's `args` is a list of strings,
/// and a bare `list` annotation resolves to a list of numbers, so the caller
/// says which it means.
pub fn compile_object_with(
    program: &Program<'_>,
    entry: &str,
    extra_exports: &[&str],
    overrides: &ParamMap<'_>,
) -> Result<(Vec<u8>, HashMap<String, FuncSig>), NativeError> {
    reject_externs(program)?;
    let (entry_rets, entry_params, entry_errs, _entry_param_errs) = resolve_all(program);
    if !program.functions.iter().any(|f| f.name == entry && native_with(&entry_rets, &entry_params, &entry_errs, f)) {
        return Err(NativeError::UnknownFunction(format!(
            "no scalar-subset function named {entry}"
        )));
    }
    let isa = native_isa(true)?;
    let builder = ObjectBuilder::new(
        isa,
        "midad",
        cranelift_module::default_libcall_names(),
    )
    .map_err(|e| NativeError::Backend(e.to_string()))?;
    let mut module = ObjectModule::new(builder);
    // Only what `entry` can reach, plus the exports the caller asked for: a
    // helper in an imported module that `entry` never calls is not this
    // build's business (#38).
    let mut roots: Vec<&str> = vec![entry];
    roots.extend(extra_exports.iter().copied());
    let allow = reachable(program, &roots);
    let funcs = compile_into(program, &mut module, Some(entry), extra_exports, overrides, Some(&allow))?;
    let product = module.finish();
    let bytes = product
        .emit()
        .map_err(|e| NativeError::Backend(e.to_string()))?;
    Ok((bytes, funcs))
}

/// Symbol name an midad function is exported under in AOT objects. Mangled to
/// avoid collisions with C library symbols (e.g. `div`).
pub fn export_name(name: &str) -> String {
    format!("midad_fn_{name}")
}

/// Whether a function is part of this build.
fn allowed(allow: Option<&HashSet<String>>, name: &str) -> bool {
    match allow {
        Some(a) => a.contains(name),
        None => true,
    }
}

/// Every function the roots can reach, directly or through a call.
///
/// `--native FN` compiled every function in every imported module, so a helper
/// `FN` never calls could fail the build (#38). A program that passes functions
/// as arguments is left alone: the compiler makes a copy per function passed to
/// a `fn` parameter, and a name-based walk cannot see those copies, so guessing
/// there would drop a body that is called.
fn reachable(program: &Program<'_>, roots: &[&str]) -> HashSet<String> {
    if program.functions.iter().any(|f| !f.with.is_empty()) {
        return program.functions.iter().map(|f| f.name.to_string()).collect();
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut queue: Vec<String> = roots.iter().map(|r| (*r).to_string()).collect();
    while let Some(n) = queue.pop() {
        if !seen.insert(n.clone()) {
            continue;
        }
        let Some(f) = program.functions.iter().find(|f| f.name == n) else {
            continue;
        };
        let mut called: Vec<&str> = Vec::new();
        for s in &f.body {
            called_in_stmt(s, &mut called);
        }
        for c in called {
            if !seen.contains(c) && program.functions.iter().any(|f| f.name == c) {
                queue.push(c.to_string());
            }
        }
    }
    seen
}

fn called_in_stmt<'a>(s: &'a Stmt<'a>, out: &mut Vec<&'a str>) {
    match s {
        Stmt::Let { expr, .. } | Stmt::Set { expr, .. } => called_in_expr(expr, out),
        Stmt::Return { expr: Some(e), .. } => called_in_expr(e, out),
        Stmt::Return { expr: None, .. } | Stmt::Break { .. } | Stmt::Continue { .. } => {}
        Stmt::If { cond, then, els, .. } => {
            called_in_expr(cond, out);
            for s in then {
                called_in_stmt(s, out);
            }
            for s in els {
                called_in_stmt(s, out);
            }
        }
        Stmt::IfLet { expr, then, els, .. } => {
            called_in_expr(expr, out);
            for s in then {
                called_in_stmt(s, out);
            }
            for s in els {
                called_in_stmt(s, out);
            }
        }
        Stmt::While { cond, body, .. } => {
            called_in_expr(cond, out);
            for s in body {
                called_in_stmt(s, out);
            }
        }
        Stmt::Par { lo, hi, body, .. } => {
            called_in_expr(lo, out);
            called_in_expr(hi, out);
            for s in body {
                called_in_stmt(s, out);
            }
        }
        Stmt::Call { expr, .. } => called_in_expr(expr, out),
    }
}

fn called_in_expr<'a>(e: &'a Expr<'a>, out: &mut Vec<&'a str>) {
    match &e.kind {
        ExprKind::Call(n, args) => {
            out.push(n);
            for a in args {
                called_in_expr(a, out);
            }
        }
        ExprKind::List(items) => {
            for a in items {
                called_in_expr(a, out);
            }
        }
        ExprKind::Map(pairs) => {
            for (k, v) in pairs {
                called_in_expr(k, out);
                called_in_expr(v, out);
            }
        }
        ExprKind::Unary(_, a) | ExprKind::Try(a) => called_in_expr(a, out),
        ExprKind::Binary(_, a, b) => {
            called_in_expr(a, out);
            called_in_expr(b, out);
        }
        _ => {}
    }
}

/// Shared compilation pipeline: declares helpers, then every scalar-subset
/// function, then builds bodies. Generic over the module backend (JIT or
/// object). `export` names the single function to give external linkage.
fn compile_into<M: Module>(
    program: &Program<'_>,
    module: &mut M,
    export: Option<&str>,
    extra_exports: &[&str],
    overrides: &ParamMap<'_>,
    allow: Option<&HashSet<String>>,
) -> Result<HashMap<String, FuncSig>, NativeError> {
    let helpers = {
        let mut cat_sig = Signature::new(CallConv::SystemV);
        cat_sig.params.push(AbiParam::new(types::I64));
        cat_sig.params.push(AbiParam::new(types::I64));
        cat_sig.returns.push(AbiParam::new(types::I64));
        let concat = module
            .declare_function("midad_rt_concat", Linkage::Import, &cat_sig)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let mut one = Signature::new(CallConv::SystemV);
        one.params.push(AbiParam::new(types::I64));
        one.returns.push(AbiParam::new(types::I64));
        let mut f64_one = Signature::new(CallConv::SystemV);
        f64_one.params.push(AbiParam::new(types::F64));
        f64_one.returns.push(AbiParam::new(types::I64));
        let strlen = module
            .declare_function("midad_rt_strlen", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let mut two = Signature::new(CallConv::SystemV);
        two.params.push(AbiParam::new(types::I64));
        two.params.push(AbiParam::new(types::I64));
        two.returns.push(AbiParam::new(types::I64));
        let streq = module
            .declare_function("midad_rt_streq", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let mut void_one = Signature::new(CallConv::SystemV);
        void_one.params.push(AbiParam::new(types::I64));
        let incref = module
            .declare_function("midad_rt_str_incref", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let decref = module
            .declare_function("midad_rt_str_decref", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let mut void_f64 = Signature::new(CallConv::SystemV);
        void_f64.params.push(AbiParam::new(types::F64));
        let print_i64 = module
            .declare_function("midad_rt_print_i64", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let print_f64 = module
            .declare_function("midad_rt_print_f64", Linkage::Import, &void_f64)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let print_bool = module
            .declare_function("midad_rt_print_bool", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let print_str = module
            .declare_function("midad_rt_print_str", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let print_list = module
            .declare_function("midad_rt_print_list", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let print_f64_list = module
            .declare_function("midad_rt_print_f64_list", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let print_map = module
            .declare_function("midad_rt_print_map", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let float_to_int = module
            .declare_function("midad_rt_float_to_int", Linkage::Import, &f64_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let parse_int = module
            .declare_function("midad_rt_parse_int", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let mut noarg = Signature::new(CallConv::SystemV);
        noarg.returns.push(AbiParam::new(types::I64));
        let empty = module
            .declare_function("midad_rt_empty", Linkage::Import, &noarg)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let read_file = module
            .declare_function("midad_rt_read_file", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let write_file = module
            .declare_function("midad_rt_write_file", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let http_get = module
            .declare_function("midad_rt_http_get", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_get = module
            .declare_function("midad_rt_json_get", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let mut four = Signature::new(CallConv::SystemV);
        four.params.push(AbiParam::new(types::I64));
        four.params.push(AbiParam::new(types::I64));
        four.params.push(AbiParam::new(types::I64));
        four.params.push(AbiParam::new(types::I64));
        four.returns.push(AbiParam::new(types::I64));
        let db_open = module
            .declare_function("midad_rt_db_open", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let db_close = module
            .declare_function("midad_rt_db_close", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let db_exec = module
            .declare_function("midad_rt_db_exec", Linkage::Import, &four)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let db_exec_args = module
            .declare_function("midad_rt_db_exec_args", Linkage::Import, &four)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let db_begin = module
            .declare_function("midad_rt_db_begin", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let db_commit = module
            .declare_function("midad_rt_db_commit", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let db_rollback = module
            .declare_function("midad_rt_db_rollback", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let mut noarg_void = Signature::new(CallConv::SystemV);
        noarg_void.params.clear();
        let div_zero = module
            .declare_function("midad_rt_div_zero", Linkage::Import, &noarg_void)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let overflow = module
            .declare_function("midad_rt_overflow", Linkage::Import, &noarg_void)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let depth_enter = module
            .declare_function("midad_rt_depth_enter", Linkage::Import, &noarg_void)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let depth_leave = module
            .declare_function("midad_rt_depth_leave", Linkage::Import, &noarg_void)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let opt_none = module
            .declare_function("midad_rt_opt_none", Linkage::Import, &noarg)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let opt_is_some = module
            .declare_function("midad_rt_opt_is_some", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let opt_unwrap_or = module
            .declare_function("midad_rt_opt_unwrap_or", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let box_i64 = module
            .declare_function("midad_rt_box_i64", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let box_value = module
            .declare_function("midad_rt_box_value", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let opt_unwrap_or_i64 = module
            .declare_function("midad_rt_opt_unwrap_or_i64", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let mut three = Signature::new(CallConv::SystemV);
        three.params.push(AbiParam::new(types::I64));
        three.params.push(AbiParam::new(types::I64));
        three.params.push(AbiParam::new(types::I64));
        three.returns.push(AbiParam::new(types::I64));
        let http_post = module
            .declare_function("midad_rt_http_post", Linkage::Import, &three)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let list_new = module
            .declare_function("midad_rt_list_new", Linkage::Import, &noarg)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let list_push = module
            .declare_function("midad_rt_list_push", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let list_set = module
            .declare_function("midad_rt_list_set", Linkage::Import, &three)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let list_len = module
            .declare_function("midad_rt_list_len", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let list_at = module
            .declare_function("midad_rt_list_at", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let list_at_or = module
            .declare_function("midad_rt_list_at_or", Linkage::Import, &three)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let split = module
            .declare_function("midad_rt_split", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let join = module
            .declare_function("midad_rt_join", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let starts_with = module
            .declare_function("midad_rt_starts_with", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let ends_with = module
            .declare_function("midad_rt_ends_with", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let lines = module
            .declare_function("midad_rt_lines", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let url_encode = module
            .declare_function("midad_rt_url_encode", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let url_decode = module
            .declare_function("midad_rt_url_decode", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let contains = module
            .declare_function("midad_rt_contains", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let trim = module
            .declare_function("midad_rt_trim", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let upper = module
            .declare_function("midad_rt_upper", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let lower = module
            .declare_function("midad_rt_lower", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let sha256_hex = module
            .declare_function("midad_rt_sha256_hex", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let hmac_sha256_hex = module
            .declare_function("midad_rt_hmac_sha256_hex", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let replace = module
            .declare_function("midad_rt_replace", Linkage::Import, &three)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let substr = module
            .declare_function("midad_rt_substr", Linkage::Import, &three)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let chars = module
            .declare_function("midad_rt_chars", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        // The number helpers: i64 in and out, f64 in and out, and f64 in with a
        // whole i64 out for the three rounding calls.
        let mut f64_f64 = Signature::new(CallConv::SystemV);
        f64_f64.params.push(AbiParam::new(types::F64));
        f64_f64.returns.push(AbiParam::new(types::F64));
        let mut f64_two = Signature::new(CallConv::SystemV);
        f64_two.params.push(AbiParam::new(types::F64));
        f64_two.params.push(AbiParam::new(types::F64));
        f64_two.returns.push(AbiParam::new(types::F64));
        let abs_i64 = module
            .declare_function("midad_rt_abs_i64", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let abs_f64 = module
            .declare_function("midad_rt_abs_f64", Linkage::Import, &f64_f64)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let min_i64 = module
            .declare_function("midad_rt_min_i64", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let max_i64 = module
            .declare_function("midad_rt_max_i64", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let min_f64 = module
            .declare_function("midad_rt_min_f64", Linkage::Import, &f64_two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let max_f64 = module
            .declare_function("midad_rt_max_f64", Linkage::Import, &f64_two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let round_i64 = module
            .declare_function("midad_rt_round_i64", Linkage::Import, &f64_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let floor_i64 = module
            .declare_function("midad_rt_floor_i64", Linkage::Import, &f64_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let ceil_i64 = module
            .declare_function("midad_rt_ceil_i64", Linkage::Import, &f64_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let str_list_decref = module
            .declare_function("midad_rt_str_list_decref", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let map_keys = module
            .declare_function("midad_rt_map_keys", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let map_new = module
            .declare_function("midad_rt_map_new", Linkage::Import, &noarg)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let map_put = module
            .declare_function("midad_rt_map_put", Linkage::Import, &three)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let map_del = module
            .declare_function("midad_rt_map_del", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let map_get = module
            .declare_function("midad_rt_map_get", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let map_get_opt = module
            .declare_function("midad_rt_map_get_opt", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let map_has = module
            .declare_function("midad_rt_map_has", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let map_len = module
            .declare_function("midad_rt_map_len", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let map_decref = module
            .declare_function("midad_rt_map_decref", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let map_decref_str = module
            .declare_function("midad_rt_map_decref_str", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let res_ok_i64 = module
            .declare_function("midad_rt_res_ok_i64", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let res_ok_str = module
            .declare_function("midad_rt_res_ok_str", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let res_err = module
            .declare_function("midad_rt_res_err", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let res_err_scalar = module
            .declare_function("midad_rt_res_err_scalar", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let res_err_list = module
            .declare_function("midad_rt_res_err_list", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let res_err_map = module
            .declare_function("midad_rt_res_err_map", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let res_err_opt = module
            .declare_function("midad_rt_res_err_opt", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let str_cmp = module
            .declare_function("midad_rt_str_cmp", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let int_to_str = module
            .declare_function("midad_rt_int_to_str", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let float_to_str = module
            .declare_function("midad_rt_float_to_str", Linkage::Import, &f64_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        // float.fixed(double, decimals) -> string: one double and one count in,
        // one string block out.
        let mut dbl_i64 = Signature::new(CallConv::SystemV);
        dbl_i64.params.push(AbiParam::new(types::F64));
        dbl_i64.params.push(AbiParam::new(types::I64));
        dbl_i64.returns.push(AbiParam::new(types::I64));
        let float_fixed = module
            .declare_function("midad_rt_float_fixed", Linkage::Import, &dbl_i64)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let buf_new = module
            .declare_function("midad_rt_buf_new", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let mut two_void = Signature::new(CallConv::SystemV);
        two_void.params.push(AbiParam::new(types::I64));
        two_void.params.push(AbiParam::new(types::I64));
        let buf_put = module
            .declare_function("midad_rt_buf_put", Linkage::Import, &two_void)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let buf_put_escaped = module
            .declare_function("midad_rt_buf_put_escaped", Linkage::Import, &two_void)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let buf_done = module
            .declare_function("midad_rt_buf_done", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_float = module
            .declare_function("midad_rt_json_float", Linkage::Import, &f64_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_string = module
            .declare_function("midad_rt_json_string", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_list_int = module
            .declare_function("midad_rt_json_list_int", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_list_float = module
            .declare_function("midad_rt_json_list_float", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_list_str = module
            .declare_function("midad_rt_json_list_str", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_map_s = module
            .declare_function("midad_rt_json_map_s", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_map_str = module
            .declare_function("midad_rt_json_map_str", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_opt_str = module
            .declare_function("midad_rt_json_option_str", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_opt_int = module
            .declare_function("midad_rt_json_option_int", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_opt_float = module
            .declare_function("midad_rt_json_option_float", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_opt_bool = module
            .declare_function("midad_rt_json_option_bool", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_res_str = module
            .declare_function("midad_rt_json_result_str", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_res_int = module
            .declare_function("midad_rt_json_result_int", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_res_float = module
            .declare_function("midad_rt_json_result_float", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let json_res_bool = module
            .declare_function("midad_rt_json_result_bool", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let bool_to_str = module
            .declare_function("midad_rt_bool_to_str", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let res_is_err = module
            .declare_function("midad_rt_res_is_err", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let res_payload = module
            .declare_function("midad_rt_res_payload", Linkage::Import, &one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let res_unwrap_or_i64 = module
            .declare_function("midad_rt_res_unwrap_or_i64", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let res_unwrap_or_str = module
            .declare_function("midad_rt_res_unwrap_or_str", Linkage::Import, &two)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let res_decref = module
            .declare_function("midad_rt_res_decref", Linkage::Import, &void_one)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        Helpers { concat, strlen, streq, str_cmp, int_to_str, float_to_str, buf_new, buf_put, buf_put_escaped, buf_done, bool_to_str, json_float, json_string, json_list_int, json_list_float, json_list_str, json_map_s, json_map_str, json_opt_str, json_opt_int, json_opt_float, json_opt_bool, json_res_str, json_res_int, json_res_float, json_res_bool, incref, decref, empty, read_file, write_file, db_open, db_close, db_exec, db_exec_args, db_begin, db_commit, db_rollback, http_get, http_post, json_get, div_zero, depth_enter, depth_leave, overflow, opt_none, opt_is_some, opt_unwrap_or, box_i64, box_value, opt_unwrap_or_i64, list_new, list_push, list_set, list_len, list_at, list_at_or, split, join, starts_with, ends_with, lines, url_encode, url_decode, contains, trim, upper, lower, replace, substr, chars, abs_i64, abs_f64, min_i64, max_i64, min_f64, max_f64, round_i64, floor_i64, ceil_i64, sha256_hex, hmac_sha256_hex, str_list_decref, map_keys, map_new, map_put, map_del, map_get, map_get_opt, map_has, map_len, map_decref, map_decref_str, res_ok_i64, res_ok_str, res_err, res_err_scalar, res_err_list, res_err_map, res_err_opt, res_is_err, res_payload, res_unwrap_or_i64, res_unwrap_or_str, res_decref, print_i64, print_f64, print_bool, print_str, print_list, print_f64_list, print_map, parse_int, float_to_int, float_fixed }
    };

    let (rets, mut param_map, err_map, param_err_map) = resolve_all(program);
    for (name, tys) in overrides {
        param_map.insert(name, tys.clone());
    }

    // Pass 1: declare every scalar-subset function.
    let mut funcs: HashMap<String, FuncSig> = HashMap::new();
    for f in &program.functions {
        if !native_with(&rets, &param_map, &err_map, f) || !allowed(allow, f.name) {
            continue;
        }
        let params: Vec<Ty> = match param_map.get(f.name) {
            Some(p) => p.clone(),
            None => continue,
        };
        let mut sig = Signature::new(CallConv::SystemV);
        for t in &params {
            sig.params.push(AbiParam::new(t.cl()));
        }
        let ret = match rets.get(f.name) {
            Some(r) => *r,
            None => continue,
        };
        if let Some(t) = ret {
            sig.returns.push(AbiParam::new(t.cl()));
        }
        let is_entry = export == Some(f.name) || extra_exports.contains(&f.name);
        let sym = if is_entry {
            export_name(f.name)
        } else {
            f.name.to_string()
        };
        let linkage = if is_entry {
            Linkage::Export
        } else {
            Linkage::Local
        };
        let id = module
            .declare_function(&sym, linkage, &sig)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let ret_err = match ret {
            Some(t) if t.is_res() => err_map.get(f.name).copied(),
            _ => None,
        };
        let param_errs: Vec<Option<Ty>> = match param_err_map.get(f.name) {
            Some(pe) => params
                .iter()
                .zip(pe.iter())
                .map(|(t, e)| if t.is_res() { Some(*e) } else { None })
                .collect(),
            None => params.iter().map(|_| None).collect(),
        };
        funcs.insert(
            f.name.to_string(),
            FuncSig { id, params, ret, ret_err, param_errs },
        );
    }
    if funcs.is_empty() {
        return Err(NativeError::Unsupported(
            "no scalar-subset functions to compile".to_string(),
        ));
    }

    // State cells: one mutable 8-byte data slot each. A block pointer keeps its
    // reference for the life of the program, so nothing releases it; a scalar
    // is stored by value.
    let mut states: HashMap<String, (cranelift_module::DataId, Ty)> = HashMap::new();
    for st in &program.states {
        let ty = state_ty(st)?;
        let id = module
            .declare_data(&format!("midad_state_{}", st.name), Linkage::Local, true, false)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        let mut desc = cranelift_module::DataDescription::new();
        desc.define(vec![0u8; 8].into_boxed_slice());
        module
            .define_data(id, &desc)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        states.insert(st.name.to_string(), (id, ty));
    }

    // Pass 2: build bodies.
    let mut ctx = module.make_context();
    let mut fb_ctx = FunctionBuilderContext::new();
    for f in &program.functions {
        if !native_with(&rets, &param_map, &err_map, f) || !allowed(allow, f.name) {
            continue;
        }
        let sig = match funcs.get(f.name) {
            Some(s) => s,
            None => continue,
        };
        let mut sig_ir = Signature::new(CallConv::SystemV);
        for t in &sig.params {
            sig_ir.params.push(AbiParam::new(t.cl()));
        }
        if let Some(t) = sig.ret {
            sig_ir.returns.push(AbiParam::new(t.cl()));
        }
        ctx.func = Function::with_name_signature(
            cranelift_codegen::ir::UserFuncName::user(0, sig.id.as_u32()),
            sig_ir,
        );
        {
            let mut b = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
            build_body(&mut b, f, &funcs, &helpers, &program.html, &states, &program.intents, &mut *module)
                .map_err(|e| match e {
                    // The message says what the backend cannot do; without the
                    // function it is impossible to find (#38).
                    NativeError::Unsupported(m) => {
                        let name = source_name(f.name);
                        if name.is_empty() {
                            NativeError::Unsupported(m)
                        } else {
                            NativeError::Unsupported(format!("{m} (in function `{name}`)"))
                        }
                    }
                    other => other,
                })?;
            b.finalize();
        }
        module
            .define_function(sig.id, &mut ctx)
            .map_err(|e| NativeError::Backend(e.to_string()))?;
        module.clear_context(&mut ctx);
    }
    Ok(funcs)
}

/// The native type of a `state` variable. A declared `list` is not enough to
/// pick a representation: the element kind comes from the initialiser, so
/// `tags: list = ["a"]` is a list of strings and `at` on it returns a string.
fn state_ty(st: &midad_core::ast::StateDeclaration<'_>) -> Result<Ty, NativeError> {
    let declared = Ty::of(st.ty.clone())
        .ok_or_else(|| NativeError::Unsupported(format!("the type of state `{}`", st.name)))?;
    if declared != Ty::ListI {
        return Ok(declared);
    }
    let env: HashMap<&str, Ty> = HashMap::new();
    let rets: HashMap<&str, Option<Ty>> = HashMap::new();
    let elem = match &st.init.kind {
        ExprKind::List(items) => items.first().and_then(|e| scalar_ty(e, &env, &rets)),
        _ => None,
    };
    Ok(match elem {
        Some(Ty::Str) => Ty::ListS,
        Some(Ty::Float) => Ty::ListF,
        _ => Ty::ListI,
    })
}

fn ctype(t: Ty) -> &'static str {
    match t {
        Ty::Int => "long",
        Ty::Float => "double",
        Ty::Bool => "signed char",
        Ty::Str | Ty::OptS | Ty::OptI | Ty::OptF | Ty::OptB | Ty::ListI | Ty::ListS | Ty::ListF | Ty::MapS | Ty::MapStr | Ty::ResI | Ty::ResF | Ty::ResB | Ty::ResS | Ty::ResAny => "long", // block pointer / option sentinel / list / map / result block
    }
}

pub fn c_main(fname: &str, params: &[Ty], ret: Option<Ty>, ret_err: Option<Ty>) -> String {
    let mut c = String::new();
    c.push_str("#include <math.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n");
    c.push_str(crate::c_backend::FMT_F64);
    c.push_str("extern long midad_rt_str_new(const unsigned char*, long);\n");
    c.push_str("extern long midad_rt_strlen(long);\n");
    c.push_str("extern const unsigned char* midad_rt_str_data(long);\n");
    c.push_str("extern long midad_rt_opt_is_some(long);\n");
    c.push_str("extern long midad_rt_opt_is_some(long);\n");
    c.push_str("extern long midad_rt_opt_unwrap_or(long, long);\n");
    c.push_str("extern long midad_rt_box_value(long);\n");
    c.push_str("extern long midad_rt_opt_none(void);\n");
    c.push_str("extern long midad_rt_list_len(long);\n");
    c.push_str("extern long midad_rt_res_is_err(long);\n");
    c.push_str("extern long midad_rt_res_tag(long);\n");
    c.push_str("extern long midad_rt_res_payload(long);\n");
    c.push_str("extern long midad_rt_list_at(long, long);\n");
    c.push_str("extern long midad_rt_map_len(long);\n");
    c.push_str("extern long midad_rt_map_key_at(long, long);\n");
    c.push_str("extern long midad_rt_map_val_at(long, long);\n");
    let sig_params: Vec<String> = params
        .iter()
        .enumerate()
        .map(|(i, t)| format!("{} a{i}", ctype(*t)))
        .collect();
    let cret = ret.map(ctype).unwrap_or("void");
    c.push_str(&format!("extern {cret} {fname}({});\n", sig_params.join(", ")));
    c.push_str("int main(int argc, char** argv) {\n");
    c.push_str(&format!(
        "  if (argc < {}) {{ fprintf(stderr, \"usage: expected {} args\\n\"); return 2; }}\n",
        params.len() + 1,
        params.len()
    ));
    let mut call_args = Vec::new();
    for (i, t) in params.iter().enumerate() {
        let v = format!("v{i}");
        match t {
            Ty::Int => c.push_str(&format!("  long {v} = atol(argv[{}]);\n", i + 1)),
            Ty::Float => c.push_str(&format!("  double {v} = atof(argv[{}]);\n", i + 1)),
            Ty::Bool => c.push_str(&format!("  signed char {v} = atol(argv[{}]) != 0;\n", i + 1)),
            Ty::Str | Ty::OptS | Ty::OptI | Ty::OptF | Ty::OptB => c.push_str(&format!(
                "  long {v} = midad_rt_str_new((const unsigned char*)argv[{i}], (long)strlen(argv[{i}]));\n",
                i = i + 1
            )),
            // lists/maps/results are never function parameters in native v1
            Ty::ListI | Ty::ListS | Ty::ListF | Ty::MapS | Ty::MapStr | Ty::ResI | Ty::ResF | Ty::ResB | Ty::ResS | Ty::ResAny => c.push_str(&format!("  long {v} = 0;\n")),
        }
        call_args.push(v);
    }
    let call = format!("{fname}({})", call_args.join(", "));
    // Print an Err payload of any type (scalar, list, map, option), matching
    // the interpreter's display formats.
    let err_payload_print = {
        let mut e = String::new();
        e.push_str("      long t = midad_rt_res_tag(r);\n");
        e.push_str("      long pl = midad_rt_res_payload(r);\n");
        e.push_str("      if (t == 3) {\n");
        match ret_err {
            Some(Ty::Float) => {
                e.push_str("        union { long l; double d; } ue; ue.l = pl;\n");
                e.push_str("        printf(\"Err(%s)\\n\", mx_fmt_f64(ue.d));\n");
            }
            Some(Ty::Bool) => {
                e.push_str("        printf(\"Err(%s)\\n\", pl ? \"true\" : \"false\");\n");
            }
            _ => e.push_str("        printf(\"Err(%ld)\\n\", pl);\n"),
        }
        e.push_str("      } else if (t == 4) {\n");
        e.push_str("        fputs(\"Err([\", stdout);\n");
        e.push_str("        for (long i = 0; i < midad_rt_list_len(pl); i++) {\n");
        e.push_str("          if (i) putchar(',');\n");
        e.push_str("          printf(\"%ld\", midad_rt_list_at(pl, i));\n");
        e.push_str("        }\n");
        e.push_str("        puts(\"])\");\n");
        e.push_str("      } else if (t == 5) {\n");
        e.push_str("        long mn = midad_rt_map_len(pl);\n");
        e.push_str("        long idx[mn];\n");
        e.push_str("        for (long i = 0; i < mn; i++) idx[i] = i;\n");
        e.push_str("        for (long i = 1; i < mn; i++) {\n");
        e.push_str("          long ti = idx[i]; long j = i - 1;\n");
        e.push_str("          while (j >= 0 && strcmp((const char*)midad_rt_str_data(midad_rt_map_key_at(pl, idx[j])), (const char*)midad_rt_str_data(midad_rt_map_key_at(pl, ti))) > 0) { idx[j+1] = idx[j]; j--; }\n");
        e.push_str("          idx[j+1] = ti;\n");
        e.push_str("        }\n");
        e.push_str("        fputs(\"Err({\", stdout);\n");
        e.push_str("        for (long i = 0; i < mn; i++) {\n");
        e.push_str("          if (i) putchar(',');\n");
        e.push_str("          long k = midad_rt_map_key_at(pl, idx[i]);\n");
        e.push_str("          putchar(34);\n");
        e.push_str("          fwrite(midad_rt_str_data(k), 1, (size_t)midad_rt_strlen(k), stdout);\n");
        e.push_str("          putchar(34); putchar(':');\n");
        e.push_str("          printf(\"%ld\", midad_rt_map_val_at(pl, idx[i]));\n");
        e.push_str("        }\n");
        e.push_str("        puts(\"})\");\n");
        e.push_str("      } else {\n");
        e.push_str("        if (pl == midad_rt_opt_none()) {\n");
        e.push_str("          puts(\"Err(None)\");\n");
        e.push_str("        } else {\n");
        match ret_err {
            Some(Ty::OptS) => {
                e.push_str("          fputs(\"Err(Some(\", stdout);\n");
                e.push_str("          fwrite(midad_rt_str_data(pl), 1, (size_t)midad_rt_strlen(pl), stdout);\n");
                e.push_str("          puts(\"))\");\n");
            }
            Some(Ty::OptF) => {
                e.push_str("          union { long l; double d; } uo; uo.l = midad_rt_box_value(pl);\n");
                e.push_str("          printf(\"Err(Some(%s))\\n\", mx_fmt_f64(uo.d));\n");
            }
            Some(Ty::OptB) => {
                e.push_str("          printf(\"Err(Some(%s))\\n\", midad_rt_box_value(pl) ? \"true\" : \"false\");\n");
            }
            _ => e.push_str("          printf(\"Err(Some(%ld))\\n\", midad_rt_box_value(pl));\n"),
        }
        e.push_str("        }\n");
        e.push_str("      }\n");
        e
    };
    match ret {
        None => c.push_str(&format!("  {call};\n")),
        Some(Ty::Int) => c.push_str(&format!("  printf(\"%ld\\n\", {call});\n")),
        Some(Ty::Float) => c.push_str(&format!("  printf(\"%s\\n\", mx_fmt_f64({call}));\n")),
        Some(Ty::Bool) => c.push_str(&format!("  printf(\"%s\\n\", {call} ? \"true\" : \"false\");\n")),
        Some(Ty::Str) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  fwrite(midad_rt_str_data(r), 1, (size_t)midad_rt_strlen(r), stdout);\n");
            c.push_str("  putchar('\\n');\n");
        }
        Some(Ty::OptS) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  if (midad_rt_opt_is_some(r)) {\n");
            c.push_str("    fwrite(midad_rt_str_data(r), 1, (size_t)midad_rt_strlen(r), stdout);\n");
            c.push_str("    putchar('\\n');\n");
            c.push_str("  } else {\n");
            c.push_str("    puts(\"None\");\n");
            c.push_str("  }\n");
        }
        Some(Ty::OptI) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  if (midad_rt_opt_is_some(r)) {\n");
            c.push_str("    printf(\"%ld\\n\", midad_rt_box_value(r));\n");
            c.push_str("  } else {\n");
            c.push_str("    puts(\"None\");\n");
            c.push_str("  }\n");
        }
        Some(Ty::OptF) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  if (midad_rt_opt_is_some(r)) {\n");
            c.push_str("    union { long l; double d; } u; u.l = midad_rt_box_value(r);\n");
            c.push_str("    printf(\"%s\\n\", mx_fmt_f64(u.d));\n");
            c.push_str("  } else {\n");
            c.push_str("    puts(\"None\");\n");
            c.push_str("  }\n");
        }
        Some(Ty::OptB) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  if (midad_rt_opt_is_some(r)) {\n");
            c.push_str("    printf(\"%s\\n\", midad_rt_box_value(r) ? \"true\" : \"false\");\n");
            c.push_str("  } else {\n");
            c.push_str("    puts(\"None\");\n");
            c.push_str("  }\n");
        }
        // JSON shape, like the interpreter's display; one line
        Some(Ty::ListI) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  putchar('[');\n");
            c.push_str("  for (long i = 0; i < midad_rt_list_len(r); i++) {\n");
            c.push_str("    if (i) putchar(',');\n");
            c.push_str("    printf(\"%ld\", midad_rt_list_at(r, i));\n");
            c.push_str("  }\n");
            c.push_str("  puts(\"]\");\n");
        }
        Some(Ty::ListS) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  putchar('[');\n");
            c.push_str("  for (long i = 0; i < midad_rt_list_len(r); i++) {\n");
            c.push_str("    if (i) putchar(',');\n");
            c.push_str("    long e = midad_rt_list_at(r, i);\n");
            c.push_str("    putchar(34);\n");
            c.push_str("    fwrite(midad_rt_str_data(e), 1, (size_t)midad_rt_strlen(e), stdout);\n");
            c.push_str("    putchar(34);\n");
            c.push_str("  }\n");
            c.push_str("  puts(\"]\");\n");
        }
        Some(Ty::ListF) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  putchar('[');\n");
            c.push_str("  for (long i = 0; i < midad_rt_list_len(r); i++) {\n");
            c.push_str("    if (i) putchar(',');\n");
            c.push_str("    union { long l; double d; } ue; ue.l = midad_rt_list_at(r, i);\n");
            c.push_str("    printf(\"%s\", mx_fmt_f64(ue.d));\n");
            c.push_str("  }\n");
            c.push_str("  puts(\"]\");\n");
        }
        Some(Ty::MapS) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  putchar('{');\n");
            // print sorted by key, matching the interpreter's BTreeMap order
            c.push_str("  long mn = midad_rt_map_len(r);\n");
            c.push_str("  long idx[mn];\n");
            c.push_str("  for (long i = 0; i < mn; i++) idx[i] = i;\n");
            c.push_str("  for (long i = 1; i < mn; i++) {\n");
            c.push_str("    long t = idx[i]; long j = i - 1;\n");
            c.push_str("    while (j >= 0 && strcmp((const char*)midad_rt_str_data(midad_rt_map_key_at(r, idx[j])), (const char*)midad_rt_str_data(midad_rt_map_key_at(r, t))) > 0) { idx[j+1] = idx[j]; j--; }\n");
            c.push_str("    idx[j+1] = t;\n");
            c.push_str("  }\n");
            c.push_str("  for (long i = 0; i < mn; i++) {\n");
            c.push_str("    if (i) putchar(',');\n");
            c.push_str("    long k = midad_rt_map_key_at(r, idx[i]);\n");
            c.push_str("    putchar(34);\n");
            c.push_str("    fwrite(midad_rt_str_data(k), 1, (size_t)midad_rt_strlen(k), stdout);\n");
            c.push_str("    putchar(34);\n");
            c.push_str("    putchar(':');\n");
            c.push_str("    printf(\"%ld\", midad_rt_map_val_at(r, idx[i]));\n");
            c.push_str("  }\n");
            c.push_str("  puts(\"}\");\n");
        }
        Some(Ty::MapStr) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  putchar('{');\n");
            // print sorted by key, matching the interpreter's BTreeMap order
            c.push_str("  long mn = midad_rt_map_len(r);\n");
            c.push_str("  long idx[mn];\n");
            c.push_str("  for (long i = 0; i < mn; i++) idx[i] = i;\n");
            c.push_str("  for (long i = 1; i < mn; i++) {\n");
            c.push_str("    long t = idx[i]; long j = i - 1;\n");
            c.push_str("    while (j >= 0 && strcmp((const char*)midad_rt_str_data(midad_rt_map_key_at(r, idx[j])), (const char*)midad_rt_str_data(midad_rt_map_key_at(r, t))) > 0) { idx[j+1] = idx[j]; j--; }\n");
            c.push_str("    idx[j+1] = t;\n");
            c.push_str("  }\n");
            c.push_str("  for (long i = 0; i < mn; i++) {\n");
            c.push_str("    if (i) putchar(',');\n");
            c.push_str("    long k = midad_rt_map_key_at(r, idx[i]);\n");
            c.push_str("    putchar(34);\n");
            c.push_str("    fwrite(midad_rt_str_data(k), 1, (size_t)midad_rt_strlen(k), stdout);\n");
            c.push_str("    putchar(34);\n");
            c.push_str("    putchar(':');\n");
            c.push_str("    long mv = midad_rt_map_val_at(r, idx[i]);\n");
            c.push_str("    putchar(34);\n");
            c.push_str("    fwrite(midad_rt_str_data(mv), 1, (size_t)midad_rt_strlen(mv), stdout);\n");
            c.push_str("    putchar(34);\n");
            c.push_str("  }\n");
            c.push_str("  puts(\"}\");\n");
        }
        Some(Ty::ResI) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  if (midad_rt_res_is_err(r)) {\n");
            c.push_str("    if (midad_rt_res_tag(r) == 2) {\n");
            c.push_str("      fputs(\"Err(\", stdout);\n");
            c.push_str("      long e = midad_rt_res_payload(r);\n");
            c.push_str("      fwrite(midad_rt_str_data(e), 1, (size_t)midad_rt_strlen(e), stdout);\n");
            c.push_str("      puts(\")\");\n");
            c.push_str("    } else {\n");
            c.push_str(&err_payload_print);
            c.push_str("    }\n");
            c.push_str("  } else {\n");
            c.push_str("    printf(\"Ok(%ld)\\n\", midad_rt_res_payload(r));\n");
            c.push_str("  }\n");
        }
        Some(Ty::ResF) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  if (midad_rt_res_is_err(r)) {\n");
            c.push_str("    if (midad_rt_res_tag(r) == 2) {\n");
            c.push_str("      fputs(\"Err(\", stdout);\n");
            c.push_str("      long e = midad_rt_res_payload(r);\n");
            c.push_str("      fwrite(midad_rt_str_data(e), 1, (size_t)midad_rt_strlen(e), stdout);\n");
            c.push_str("      puts(\")\");\n");
            c.push_str("    } else {\n");
            c.push_str(&err_payload_print);
            c.push_str("    }\n");
            c.push_str("  } else {\n");
            c.push_str("    union { long l; double d; } u; u.l = midad_rt_res_payload(r);\n");
            c.push_str("    printf(\"Ok(%s)\\n\", mx_fmt_f64(u.d));\n");
            c.push_str("  }\n");
        }
        Some(Ty::ResB) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  if (midad_rt_res_is_err(r)) {\n");
            c.push_str("    if (midad_rt_res_tag(r) == 2) {\n");
            c.push_str("      fputs(\"Err(\", stdout);\n");
            c.push_str("      long e = midad_rt_res_payload(r);\n");
            c.push_str("      fwrite(midad_rt_str_data(e), 1, (size_t)midad_rt_strlen(e), stdout);\n");
            c.push_str("      puts(\")\");\n");
            c.push_str("    } else {\n");
            c.push_str(&err_payload_print);
            c.push_str("    }\n");
            c.push_str("  } else {\n");
            c.push_str("    printf(\"Ok(%s)\\n\", midad_rt_res_payload(r) ? \"true\" : \"false\");\n");
            c.push_str("  }\n");
        }
        Some(Ty::ResS | Ty::ResAny) => {
            c.push_str(&format!("  long r = {call};\n"));
            c.push_str("  if (midad_rt_res_is_err(r)) {\n");
            c.push_str("    if (midad_rt_res_tag(r) == 2) {\n");
            c.push_str("      fputs(\"Err(\", stdout);\n");
            c.push_str("      long e = midad_rt_res_payload(r);\n");
            c.push_str("      fwrite(midad_rt_str_data(e), 1, (size_t)midad_rt_strlen(e), stdout);\n");
            c.push_str("      puts(\")\");\n");
            c.push_str("    } else {\n");
            c.push_str(&err_payload_print);
            c.push_str("    }\n");
            c.push_str("  } else {\n");
            c.push_str("    fputs(\"Ok(\", stdout);\n");
            c.push_str("    long o = midad_rt_res_payload(r);\n");
            c.push_str("    fwrite(midad_rt_str_data(o), 1, (size_t)midad_rt_strlen(o), stdout);\n");
            c.push_str("    puts(\")\");\n");
            c.push_str("  }\n");
        }
    }
    c.push_str("  return 0;\n}\n");
    c
}


/// Where `libmidad_rt.a` is: `MIDAD_RT_A` when set, otherwise next to the
/// running binary, otherwise the build tree this binary was compiled in.
///
/// The archive is linked into every Cranelift executable. Resolving it as
/// `target/release/libmidad_rt.a` only worked when the build ran from the
/// repository root: from anywhere else `cc` reported a missing archive, which
/// is a build failure a user cannot fix without knowing this file's layout.
pub fn runtime_archive_path() -> Result<String, NativeError> {
    if let Ok(p) = std::env::var("MIDAD_RT_A") {
        return Ok(p);
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("libmidad_rt.a"));
        }
    }
    if let Some(dir) = option_env!("CARGO_MANIFEST_DIR") {
        candidates.push(std::path::Path::new(dir).join("../../target/release/libmidad_rt.a"));
    }
    candidates.push(std::path::PathBuf::from("target/release/libmidad_rt.a"));
    let mut tried = Vec::new();
    for c in candidates {
        if c.exists() {
            return Ok(c.display().to_string());
        }
        tried.push(c.display().to_string());
    }
    Err(NativeError::Backend(format!(
        "libmidad_rt.a not found (looked in: {}); set MIDAD_RT_A to point at it",
        tried.join(", ")
    )))
}

/// Compile `entry` to a standalone executable at `out`: object file via
/// cranelift-object, generated C main, linked with cc against libmidad_rt.a
/// (see `runtime_archive_path` for where that is found).
pub fn build_executable(program: &Program<'_>, entry: &str, out: &str) -> Result<(), NativeError> {
    reject_wildcard_grants(program)?;
    phase("compiling with cranelift");
    let (obj, funcs) = compile_object(program, entry)?;
    let sig = funcs
        .get(entry)
        .ok_or_else(|| NativeError::UnknownFunction(entry.to_string()))?;
    let obj_path = format!("{out}.o");
    let c_path = format!("{out}.main.c");
    std::fs::write(&obj_path, &obj).map_err(|e| NativeError::Backend(format!("write {obj_path}: {e}")))?;
    std::fs::write(&c_path, c_main(&export_name(entry), &sig.params, sig.ret, sig.ret_err))
        .map_err(|e| NativeError::Backend(format!("write {c_path}: {e}")))?;
    let rt = runtime_archive_path()?;
    phase("linking with cc");
    let status = std::process::Command::new("cc")
        .args([&c_path, &obj_path, &rt, "-s", "-o", out])
        .status();
    match status {
        Ok(s) if s.success() => {
            let _ = std::fs::remove_file(&obj_path);
            let _ = std::fs::remove_file(&c_path);
            Ok(())
        }
        Ok(s) => Err(NativeError::Backend(format!(
            "cc failed with {s}; kept {obj_path} and {c_path}"
        ))),
        Err(e) => Err(NativeError::Backend(format!("run cc: {e}"))),
    }
}

/// Compile a whole program: every function in the native subset plus the `exec`
/// block as the program entry. `exec` becomes a void function `midad_program_main`
/// with no parameters, and the generated C `main` calls it.
pub fn build_program_executable(program: &Program<'_>, out: &str) -> Result<(), NativeError> {
    reject_wildcard_grants(program)?;
    reject_externs(program)?;
    if !program.routes.is_empty() {
        return Err(NativeError::Unsupported(
            "a whole-program native build runs `exec`, its functions and its commands, and cannot serve HTTP (routes)".to_string(),
        ));
    }
    // `persist:` is the interpreter's: nothing in the native runtime writes the
    // `state` block back, so a native binary would run and silently lose it.
    if program.front.persist.is_some() {
        return Err(NativeError::Unsupported(
            "`persist:` is interpreter-only for now: a native build would run without saving the `state` block (run it interpreted, or drop `persist:`)".to_string(),
        ));
    }
    const ENTRY: &str = "midad_program_main";
    let mut prog = program.clone();
    // The interpreter runs `exec` and then the entry function (`entry:` or
    // `main`). Without the call, a program whose work lives in `function main()`
    // builds into a binary that exits silently.
    // state initialisers run once, before `exec`, like the interpreter
    let mut body: Vec<Stmt> = program
        .states
        .iter()
        .map(|st| Stmt::Set { name: st.name, expr: st.init.clone(), span: st.span })
        .collect();
    body.extend(program.exec.iter().cloned());
    let entry = program.front.entry.as_deref().unwrap_or("main");
    if let Some(f) = program.functions.iter().find(|f| f.name == entry) {
        if f.params.is_empty() {
            let call = Expr { kind: ExprKind::Call(entry, Vec::new()), span: program.front_span };
            body.push(Stmt::Call { expr: call, span: program.front_span });
        }
    }
    prog.functions.push(FunctionBlock {
        name: ENTRY,
        params: Vec::new(),
        ret: midad_core::ast::Type::Void,
        body,
        span: program.front_span,
        with: Vec::new(),
    });
    // Each command becomes a function of one parameter, `args`, and the
    // generated C main dispatches on argv[1] to it. `args` is a list of
    // strings, which a bare `list` annotation does not say, so its type is
    // supplied rather than inferred.
    let mut overrides: ParamMap<'_> = HashMap::new();
    let mut cmd_names: Vec<(String, String)> = Vec::new();
    for c in &program.commands {
        let fname: &'static str = Box::leak(format!("midad_cmd_{}", c.name).into_boxed_str());
        prog.functions.push(FunctionBlock {
            name: fname,
            params: vec![("args", midad_core::ast::Type::List)],
            ret: midad_core::ast::Type::Void,
            body: c.body.clone(),
            span: c.span,
            with: Vec::new(),
        });
        overrides.insert(fname, vec![Ty::ListS]);
        cmd_names.push((c.name.to_string(), fname.to_string()));
    }
    let cmd_fnames: Vec<&str> = cmd_names.iter().map(|(_, f)| f.as_str()).collect();
    let (obj, funcs) = compile_object_with(&prog, ENTRY, &cmd_fnames, &overrides)?;
    if !funcs.contains_key(ENTRY) {
        return Err(NativeError::Unsupported(
            "the `exec` block is not in the native subset: it uses a call or type the backend does not compile yet".to_string(),
        ));
    }
    let obj_path = format!("{out}.o");
    let c_path = format!("{out}.main.c");
    std::fs::write(&obj_path, &obj).map_err(|e| NativeError::Backend(format!("write {obj_path}: {e}")))?;
    let decls: String = cmd_names
        .iter()
        .map(|(_, f)| format!("void {}(long);\n", export_name(f)))
        .collect();
    let mut dispatch = String::new();
    for (name, fname) in &cmd_names {
        dispatch.push_str(&format!(
            "    if (strcmp(argv[1], \"{name}\") == 0) {{ {}(midad_rt_args_from(argc, argv, 2)); return 0; }}\n",
            export_name(fname)
        ));
    }
    // The granted paths, so the runtime can hold a native `read_file` or
    // `write_file` to the file the interpreter's check holds it to: the literal
    // path, with no symlink standing in it.
    let grant_blob = |paths: &[String]| -> String {
        let mut blob = String::new();
        for path in paths {
            for ch in path.chars() {
                match ch {
                    '\\' => blob.push_str("\\\\"),
                    '"' => blob.push_str("\\\""),
                    '\n' => blob.push_str("\\n"),
                    other => blob.push(other),
                }
            }
            blob.push_str("\\n");
        }
        blob
    };
    // Byte length of the C string the escapes above spell: each path's bytes
    // plus one newline each.
    let blob_len = |paths: &[String]| -> usize { paths.iter().map(|p| p.len() + 1).sum() };
    let read_blob = grant_blob(&program.front.permissions.fs_read);
    let write_blob = grant_blob(&program.front.permissions.fs_write);
    let db_blob = grant_blob(&program.front.permissions.db);
    // The directory the source came from, so the runtime anchors a relative
    // path and a relative grant the way the interpreter does.
    let program_dir = program.dir.to_string_lossy().into_owned();
    let dir_blob = grant_blob(std::slice::from_ref(&program_dir));
    let dir_len = program_dir.len();
    let c_src = format!(
        "/* generated by mdx: whole-program native entry */\n#include <stdio.h>\n#include <string.h>\nlong midad_rt_args_from(long, char **, long);\nvoid midad_rt_grants_set(const char *, unsigned long, const char *, unsigned long);\nvoid midad_rt_db_grants_set(const char *, unsigned long);\nvoid midad_rt_program_dir_set(const char *, unsigned long);\nvoid {0}(void);\n{1}int main(int argc, char **argv) {{\n  midad_rt_program_dir_set(\"{7}\", {8});\n  midad_rt_grants_set(\"{2}\", {3}, \"{4}\", {5});\n  midad_rt_db_grants_set(\"{9}\", {10});\n  if (argc > 1) {{\n{6}    fprintf(stderr, \"unknown command `%s`\\n\", argv[1]);\n    return 2;\n  }}\n  {0}( );\n  return 0;\n}}\n",
        export_name(ENTRY),
        decls,
        read_blob,
        blob_len(&program.front.permissions.fs_read),
        write_blob,
        blob_len(&program.front.permissions.fs_write),
        dispatch,
        dir_blob,
        dir_len,
        db_blob,
        blob_len(&program.front.permissions.db)
    );
    std::fs::write(&c_path, c_src).map_err(|e| NativeError::Backend(format!("write {c_path}: {e}")))?;
    let rt = runtime_archive_path()?;
    phase("linking with cc");
    let mut link = vec![c_path.clone(), obj_path.clone(), rt, "-s".to_string(), "-o".to_string(), out.to_string()];
    // `db.*` reaches SQLite through dlopen, which is its own library before
    // glibc 2.34; the C backend's build script passes the same flag.
    if cfg!(target_os = "linux") {
        link.push("-ldl".to_string());
    }
    let status = std::process::Command::new("cc").args(&link).status();
    match status {
        Ok(s) if s.success() => {
            let _ = std::fs::remove_file(&obj_path);
            let _ = std::fs::remove_file(&c_path);
            Ok(())
        }
        Ok(s) => Err(NativeError::Backend(format!("cc failed with {s}; kept {obj_path} and {c_path}"))),
        Err(e) => Err(NativeError::Backend(format!("run cc: {e}"))),
    }
}

struct BodyCx<'s, 'f, 'b> {
    vars: HashMap<&'s str, (Variable, Ty)>,
    builder: &'b mut FunctionBuilder<'f>,
    /// Native return type of the function being compiled (for `?`).
    fn_ret: Option<Ty>,
    /// Option/result type expected at the current argument position, so
    /// `Err(...)` and `None` arguments adopt the callee parameter's type
    /// instead of `fn_ret`.
    expect: Option<Ty>,
    /// Err payload type of each result-typed local in scope.
    err_env: HashMap<&'s str, Ty>,
    /// The program's `html:NAME` templates, for `html("NAME")`.
    html: &'s [HtmlTemplate<'s>],
    /// `state` block cells: a data slot each, shared by every function, the way
    /// the interpreter shares one global.
    states: &'s HashMap<String, (cranelift_module::DataId, Ty)>,
    /// `ai:intent` blocks: a native build has no model, so a call lowers to the
    /// intent's own fallback, exactly what the interpreter returns with no model
    /// configured.
    intents: &'s [midad_core::ast::AiIntent<'s>],
    /// The (head, exit) blocks of every `while` currently being built, innermost
    /// last, so `continue` can jump to the test and `break` to the exit.
    loops: Vec<(cranelift_codegen::ir::Block, cranelift_codegen::ir::Block, Vec<&'s str>)>,
}

/// A string literal as a data-section block with refcount -1 (never freed).
fn emit_static_str<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    module: &mut M,
    text: &str,
) -> Result<cranelift_codegen::ir::Value, NativeError> {
    let id = DATA_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dname = format!("midad_str_{id}");
    let data_id = module
        .declare_data(&dname, Linkage::Local, false, false)
        .map_err(|e| NativeError::Backend(e.to_string()))?;
    let mut desc = cranelift_module::DataDescription::new();
    desc.define(block_of(text).into_boxed_slice());
    module
        .define_data(data_id, &desc)
        .map_err(|e| NativeError::Backend(e.to_string()))?;
    let gv = module.declare_data_in_func(data_id, cx.builder.func);
    Ok(cx.builder.ins().global_value(types::I64, gv))
}

/// Any value an html template hole can insert, as a string block.
fn emit_to_str<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    v: V,
    helpers: &Helpers,
    module: &mut M,
) -> Result<V, NativeError> {
    let (id, arg) = match v.ty {
        Ty::Str => return Ok(v),
        Ty::Int => (helpers.int_to_str, v.val),
        Ty::Bool => (helpers.bool_to_str, cx.builder.ins().uextend(types::I64, v.val)),
        Ty::Float => (helpers.float_to_str, v.val),
        other => {
            return Err(NativeError::Unsupported(format!(
                "an html template cannot insert a {other:?} value in the native subset"
            )))
        }
    };
    let callee = module.declare_func_in_func(id, cx.builder.func);
    let call = cx.builder.ins().call(callee, &[arg]);
    drop_temp(cx, v, helpers, module);
    match cx.builder.inst_results(call).first().copied() {
        Some(r) => Ok(V { val: r, ty: Ty::Str, owned: true }),
        None => Err(NativeError::Backend("html hole conversion produced no value".into())),
    }
}

/// A template loop the emitter is inside: its list, its index, the current item
/// binding, and the block index its `end` names.
struct HtmlLoop {
    list: cranelift_frontend::Variable,
    idx: cranelift_frontend::Variable,
    item: cranelift_frontend::Variable,
    elem: Ty,
    end: usize,
    /// The binding the loop's name had before the loop, put back when it ends.
    prev: Option<(cranelift_frontend::Variable, Ty)>,
}

/// The block for one instruction index, created on first use.
///
/// Every label carries the output buffer as its only parameter: that is the phi
/// a jump target needs, and it keeps the buffer out of a local that different
/// paths would have to agree on.
fn html_label(
    cx: &mut BodyCx<'_, '_, '_>,
    labels: &mut HashMap<usize, cranelift_codegen::ir::Block>,
    seal: &mut Vec<cranelift_codegen::ir::Block>,
    at: usize,
) -> cranelift_codegen::ir::Block {
    if let Some(b) = labels.get(&at) {
        return *b;
    }
    let b = cx.builder.create_block();
    cx.builder.append_block_param(b, types::I64);
    labels.insert(at, b);
    seal.push(b);
    b
}


/// A render buffer: one growable allocation for the whole render.
fn html_buf_new<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    hint: i64,
    helpers: &Helpers,
    module: &mut M,
) -> Result<cranelift_codegen::ir::Value, NativeError> {
    let callee = module.declare_func_in_func(helpers.buf_new, cx.builder.func);
    let h = cx.builder.ins().iconst(types::I64, hint);
    let call = cx.builder.ins().call(callee, &[h]);
    cx.builder.inst_results(call)
        .first()
        .copied()
        .ok_or_else(|| NativeError::Backend("buf_new produced no value".into()))
}

/// Append a piece to the render buffer, escaped unless it is raw, and release
/// the piece's temporary string. Nothing is allocated per append.
fn html_buf_put<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    buf: cranelift_codegen::ir::Value,
    piece: V,
    escaped: bool,
    helpers: &Helpers,
    module: &mut M,
) -> Result<(), NativeError> {
    let id = if escaped { helpers.buf_put_escaped } else { helpers.buf_put };
    let callee = module.declare_func_in_func(id, cx.builder.func);
    cx.builder.ins().call(callee, &[buf, piece.val]);
    drop_temp(cx, piece, helpers, module);
    Ok(())
}

/// The string a render returns: the buffer becomes one block.
fn html_buf_done<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    buf: cranelift_codegen::ir::Value,
    helpers: &Helpers,
    module: &mut M,
) -> Result<V, NativeError> {
    let callee = module.declare_func_in_func(helpers.buf_done, cx.builder.func);
    let call = cx.builder.ins().call(callee, &[buf]);
    match cx.builder.inst_results(call).first().copied() {
        Some(r) => Ok(V { val: r, ty: Ty::Str, owned: true }),
        None => Err(NativeError::Backend("buf_done produced no value".into())),
    }
}

/// One list item, typed. A string element stays borrowed: the list keeps its
/// reference for as long as it lives, which is the whole loop.
fn html_list_at<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    list: cranelift_codegen::ir::Value,
    idx: cranelift_codegen::ir::Value,
    elem: Ty,
    helpers: &Helpers,
    module: &mut M,
) -> Result<V, NativeError> {
    let callee = module.declare_func_in_func(helpers.list_at, cx.builder.func);
    let call = cx.builder.ins().call(callee, &[list, idx]);
    let r = match cx.builder.inst_results(call).first().copied() {
        Some(r) => r,
        None => return Err(NativeError::Backend("list_at produced no value".into())),
    };
    Ok(match elem {
        Ty::Float => V::plain(cx.builder.ins().bitcast(types::F64, MemFlags::new(), r), Ty::Float),
        Ty::Str => V::plain(r, Ty::Str),
        _ => V::plain(r, Ty::Int),
    })
}

/// Render a template from its instruction list (`html::program`).
///
/// This is the Cranelift half of what the C backend does by emitting the list
/// as statements: a block per jump target, the output buffer passed along as
/// that block's parameter, and a loop that keeps its list, its index and the
/// current item in locals, the way the language's own `while` does.
fn emit_html_ops<'s, M: Module>(
    cx: &mut BodyCx<'s, '_, '_>,
    ops: &[midad_core::html::Op<'s>],
    sites: &[midad_core::html::Site<'s, '_>],
    funcs: &HashMap<String, FuncSig>,
    helpers: &Helpers,
    module: &mut M,
) -> Result<V, NativeError> {
    let mut labels: HashMap<usize, cranelift_codegen::ir::Block> = HashMap::new();
    let mut seal: Vec<cranelift_codegen::ir::Block> = Vec::new();
    // Owned locals to release where a loop exits: the list, when the loop owns
    // the only reference to it.
    let mut drops: HashMap<usize, Vec<(cranelift_frontend::Variable, Ty)>> = HashMap::new();
    let mut loops: Vec<HtmlLoop> = Vec::new();
    // One growable buffer for the whole render, pre-sized from the template's
    // static text: a literal or a hole is copied in once, with no block per
    // piece and no copy of the accumulated text per append.
    let hint: i64 = ops
        .iter()
        .map(|op| match op {
            midad_core::html::Op::Lit(t) => t.len() as i64,
            _ => 8,
        })
        .sum();
    let mut acc = html_buf_new(cx, hint, helpers, module)?;
    let mut reachable = true;

    for (i, op) in ops.iter().enumerate() {
        if labels.contains_key(&i) {
            let blk = match labels.get(&i) {
                Some(b) => *b,
                None => return Err(NativeError::Backend("template label vanished".into())),
            };
            if reachable {
                cx.builder.ins().jump(blk, &[BlockArg::Value(acc)]);
            }
            cx.builder.switch_to_block(blk);
            let p = match cx.builder.block_params(blk).first() {
                Some(p) => *p,
                None => return Err(NativeError::Backend("template label has no buffer".into())),
            };
            acc = p;
            reachable = true;
            if let Some(ds) = drops.remove(&i) {
                for (var, ty) in ds {
                    let v = cx.builder.use_var(var);
                    emit_decref_ty(cx, v, ty, helpers, module);
                }
            }
        }
        if !reachable {
            // Nothing here runs: every path left through a jump.
            continue;
        }
        match op {
            midad_core::html::Op::Lit(text) => {
                let piece = V::plain(emit_static_str(cx, module, text)?, Ty::Str);
                html_buf_put(cx, acc, piece, false, helpers, module)?;
            }
            midad_core::html::Op::Hole { site } => {
                let site = match sites.get(*site) {
                    Some(s) => s,
                    None => {
                        return Err(NativeError::Backend("template op and sites disagree".into()))
                    }
                };
                let v = build_expr(cx, site.expr, funcs, helpers, module)?;
                let s = emit_to_str(cx, v, helpers, module)?;
                html_buf_put(cx, acc, s, !site.raw, helpers, module)?;
            }
            midad_core::html::Op::JumpIfFalse { site, target } => {
                let site = match sites.get(*site) {
                    Some(s) => s,
                    None => {
                        return Err(NativeError::Backend("template op and sites disagree".into()))
                    }
                };
                let c = build_expr(cx, site.expr, funcs, helpers, module)?;
                if c.ty != Ty::Bool {
                    return Err(NativeError::Unsupported(format!(
                        "a template `if` needs a boolean in the native subset, got {:?}",
                        c.ty
                    )));
                }
                let tgt = html_label(cx, &mut labels, &mut seal, *target);
                let cont = cx.builder.create_block();
                cx.builder.append_block_param(cont, types::I64);
                seal.push(cont);
                cx.builder.ins().brif(
                    c.val,
                    cont,
                    &[BlockArg::Value(acc)],
                    tgt,
                    &[BlockArg::Value(acc)],
                );
                cx.builder.switch_to_block(cont);
                let p = match cx.builder.block_params(cont).first() {
                    Some(p) => *p,
                    None => return Err(NativeError::Backend("branch has no buffer".into())),
                };
                acc = p;
            }
            midad_core::html::Op::Jump(target) => {
                let tgt = html_label(cx, &mut labels, &mut seal, *target);
                cx.builder.ins().jump(tgt, &[BlockArg::Value(acc)]);
                reachable = false;
            }
            midad_core::html::Op::Iter { site, var, end } => {
                let site = match sites.get(*site) {
                    Some(s) => s,
                    None => {
                        return Err(NativeError::Backend("template op and sites disagree".into()))
                    }
                };
                let l = build_expr(cx, site.expr, funcs, helpers, module)?;
                let elem = match l.ty {
                    Ty::ListS => Ty::Str,
                    Ty::ListI => Ty::Int,
                    Ty::ListF => Ty::Float,
                    other => {
                        return Err(NativeError::Unsupported(format!(
                            "a template `for` loop over a {other:?} list: the native subset has no dynamic values, so a loop binds strings, numbers or floats"
                        )))
                    }
                };
                let list_var = cx.builder.declare_var(types::I64);
                cx.builder.def_var(list_var, l.val);
                let idx_var = cx.builder.declare_var(types::I64);
                let zero = cx.builder.ins().iconst(types::I64, 0);
                cx.builder.def_var(idx_var, zero);
                let item_var = cx.builder.declare_var(elem.cl());
                let start = html_label(cx, &mut labels, &mut seal, i + 1);
                let end_blk = html_label(cx, &mut labels, &mut seal, *end);
                let callee = module.declare_func_in_func(helpers.list_len, cx.builder.func);
                let call = cx.builder.ins().call(callee, &[l.val]);
                let len = match cx.builder.inst_results(call).first().copied() {
                    Some(v) => v,
                    None => return Err(NativeError::Backend("list_len produced no value".into())),
                };
                let empty = cx.builder.ins().icmp(IntCC::Equal, len, zero);
                let head = cx.builder.create_block();
                seal.push(head);
                cx.builder.ins().brif(
                    empty,
                    end_blk,
                    &[BlockArg::Value(acc)],
                    head,
                    &[],
                );
                cx.builder.switch_to_block(head);
                let first = html_list_at(cx, l.val, zero, elem, helpers, module)?;
                cx.builder.def_var(item_var, first.val);
                if l.owned {
                    drops.entry(*end).or_default().push((list_var, l.ty));
                }
                let prev = cx.vars.insert(var, (item_var, elem));
                loops.push(HtmlLoop {
                    list: list_var,
                    idx: idx_var,
                    item: item_var,
                    elem,
                    end: *end,
                    prev,
                });
                cx.builder.ins().jump(start, &[BlockArg::Value(acc)]);
                reachable = false;
            }
            midad_core::html::Op::Next { var, start } => {
                let slot = match loops.pop() {
                    Some(s) => s,
                    None => {
                        return Err(NativeError::Backend("template `Next` without a loop".into()))
                    }
                };
                let idx = cx.builder.use_var(slot.idx);
                let one = cx.builder.ins().iconst(types::I64, 1);
                let next = cx.builder.ins().iadd(idx, one);
                cx.builder.def_var(slot.idx, next);
                let list = cx.builder.use_var(slot.list);
                let callee = module.declare_func_in_func(helpers.list_len, cx.builder.func);
                let call = cx.builder.ins().call(callee, &[list]);
                let len = match cx.builder.inst_results(call).first().copied() {
                    Some(v) => v,
                    None => return Err(NativeError::Backend("list_len produced no value".into())),
                };
                let more = cx.builder.ins().icmp(IntCC::SignedLessThan, next, len);
                let start_blk = html_label(cx, &mut labels, &mut seal, *start);
                let end_blk = html_label(cx, &mut labels, &mut seal, slot.end);
                let body = cx.builder.create_block();
                seal.push(body);
                cx.builder.ins().brif(
                    more,
                    body,
                    &[],
                    end_blk,
                    &[BlockArg::Value(acc)],
                );
                cx.builder.switch_to_block(body);
                let item = html_list_at(cx, list, next, slot.elem, helpers, module)?;
                cx.builder.def_var(slot.item, item.val);
                cx.builder.ins().jump(start_blk, &[BlockArg::Value(acc)]);
                reachable = false;
                // The loop's name goes out of scope with its `Next`.
                match slot.prev {
                    Some((v, t)) => {
                        cx.vars.insert(var, (v, t));
                    }
                    None => {
                        cx.vars.remove(var);
                    }
                }
            }
        }
    }

    // The exit: a template can end on a loop's `end`, or on the tail of an
    // `else`, so the last block is whichever one the list names for the end.
    if labels.contains_key(&ops.len()) {
        let exit = html_label(cx, &mut labels, &mut seal, ops.len());
        if reachable {
            cx.builder.ins().jump(exit, &[BlockArg::Value(acc)]);
        }
        cx.builder.switch_to_block(exit);
        let p = match cx.builder.block_params(exit).first() {
            Some(p) => *p,
            None => return Err(NativeError::Backend("template exit has no buffer".into())),
        };
        acc = p;
        if let Some(ds) = drops.remove(&ops.len()) {
            for (var, ty) in ds {
                let v = cx.builder.use_var(var);
                emit_decref_ty(cx, v, ty, helpers, module);
            }
        }
    } else if !reachable {
        // Nothing after this point runs; keep the function's shape valid.
        let dead = cx.builder.create_block();
        cx.builder.switch_to_block(dead);
        acc = html_buf_new(cx, 0, helpers, module)?;
    }
    for b in seal {
        cx.builder.seal_block(b);
    }
    html_buf_done(cx, acc, helpers, module)
}

/// Load a state cell as a typed value. The slot always holds an i64: a block
/// pointer for a string/list/map/result, the bits for a float, 0/1 for a bool.
fn emit_state_load<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    id: cranelift_module::DataId,
    ty: Ty,
    module: &mut M,
) -> cranelift_codegen::ir::Value {
    let gv = module.declare_data_in_func(id, cx.builder.func);
    let addr = cx.builder.ins().global_value(types::I64, gv);
    let raw = cx.builder.ins().load(types::I64, MemFlags::new(), addr, 0);
    slot_to_ty(cx, raw, ty)
}

/// Store a typed value into a state cell.
fn emit_state_store<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    id: cranelift_module::DataId,
    ty: Ty,
    val: cranelift_codegen::ir::Value,
    module: &mut M,
) {
    let bits = ty_to_slot(cx, val, ty);
    let gv = module.declare_data_in_func(id, cx.builder.func);
    let addr = cx.builder.ins().global_value(types::I64, gv);
    cx.builder.ins().store(MemFlags::new(), bits, addr, 0);
}

fn slot_to_ty(cx: &mut BodyCx<'_, '_, '_>, raw: cranelift_codegen::ir::Value, ty: Ty) -> cranelift_codegen::ir::Value {
    match ty {
        Ty::Float => cx.builder.ins().bitcast(types::F64, MemFlags::new(), raw),
        Ty::Bool => cx.builder.ins().ireduce(types::I8, raw),
        _ => raw,
    }
}

fn ty_to_slot(cx: &mut BodyCx<'_, '_, '_>, val: cranelift_codegen::ir::Value, ty: Ty) -> cranelift_codegen::ir::Value {
    match ty {
        Ty::Float => cx.builder.ins().bitcast(types::I64, MemFlags::new(), val),
        Ty::Bool => cx.builder.ins().uextend(types::I64, val),
        _ => val,
    }
}

fn emit_incref<M: Module>(cx: &mut BodyCx<'_, '_, '_>, val: cranelift_codegen::ir::Value, helpers: &Helpers, module: &mut M) {
    let callee = module.declare_func_in_func(helpers.incref, cx.builder.func);
    cx.builder.ins().call(callee, &[val]);
}

fn emit_decref<M: Module>(cx: &mut BodyCx<'_, '_, '_>, val: cranelift_codegen::ir::Value, helpers: &Helpers, module: &mut M) {
    let callee = module.declare_func_in_func(helpers.decref, cx.builder.func);
    cx.builder.ins().call(callee, &[val]);
}

/// Decrement a block whose layout needs its own release path (maps release
/// the keys they own; everything else uses the plain block decref).
fn emit_decref_ty<M: Module>(cx: &mut BodyCx<'_, '_, '_>, val: cranelift_codegen::ir::Value, ty: Ty, helpers: &Helpers, module: &mut M) {
    let id = if ty == Ty::MapS {
        helpers.map_decref
    } else if ty == Ty::MapStr {
        helpers.map_decref_str
    } else if ty == Ty::ListS {
        helpers.str_list_decref
    } else if ty.is_res() {
        helpers.res_decref
    } else {
        helpers.decref
    };
    let callee = module.declare_func_in_func(id, cx.builder.func);
    cx.builder.ins().call(callee, &[val]);
}

fn emit_empty<M: Module>(cx: &mut BodyCx<'_, '_, '_>, helpers: &Helpers, module: &mut M) -> Result<cranelift_codegen::ir::Value, NativeError> {
    let callee = module.declare_func_in_func(helpers.empty, cx.builder.func);
    let call = cx.builder.ins().call(callee, &[]);
    match cx.builder.inst_results(call).first() {
        Some(v) => Ok(*v),
        None => Err(NativeError::Backend("empty helper produced no value".into())),
    }
}

fn emit_opt_none<M: Module>(cx: &mut BodyCx<'_, '_, '_>, helpers: &Helpers, module: &mut M) -> Result<cranelift_codegen::ir::Value, NativeError> {
    let callee = module.declare_func_in_func(helpers.opt_none, cx.builder.func);
    let call = cx.builder.ins().call(callee, &[]);
    match cx.builder.inst_results(call).first() {
        Some(v) => Ok(*v),
        None => Err(NativeError::Backend("opt_none helper produced no value".into())),
    }
}

/// Take ownership of a value for storage/passing/return: incref a borrowed
/// string so the new reference is owned.
fn own<M: Module>(cx: &mut BodyCx<'_, '_, '_>, v: V, helpers: &Helpers, module: &mut M) -> cranelift_codegen::ir::Value {
    if v.ty.is_ptr() && !v.owned {
        emit_incref(cx, v.val, helpers, module);
    }
    v.val
}

/// Decref every string variable currently in the map. Variables are defined
/// at declaration (empty string) or as params, so every var in the map is
/// defined on every path that reaches this point.
fn decref_introduced<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    keep: &[&str],
    helpers: &Helpers,
    module: &mut M,
) {
    let introduced: Vec<(Variable, Ty)> = cx
        .vars
        .iter()
        .filter(|(k, (_, t))| t.is_ptr() && !keep.contains(k))
        .map(|(_, (v, t))| (*v, *t))
        .collect();
    for (var, ty) in introduced {
        let val = cx.builder.use_var(var);
        emit_decref_ty(cx, val, ty, helpers, module);
    }
}

fn decref_all<M: Module>(cx: &mut BodyCx<'_, '_, '_>, helpers: &Helpers, module: &mut M) {
    let ptr_vars: Vec<(Variable, Ty)> = cx
        .vars
        .values()
        .filter(|(_, t)| t.is_ptr())
        .map(|(v, t)| (*v, *t))
        .collect();
    for (var, ty) in ptr_vars {
        let val = cx.builder.use_var(var);
        emit_decref_ty(cx, val, ty, helpers, module);
    }
}

/// Decref an owned temporary that was consumed but not stored.
fn drop_temp<M: Module>(cx: &mut BodyCx<'_, '_, '_>, v: V, helpers: &Helpers, module: &mut M) {
    if v.ty.is_ptr() && v.owned {
        emit_decref_ty(cx, v.val, v.ty, helpers, module);
    }
}

/// Call a runtime builder that borrows its container and returns a reference
/// the caller owns: `list_push`, `list_set`, `map_put`.
///
/// The convention, stated once so no call site has to remember it: the
/// container goes in as a borrow, and the reference that comes back is ours.
/// The runtime may build in place (handing back the same block, one reference
/// added) or copy, so the reference we passed in is always still ours to
/// release, and this is the only place that releases it. A call site that
/// skipped the release would leave one reference on the container per call,
/// and the container would outlive the loop that built it.
fn emit_builder_call<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    helper: FuncId,
    container: V,
    rest: &[cranelift_codegen::ir::Value],
    out_ty: Ty,
    helpers: &Helpers,
    module: &mut M,
) -> Result<V, NativeError> {
    let callee = module.declare_func_in_func(helper, cx.builder.func);
    let mut args: Vec<cranelift_codegen::ir::Value> = Vec::with_capacity(rest.len() + 1);
    args.push(container.val);
    args.extend_from_slice(rest);
    let call = cx.builder.ins().call(callee, &args);
    let raw = match cx.builder.inst_results(call).first().copied() {
        Some(r) => r,
        None => return Err(NativeError::Backend("builder produced no value".into())),
    };
    drop_temp(cx, container, helpers, module);
    Ok(V { val: raw, ty: out_ty, owned: true })
}

/// Extract the Ok payload of a result into a fresh owned V, releasing the
/// caller's reference to the result block. Only valid when the value is Ok.
fn extract_res_payload<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    v: V,
    helpers: &Helpers,
    module: &mut M,
) -> Result<V, NativeError> {
    let owned_v = own(cx, v, helpers, module);
    let callee = module.declare_func_in_func(helpers.res_payload, cx.builder.func);
    let call = cx.builder.ins().call(callee, &[owned_v]);
    let results = cx.builder.inst_results(call);
    let raw = match results.first() {
        Some(r) => *r,
        None => return Err(NativeError::Backend("res_payload produced no value".into())),
    };
    match v.ty {
        // the payload is a string block owned by the result: take a fresh
        // reference, then release the result (and its payload reference)
        Ty::ResS => {
            emit_incref(cx, raw, helpers, module);
            emit_decref_ty(cx, owned_v, v.ty, helpers, module);
            Ok(V { val: raw, ty: Ty::Str, owned: true })
        }
        Ty::ResI | Ty::ResF | Ty::ResB => {
            emit_decref_ty(cx, owned_v, v.ty, helpers, module);
            Ok(match v.ty {
                Ty::ResI => V::plain(raw, Ty::Int),
                Ty::ResF => V::plain(
                    cx.builder.ins().bitcast(types::F64, cranelift_codegen::ir::MemFlags::new(), raw),
                    Ty::Float,
                ),
                _ => {
                    let z = cx.builder.ins().iconst(types::I64, 0);
                    V::plain(cx.builder.ins().icmp(IntCC::NotEqual, raw, z), Ty::Bool)
                }
            })
        }
        _ => Err(NativeError::Backend("extract_res_payload on non-result".into())),
    }
}

fn declare_var<'f>(
    b: &mut FunctionBuilder<'_>,
    name: &'f str,
    ty: Ty,
    vars: &mut HashMap<&'f str, (Variable, Ty)>,
) {
    if vars.contains_key(name) {
        return;
    }
    let v = b.declare_var(ty.cl());
    vars.insert(name, (v, ty));
}

#[allow(clippy::too_many_arguments)] // the tables a body needs are passed explicitly
fn build_body<'s, M: Module>(
    b: &mut FunctionBuilder<'_>,
    f: &FunctionBlock<'s>,
    funcs: &HashMap<String, FuncSig>,
    helpers: &Helpers,
    html: &'s [HtmlTemplate<'s>],
    states: &'s HashMap<String, (cranelift_module::DataId, Ty)>,
    intents: &'s [midad_core::ast::AiIntent<'s>],
    module: &mut M,
) -> Result<(), NativeError> {
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    b.seal_block(entry);

    let sig_params: Vec<Ty> = match funcs.get(f.name) {
        Some(s) => s.params.clone(),
        None => return Err(NativeError::UnknownFunction(f.name.to_string())),
    };
    let mut vars: HashMap<&str, (Variable, Ty)> = HashMap::new();
    for (i, (name, _)) in f.params.iter().enumerate() {
        let ty = match sig_params.get(i) {
            Some(t) => *t,
            None => return Err(NativeError::Backend("param sig missing".into())),
        };
        declare_var(b, name, ty, &mut vars);
        let (v, _) = *match vars.get(name) {
            Some(v) => v,
            None => return Err(NativeError::Backend("param var missing".into())),
        };
        let pv = b.block_params(entry)[i];
        b.def_var(v, pv);
    }
    let fret = funcs.get(f.name).and_then(|s| s.ret);
    let mut err_env: HashMap<&str, Ty> = HashMap::new();
    if let Some(sig) = funcs.get(f.name) {
        for (i, (name, _)) in f.params.iter().enumerate() {
            if let (Some(t), Some(Some(e))) = (sig_params.get(i), sig.param_errs.get(i)) {
                if t.is_res() {
                    err_env.insert(name, *e);
                }
            }
        }
    }
    let mut cx = BodyCx { vars, builder: b, fn_ret: fret, expect: None, err_env, html, states, intents, loops: Vec::new() };
    let terminated = build_stmts(&mut cx, &f.body, funcs, helpers, module)?;
    if !terminated {
        // Falling off the end: decref locals, then return a zero value of the
        // declared type.
        let ret = fret;
        let z = match ret {
            None => None,
            Some(t) => Some(zero(&mut cx, t, helpers, module)?),
        };
        decref_all(&mut cx, helpers, module);
        match z {
            None => {
                cx.builder.ins().return_(&[]);
            }
            Some(z) => {
                cx.builder.ins().return_(&[z]);
            }
        }
    }
    Ok(())
}

fn zero<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    t: Ty,
    helpers: &Helpers,
    module: &mut M,
) -> Result<cranelift_codegen::ir::Value, NativeError> {
    match t {
        Ty::Int | Ty::Bool => Ok(cx.builder.ins().iconst(t.cl(), 0)),
        Ty::Float => Ok(cx.builder.ins().f64const(0.0)),
        // the shared static empty string (refcount -1, never freed)
        Ty::Str => emit_empty(cx, helpers, module),
        Ty::OptS | Ty::OptI | Ty::OptF | Ty::OptB => emit_opt_none(cx, helpers, module),
        Ty::ListI | Ty::ListS | Ty::ListF => emit_list_new(cx, helpers, module),
        Ty::MapS | Ty::MapStr => emit_map_new(cx, helpers, module),
        // a variable is declared with a type the checker wrote down, so its
        // result always names an Ok payload; nothing to zero for the unknown one
        Ty::ResAny => Err(NativeError::Backend(
            "a variable cannot hold a result whose Ok payload type is unknown".into(),
        )),
        // a throwaway Ok(0) block; every declared variable holds a valid result
        Ty::ResI | Ty::ResF | Ty::ResB | Ty::ResS => {
            let z = cx.builder.ins().iconst(types::I64, 0);
            let callee = module.declare_func_in_func(helpers.res_ok_i64, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[z]);
            match cx.builder.inst_results(call).first() {
                Some(v) => Ok(*v),
                None => Err(NativeError::Backend("res_ok_i64 produced no value".into())),
            }
        }
    }
}

fn emit_map_new<M: Module>(cx: &mut BodyCx<'_, '_, '_>, helpers: &Helpers, module: &mut M) -> Result<cranelift_codegen::ir::Value, NativeError> {
    let callee = module.declare_func_in_func(helpers.map_new, cx.builder.func);
    let call = cx.builder.ins().call(callee, &[]);
    let results = cx.builder.inst_results(call);
    match results.first() {
        Some(r) => Ok(*r),
        None => Err(NativeError::Backend("map_new produced no value".into())),
    }
}

fn emit_list_new<M: Module>(cx: &mut BodyCx<'_, '_, '_>, helpers: &Helpers, module: &mut M) -> Result<cranelift_codegen::ir::Value, NativeError> {
    let callee = module.declare_func_in_func(helpers.list_new, cx.builder.func);
    let call = cx.builder.ins().call(callee, &[]);
    let results = cx.builder.inst_results(call);
    match results.first() {
        Some(r) => Ok(*r),
        None => Err(NativeError::Backend("list_new produced no value".into())),
    }
}

/// Returns true when every path through `stmts` ends in a return.
/// The Err payload type of an expression that evaluates to a result.
fn err_ty_of(e: &Expr<'_>, cx: &BodyCx<'_, '_, '_>, funcs: &HashMap<String, FuncSig>) -> Option<Ty> {
    match &e.kind {
        ExprKind::Ident(n) => cx.err_env.get(n).copied(),
        ExprKind::Call(name, args) if *name == "Err" && args.len() == 1 => match &args[0].kind {
            ExprKind::Int(_) => Some(Ty::Int),
            ExprKind::Float(_) => Some(Ty::Float),
            ExprKind::Bool(_) => Some(Ty::Bool),
            ExprKind::Str(_) => Some(Ty::Str),
            ExprKind::List(_) => Some(Ty::ListI),
            ExprKind::Map(_) => Some(Ty::MapS),
            ExprKind::Call(sn, sargs) if *sn == "Some" && sargs.len() == 1 => match &sargs[0].kind {
                ExprKind::Int(_) => Some(Ty::OptI),
                ExprKind::Float(_) => Some(Ty::OptF),
                ExprKind::Bool(_) => Some(Ty::OptB),
                ExprKind::Str(_) => Some(Ty::OptS),
                ExprKind::Ident(n) => cx
                    .vars
                    .get(n)
                    .map(|(_, t)| *t)
                    .and_then(|t| match t {
                        Ty::Int => Some(Ty::OptI),
                        Ty::Float => Some(Ty::OptF),
                        Ty::Bool => Some(Ty::OptB),
                        Ty::Str => Some(Ty::OptS),
                        _ => None,
                    }),
                _ => None,
            },
            ExprKind::Ident(n) => cx
                .vars
                .get(n)
                .map(|(_, t)| *t)
                .filter(|t| {
                    matches!(
                        t,
                        Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::ListI | Ty::MapS
                            | Ty::OptS | Ty::OptI | Ty::OptF | Ty::OptB
                    )
                }),
            _ => None,
        },
        ExprKind::Call(name, _) => funcs.get(*name).and_then(|s| s.ret_err),
        _ => None,
    }
}

fn build_stmts<'s, M: Module>(
    cx: &mut BodyCx<'s, '_, '_>,
    stmts: &[Stmt<'s>],
    funcs: &HashMap<String, FuncSig>,
    helpers: &Helpers,
    module: &mut M,
) -> Result<bool, NativeError> {
    for (i, s) in stmts.iter().enumerate() {
        match s {
            // assignment to a `state` variable: write the cell, releasing the
            // value it held (a string/list/map cell owns one reference)
            Stmt::Set { name, expr, .. }
                if !cx.vars.contains_key(*name) && cx.states.contains_key(*name) =>
            {
                let (id, ty) = match cx.states.get(*name).copied() {
                    Some(s) => s,
                    None => return Err(NativeError::Backend("state cell missing".into())),
                };
                let v = build_expr(cx, expr, funcs, helpers, module)?;
                if v.ty != ty {
                    return Err(NativeError::Unsupported(format!(
                        "assigning a {0:?} to state `{name}`, which holds a {1:?}",
                        v.ty, ty
                    )));
                }
                let stored = own(cx, v, helpers, module);
                if ty.is_ptr() {
                    // Release what the cell held. A cell starts as a zeroed data
                    // slot, so a null pointer means "never written" and must not
                    // be decref'd; the shared static empty block stands in for it
                    // because releasing a static block is a no-op.
                    let gv = module.declare_data_in_func(id, cx.builder.func);
                    let addr = cx.builder.ins().global_value(types::I64, gv);
                    let raw = cx.builder.ins().load(types::I64, MemFlags::new(), addr, 0);
                    let z = cx.builder.ins().iconst(types::I64, 0);
                    let is_null = cx.builder.ins().icmp(IntCC::Equal, raw, z);
                    let empty = emit_empty(cx, helpers, module)?;
                    let safe = cx.builder.ins().select(is_null, empty, raw);
                    let old = slot_to_ty(cx, safe, ty);
                    emit_decref_ty(cx, old, ty, helpers, module);
                }
                emit_state_store(cx, id, ty, stored, module);
            }
            Stmt::Let { name, expr, .. } | Stmt::Set { name, expr, .. } => {
                let v = build_expr(cx, expr, funcs, helpers, module)?;
                if v.ty.is_res() {
                    if let Some(e) = err_ty_of(expr, cx, funcs) {
                        cx.err_env.insert(name, e);
                    }
                }
                let var = if let Some((var, ty)) = cx.vars.get(name).copied() {
                    if ty != v.ty {
                        return Err(NativeError::Unsupported(format!(
                            "variable {name} changes type in native subset"
                        )));
                    }
                    var
                } else {
                    declare_var(cx.builder, name, v.ty, &mut cx.vars);
                    let (var, _) = *match cx.vars.get(name) {
                        Some(v) => v,
                        None => return Err(NativeError::Backend("var missing".into())),
                    };
                    // strings/options are always initialized (to the shared
                    // empty / None sentinel) so use_var is defined on every
                    // path from here on
                    if v.ty == Ty::Str {
                        let e = emit_empty(cx, helpers, module)?;
                        cx.builder.def_var(var, e);
                    } else if v.ty.is_opt() {
                        let e = emit_opt_none(cx, helpers, module)?;
                        cx.builder.def_var(var, e);
                    } else if v.ty == Ty::ListI || v.ty == Ty::ListS || v.ty == Ty::ListF {
                        let e = emit_list_new(cx, helpers, module)?;
                        cx.builder.def_var(var, e);
                    } else if v.ty == Ty::MapS || v.ty == Ty::MapStr {
                        // a map of strings is declared the same way: the slot
                        // must hold a real map before the first store releases
                        // what it replaced
                        let e = emit_map_new(cx, helpers, module)?;
                        cx.builder.def_var(var, e);
                    } else if v.ty.is_res() {
                        let z = cx.builder.ins().iconst(types::I64, 0);
                        let callee = module.declare_func_in_func(helpers.res_ok_i64, cx.builder.func);
                        let call = cx.builder.ins().call(callee, &[z]);
                        match cx.builder.inst_results(call).first() {
                            Some(e) => cx.builder.def_var(var, *e),
                            None => return Err(NativeError::Backend("res_ok_i64 produced no value".into())),
                        }
                    }
                    var
                };
                let stored = own(cx, v, helpers, module);
                if v.ty.is_ptr() {
                    let old = cx.builder.use_var(var);
                    emit_decref_ty(cx, old, v.ty, helpers, module);
                }
                cx.builder.def_var(var, stored);
            }
            Stmt::Return { expr, .. } => {
                match expr {
                    Some(e) => {
                        let v = build_expr(cx, e, funcs, helpers, module)?;
                        let out = own(cx, v, helpers, module);
                        decref_all(cx, helpers, module);
                        cx.builder.ins().return_(&[out]);
                    }
                    None => {
                        decref_all(cx, helpers, module);
                        cx.builder.ins().return_(&[]);
                    }
                }
                return Ok(i + 1 == stmts.len());
            }
            Stmt::If { cond, then, els, .. } => {
                let c = build_expr(cx, cond, funcs, helpers, module)?;
                if c.ty != Ty::Bool {
                    return Err(NativeError::Unsupported(
                        "if condition must be boolean in native subset".into(),
                    ));
                }
                let then_b = cx.builder.create_block();
                let else_b = cx.builder.create_block();
                let merge = cx.builder.create_block();
                cx.builder.ins().brif(c.val, then_b, &[], else_b, &[]);

                let pre_if: Vec<&str> = cx.vars.keys().copied().collect();
                cx.builder.switch_to_block(then_b);
                cx.builder.seal_block(then_b);
                let t_term = build_stmts(cx, then, funcs, helpers, module)?;
                if !t_term {
                    decref_introduced(cx, &pre_if, helpers, module);
                    cx.builder.ins().jump(merge, &[]);
                }
                cx.vars.retain(|k, _| pre_if.contains(k));

                cx.builder.switch_to_block(else_b);
                cx.builder.seal_block(else_b);
                let e_term = build_stmts(cx, els, funcs, helpers, module)?;
                if !e_term {
                    decref_introduced(cx, &pre_if, helpers, module);
                    cx.builder.ins().jump(merge, &[]);
                }
                cx.vars.retain(|k, _| pre_if.contains(k));

                cx.builder.switch_to_block(merge);
                if t_term && e_term {
                    if i + 1 == stmts.len() {
                        cx.builder.seal_block(merge);
                        return Ok(true);
                    }
                    return Err(NativeError::Unsupported(
                        "unreachable statements after diverging if".into(),
                    ));
                }
                cx.builder.seal_block(merge);
            }
            Stmt::Break { .. } => {
                let Some((_, exit, pre_body)) = cx.loops.last().cloned() else {
                    return Err(NativeError::Unsupported("`break` outside a loop".into()));
                };
                decref_introduced(cx, &pre_body, helpers, module);
                cx.builder.ins().jump(exit, &[]);
                return Ok(true);
            }
            Stmt::Continue { .. } => {
                let Some((head, _, pre_body)) = cx.loops.last().cloned() else {
                    return Err(NativeError::Unsupported("`continue` outside a loop".into()));
                };
                decref_introduced(cx, &pre_body, helpers, module);
                cx.builder.ins().jump(head, &[]);
                return Ok(true);
            }
            Stmt::While { cond, body, .. } => {
                let head = cx.builder.create_block();
                let body_b = cx.builder.create_block();
                let exit = cx.builder.create_block();
                cx.builder.ins().jump(head, &[]);
                cx.builder.switch_to_block(head);
                let c = build_expr(cx, cond, funcs, helpers, module)?;
                if c.ty != Ty::Bool {
                    return Err(NativeError::Unsupported(
                        "while condition must be boolean in native subset".into(),
                    ));
                }
                cx.builder.ins().brif(c.val, body_b, &[], exit, &[]);
                // the header is sealed only after the back-edge jump exists:
                // cranelift requires all predecessors before sealing

                let pre_body: Vec<&str> = cx.vars.keys().copied().collect();
                cx.builder.switch_to_block(body_b);
                cx.loops.push((head, exit, pre_body.clone()));
                let body_term = build_stmts(cx, body, funcs, helpers, module)?;
                cx.loops.pop();
                if !body_term {
                    decref_introduced(cx, &pre_body, helpers, module);
                    cx.builder.ins().jump(head, &[]);
                }
                cx.vars.retain(|k, _| pre_body.contains(k));
                cx.builder.seal_block(body_b);
                cx.builder.seal_block(head);

                cx.builder.switch_to_block(exit);
                cx.builder.seal_block(exit);
            }
            Stmt::Par { .. } => {
                return Err(NativeError::Unsupported(
                    "`par` is only supported by the C backend; run with `--backend c`".into(),
                ));
            }
            Stmt::Call { expr, span } => {
                // The mutation rule: `push(xs, v);` and `set_at(xs, i, v);`
                // change `xs` and answer nothing, so the statement is exactly
                // the assignment this backend already emits. `list_push` may
                // hand back a fresh block when the list is shared, so the
                // variable has to take the answer, not drop it.
                if let ExprKind::Call("push" | "set_at", cargs) = &expr.kind {
                    if let Some(ExprKind::Ident(var)) = cargs.first().map(|a| &a.kind) {
                        if cx.vars.contains_key(*var) || cx.states.contains_key(*var) {
                            let set = Stmt::Set { name: var, expr: expr.clone(), span: *span };
                            if build_stmts(cx, std::slice::from_ref(&set), funcs, helpers, module)? {
                                return Ok(true);
                            }
                            continue;
                        }
                    }
                }
                // `print(x)` is a statement: no value, straight to a runtime helper
                if let ExprKind::Call("print", args) = &expr.kind {
                    let arg = args.first().ok_or_else(|| NativeError::Unsupported("print takes one argument".into()))?;
                    let v = build_expr(cx, arg, funcs, helpers, module)?;
                    let helper = match v.ty {
                        Ty::Int => helpers.print_i64,
                        Ty::Float => helpers.print_f64,
                        Ty::Bool => helpers.print_bool,
                        Ty::Str => helpers.print_str,
                        Ty::ListI => helpers.print_list,
                        Ty::ListF => helpers.print_f64_list,
                        Ty::MapS => helpers.print_map,
                        _ => {
                            return Err(NativeError::Unsupported(
                                "print of this type is not in the native subset yet".into(),
                            ))
                        }
                    };
                    // booleans live in an i8 register; the helper takes an i64
                    let arg = if v.ty == Ty::Bool {
                        cx.builder.ins().uextend(types::I64, v.val)
                    } else {
                        v.val
                    };
                    let callee = module.declare_func_in_func(helper, cx.builder.func);
                    cx.builder.ins().call(callee, &[arg]);
                    drop_temp(cx, v, helpers, module);
                } else if let ExprKind::Call(name @ ("db.close" | "db.begin" | "db.commit" | "db.rollback"), cargs) = &expr.kind {
                    // These answer null; as a statement they are exactly the
                    // runtime call, so nothing is dropped.
                    let Some(h) = cargs.first() else {
                        return Err(NativeError::Unsupported(format!("{name} takes one connection")));
                    };
                    let v = build_expr(cx, h, funcs, helpers, module)?;
                    if v.ty != Ty::Int {
                        return Err(NativeError::Unsupported(format!(
                            "{name} takes a connection handle"
                        )));
                    }
                    let fid = match *name {
                        "db.close" => helpers.db_close,
                        "db.begin" => helpers.db_begin,
                        "db.commit" => helpers.db_commit,
                        _ => helpers.db_rollback,
                    };
                    let callee = module.declare_func_in_func(fid, cx.builder.func);
                    cx.builder.ins().call(callee, &[v.val]);
                } else if let ExprKind::Call(cn, cargs) = &expr.kind {
                    let void_sig = funcs.get(*cn).filter(|sig| sig.ret.is_none()).map(|sig| sig.id);
                    match void_sig {
                        // a void function called as a statement: no value to drop
                        Some(id) if cargs.is_empty() => {
                            let callee = module.declare_func_in_func(id, cx.builder.func);
                            cx.builder.ins().call(callee, &[]);
                        }
                        _ => {
                            let v = build_expr(cx, expr, funcs, helpers, module)?;
                            drop_temp(cx, v, helpers, module);
                        }
                    }
                } else {
                    let v = build_expr(cx, expr, funcs, helpers, module)?;
                    drop_temp(cx, v, helpers, module);
                }
            }
            Stmt::IfLet { pat, name, expr, then, els, .. } => {
                let v = build_expr(cx, expr, funcs, helpers, module)?;
                // condition that enters the binding (then) branch
                let c = match pat {
                    midad_core::ast::IfLetPat::Some => {
                        if !v.ty.is_opt() {
                            return Err(NativeError::Unsupported(
                                "if let Some needs an option in native subset".into(),
                            ));
                        }
                        let callee = module.declare_func_in_func(helpers.opt_is_some, cx.builder.func);
                        let call = cx.builder.ins().call(callee, &[v.val]);
                        let results = cx.builder.inst_results(call);
                        let raw = match results.first() {
                            Some(r) => *r,
                            None => return Err(NativeError::Backend("is_some produced no value".into())),
                        };
                        let z = cx.builder.ins().iconst(types::I64, 0);
                        cx.builder.ins().icmp(IntCC::NotEqual, raw, z)
                    }
                    midad_core::ast::IfLetPat::Ok | midad_core::ast::IfLetPat::Err => {
                        if !v.ty.is_res() {
                            return Err(NativeError::Unsupported(
                                "if let Ok/Err needs a result in native subset".into(),
                            ));
                        }
                        let callee = module.declare_func_in_func(helpers.res_is_err, cx.builder.func);
                        let call = cx.builder.ins().call(callee, &[v.val]);
                        let results = cx.builder.inst_results(call);
                        let raw = match results.first() {
                            Some(r) => *r,
                            None => return Err(NativeError::Backend("is_err produced no value".into())),
                        };
                        let z = cx.builder.ins().iconst(types::I64, 0);
                        let cc = if *pat == midad_core::ast::IfLetPat::Err {
                            IntCC::NotEqual
                        } else {
                            IntCC::Equal
                        };
                        cx.builder.ins().icmp(cc, raw, z)
                    }
                };

                let then_b = cx.builder.create_block();
                let else_b = cx.builder.create_block();
                let merge = cx.builder.create_block();
                cx.builder.ins().brif(c, then_b, &[], else_b, &[]);

                let pre_if: Vec<&str> = cx.vars.keys().copied().collect();
                cx.builder.switch_to_block(then_b);
                cx.builder.seal_block(then_b);
                // bind name to the payload
                let payload_ty = match (pat, v.ty) {
                    (midad_core::ast::IfLetPat::Some, Ty::OptS) => Ty::Str,
                    (midad_core::ast::IfLetPat::Some, Ty::OptI) => Ty::Int,
                    (midad_core::ast::IfLetPat::Some, Ty::OptF) => Ty::Float,
                    (midad_core::ast::IfLetPat::Some, Ty::OptB) => Ty::Bool,
                    (midad_core::ast::IfLetPat::Ok, Ty::ResS) => Ty::Str,
                    (midad_core::ast::IfLetPat::Ok, Ty::ResI) => Ty::Int,
                    (midad_core::ast::IfLetPat::Ok, Ty::ResF) => Ty::Float,
                    (midad_core::ast::IfLetPat::Ok, Ty::ResB) => Ty::Bool,
                    (midad_core::ast::IfLetPat::Err, t) if t.is_res() => match err_ty_of(expr, cx, funcs) {
                        Some(t) => t,
                        None => {
                            return Err(NativeError::Unsupported(
                                "if let Err needs a known Err payload type".into(),
                            ))
                        }
                    },
                    _ => return Err(NativeError::Backend("unreachable if let payload".into())),
                };
                declare_var(cx.builder, name, payload_ty, &mut cx.vars);
                let (var, _) = match cx.vars.get(name) {
                    Some(x) => *x,
                    None => return Err(NativeError::Backend("if let var missing".into())),
                };
                if *pat == midad_core::ast::IfLetPat::Ok {
                    let bound = extract_res_payload(cx, v, helpers, module)?;
                    if bound.ty == Ty::Str {
                        let e = emit_empty(cx, helpers, module)?;
                        cx.builder.def_var(var, e);
                        let old = cx.builder.use_var(var);
                        emit_decref(cx, old, helpers, module);
                    }
                    cx.builder.def_var(var, bound.val);
                } else if *pat == midad_core::ast::IfLetPat::Err
                    && (payload_ty == Ty::ListI || payload_ty == Ty::MapS || payload_ty.is_opt())
                {
                    // block Err payload (list, map or an option representation):
                    // the payload is owned by the result block, so take a fresh
                    // reference, then release the result
                    let owned_v = own(cx, v, helpers, module);
                    let callee = module.declare_func_in_func(helpers.res_payload, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[owned_v]);
                    let results = cx.builder.inst_results(call);
                    let raw = match results.first() {
                        Some(r) => *r,
                        None => return Err(NativeError::Backend("res_payload produced no value".into())),
                    };
                    // incref is a no-op on the None sentinel (static block)
                    emit_incref(cx, raw, helpers, module);
                    emit_decref_ty(cx, owned_v, v.ty, helpers, module);
                    let dummy_id = match payload_ty {
                        Ty::ListI => helpers.list_new,
                        Ty::MapS => helpers.map_new,
                        _ => helpers.opt_none,
                    };
                    let callee = module.declare_func_in_func(dummy_id, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[]);
                    let dummy = match cx.builder.inst_results(call).first() {
                        Some(r) => *r,
                        None => return Err(NativeError::Backend("if let dummy produced no value".into())),
                    };
                    cx.builder.def_var(var, dummy);
                    let old = cx.builder.use_var(var);
                    emit_decref_ty(cx, old, payload_ty, helpers, module);
                    cx.builder.def_var(var, raw);
                } else if *pat == midad_core::ast::IfLetPat::Err && payload_ty == Ty::Str {
                    let owned_v = own(cx, v, helpers, module);
                    let callee = module.declare_func_in_func(helpers.res_payload, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[owned_v]);
                    let results = cx.builder.inst_results(call);
                    let raw = match results.first() {
                        Some(r) => *r,
                        None => return Err(NativeError::Backend("res_payload produced no value".into())),
                    };
                    // the Err payload is a string owned by the result block:
                    // take a fresh reference, then release the result
                    emit_incref(cx, raw, helpers, module);
                    emit_decref_ty(cx, owned_v, v.ty, helpers, module);
                    let e = emit_empty(cx, helpers, module)?;
                    cx.builder.def_var(var, e);
                    let old = cx.builder.use_var(var);
                    emit_decref(cx, old, helpers, module);
                    cx.builder.def_var(var, raw);
                } else if *pat == midad_core::ast::IfLetPat::Err {
                    // scalar Err payload: read the bits, release the result
                    let owned_v = own(cx, v, helpers, module);
                    let callee = module.declare_func_in_func(helpers.res_payload, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[owned_v]);
                    let results = cx.builder.inst_results(call);
                    let raw = match results.first() {
                        Some(r) => *r,
                        None => return Err(NativeError::Backend("res_payload produced no value".into())),
                    };
                    emit_decref_ty(cx, owned_v, v.ty, helpers, module);
                    let bound = match payload_ty {
                        Ty::Int => raw,
                        Ty::Float => cx.builder.ins().bitcast(types::F64, cranelift_codegen::ir::MemFlags::new(), raw),
                        Ty::Bool => {
                            let z = cx.builder.ins().iconst(types::I64, 0);
                            cx.builder.ins().icmp(IntCC::NotEqual, raw, z)
                        }
                        _ => return Err(NativeError::Backend("unreachable Err scalar".into())),
                    };
                    cx.builder.def_var(var, bound);
                } else if v.ty == Ty::OptS {
                    // the payload IS the option's string block pointer
                    let e = emit_empty(cx, helpers, module)?;
                    cx.builder.def_var(var, e);
                    let owned_v = own(cx, v, helpers, module);
                    let old = cx.builder.use_var(var);
                    emit_decref(cx, old, helpers, module);
                    cx.builder.def_var(var, owned_v);
                } else {
                    // scalar payloads: copy the value out of the box, then
                    // release the option box reference
                    let owned_v = own(cx, v, helpers, module);
                    let callee = module.declare_func_in_func(helpers.box_value, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[owned_v]);
                    let results = cx.builder.inst_results(call);
                    let raw = match results.first() {
                        Some(r) => *r,
                        None => return Err(NativeError::Backend("box_value produced no value".into())),
                    };
                    emit_decref(cx, owned_v, helpers, module);
                    let pv = match v.ty {
                        Ty::OptI => raw,
                        Ty::OptF => cx.builder.ins().bitcast(types::F64, cranelift_codegen::ir::MemFlags::new(), raw),
                        Ty::OptB => {
                            let z = cx.builder.ins().iconst(types::I64, 0);
                            cx.builder.ins().icmp(IntCC::NotEqual, raw, z)
                        }
                        _ => return Err(NativeError::Backend("unreachable if let payload".into())),
                    };
                    cx.builder.def_var(var, pv);
                }
                let t_term = build_stmts(cx, then, funcs, helpers, module)?;
                if !t_term {
                    cx.builder.ins().jump(merge, &[]);
                }
                cx.vars.retain(|k, _| pre_if.contains(k) || *k == *name);
                cx.vars.remove(name);

                cx.builder.switch_to_block(else_b);
                cx.builder.seal_block(else_b);
                let e_term = build_stmts(cx, els, funcs, helpers, module)?;
                if !e_term {
                    cx.builder.ins().jump(merge, &[]);
                }
                cx.vars.retain(|k, _| pre_if.contains(k));

                cx.builder.switch_to_block(merge);
                if t_term && e_term {
                    if i + 1 == stmts.len() {
                        cx.builder.seal_block(merge);
                        return Ok(true);
                    }
                    return Err(NativeError::Unsupported(
                        "unreachable statements after diverging if let".into(),
                    ));
                }
                cx.builder.seal_block(merge);
            }
        }
    }
    Ok(false)
}

/// The lowering `str(x)` and a hole `{x}` share: a string is already one, a
/// float goes through `float_to_str`, and a number or a boolean through
/// `int_to_str` / `bool_to_str`. A list or a map has no native text form yet.
fn stringify<'s, M: Module>(
    cx: &mut BodyCx<'s, '_, '_>,
    v: V,
    helpers: &Helpers,
    module: &mut M,
) -> Result<V, NativeError> {
    Ok(match v.ty {
        // str(string) is the identity
        Ty::Str => V { val: v.val, ty: Ty::Str, owned: v.owned },
        Ty::Float => {
            let callee = module.declare_func_in_func(helpers.float_to_str, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[v.val]);
            let got = cx.builder.inst_results(call).first().copied();
            match got {
                Some(r) => V { val: r, ty: Ty::Str, owned: true },
                None => return Err(NativeError::Backend("float_to_str produced no value".into())),
            }
        }
        Ty::Int | Ty::Bool => {
            let id = if v.ty == Ty::Int { helpers.int_to_str } else { helpers.bool_to_str };
            let raw = if v.ty == Ty::Bool {
                cx.builder.ins().uextend(types::I64, v.val)
            } else {
                v.val
            };
            let callee = module.declare_func_in_func(id, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[raw]);
            drop_temp(cx, v, helpers, module);
            let results = cx.builder.inst_results(call);
            match results.first() {
                Some(r) => V { val: *r, ty: Ty::Str, owned: true },
                None => return Err(NativeError::Backend("str produced no value".into())),
            }
        }
        _ => {
            return Err(NativeError::Unsupported(
                "native str() supports number, boolean and string for now".into(),
            ))
        }
    })
}

fn build_expr<'s, M: Module>(
    cx: &mut BodyCx<'s, '_, '_>,
    e: &Expr<'s>,
    funcs: &HashMap<String, FuncSig>,
    helpers: &Helpers,
    module: &mut M,
) -> Result<V, NativeError> {
    let v = match &e.kind {
        ExprKind::Int(n) => V::plain(cx.builder.ins().iconst(types::I64, *n), Ty::Int),
        ExprKind::Float(x) => V::plain(cx.builder.ins().f64const(*x), Ty::Float),
        ExprKind::Bool(x) => V::plain(cx.builder.ins().iconst(types::I8, i64::from(*x)), Ty::Bool),
        ExprKind::Null => {
            return Err(NativeError::Unsupported(
                "the `null` literal is not in the native subset yet; run with --backend c, which compiles it".into(),
            ))
        }
        ExprKind::OptNone => {
            let v = emit_opt_none(cx, helpers, module)?;
            let ty = match cx.expect {
                Some(t) if t.is_opt() => t,
                _ => Ty::OptS,
            };
            V::plain(v, ty)
        }
        ExprKind::Str(text) => {
            let v = emit_static_str(cx, module, text)?;
            V::plain(v, Ty::Str)
        }
        ExprKind::Ident(name) => {
            if let Some((var, ty)) = cx.vars.get(name).copied() {
                V::plain(cx.builder.use_var(var), ty)
            } else if let Some((id, ty)) = cx.states.get(*name).copied() {
                // a borrowed read: the cell keeps its reference
                V::plain(emit_state_load(cx, id, ty, module), ty)
            } else {
                return Err(NativeError::Unsupported(format!(
                    "unknown identifier {name} in native subset"
                )));
            }
        }
        ExprKind::Unary(UnOp::Neg, inner) => {
            let v = build_expr(cx, inner, funcs, helpers, module)?;
            match v.ty {
                Ty::Int => {
                    // -x overflows only for the smallest number
                    let ov = {
                        let ins = &mut *cx.builder;
                        let min = ins.ins().iconst(types::I64, i64::MIN);
                        ins.ins().icmp(IntCC::Equal, v.val, min)
                    };
                    guard_overflow_if(cx, ov, helpers, module);
                    V::plain(cx.builder.ins().ineg(v.val), Ty::Int)
                }
                Ty::Float => V::plain(cx.builder.ins().fneg(v.val), Ty::Float),
                Ty::Bool | Ty::Str | Ty::OptS | Ty::OptI | Ty::OptF | Ty::OptB | Ty::ListI | Ty::ListS | Ty::ListF | Ty::MapS | Ty::MapStr | Ty::ResI | Ty::ResF | Ty::ResB | Ty::ResS | Ty::ResAny => {
                    return Err(NativeError::Unsupported(
                        "cannot negate this type in native subset".into(),
                    ))
                }
            }
        }
        ExprKind::Unary(UnOp::Not, inner) => {
            let v = build_expr(cx, inner, funcs, helpers, module)?;
            if v.ty != Ty::Bool {
                return Err(NativeError::Unsupported(
                    "!/not needs a boolean operand in native subset".into(),
                ));
            }
            let one = cx.builder.ins().iconst(types::I8, 1);
            V::plain(cx.builder.ins().bxor(v.val, one), Ty::Bool)
        }
        ExprKind::Binary(op, l, r) => build_binary(cx, op.clone(), l, r, funcs, helpers, module)?,
        ExprKind::Call("http_post", args) => {
            if args.len() != 3 {
                return Err(NativeError::Unsupported("http_post takes 3 string args".into()));
            }
            let mut argv = Vec::new();
            let mut temps = Vec::new();
            for a in args {
                let v = build_expr(cx, a, funcs, helpers, module)?;
                if v.ty != Ty::Str {
                    return Err(NativeError::Unsupported("http_post takes string args".into()));
                }
                argv.push(v.val);
                temps.push(v);
            }
            let callee = module.declare_func_in_func(helpers.http_post, cx.builder.func);
            let call = cx.builder.ins().call(callee, &argv);
            for t in temps {
                drop_temp(cx, t, helpers, module);
            }
            let results = cx.builder.inst_results(call);
            let raw = match results.first() {
                Some(v) => *v,
                None => return Err(NativeError::Backend("stdlib call produced no value".into())),
            };
            V { val: raw, ty: Ty::OptS, owned: true }
        }
        ExprKind::Call("json.stringify", args) => {
            if args.len() != 1 {
                return Err(NativeError::Unsupported("json.stringify takes one value".into()));
            }
            let v = build_expr(cx, &args[0], funcs, helpers, module)?;
            let (fid, arg) = match v.ty {
                Ty::Str => (helpers.json_string, v.val),
                Ty::Int => (helpers.int_to_str, v.val),
                Ty::Bool => (helpers.bool_to_str, cx.builder.ins().uextend(types::I64, v.val)),
                Ty::Float => (helpers.json_float, v.val),
                Ty::ListI => (helpers.json_list_int, v.val),
                Ty::ListF => (helpers.json_list_float, v.val),
                Ty::ListS => (helpers.json_list_str, v.val),
                Ty::MapS => (helpers.json_map_s, v.val),
                Ty::MapStr => (helpers.json_map_str, v.val),
                Ty::OptS => (helpers.json_opt_str, v.val),
                Ty::OptI => (helpers.json_opt_int, v.val),
                Ty::OptF => (helpers.json_opt_float, v.val),
                Ty::OptB => (helpers.json_opt_bool, v.val),
                Ty::ResS => (helpers.json_res_str, v.val),
                Ty::ResI => (helpers.json_res_int, v.val),
                Ty::ResF => (helpers.json_res_float, v.val),
                Ty::ResB => (helpers.json_res_bool, v.val),
                // Every value of this type comes from `Err`, whose payload is the
                // error string, so the string writer is the whole answer.
                Ty::ResAny => (helpers.json_res_str, v.val),
                // Every type the typed backend can hold is written above, on
                // purpose: a new one has to be given a writer here, not fall
                // through to a message.
            };
            let callee = module.declare_func_in_func(fid, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[arg]);
            drop_temp(cx, v, helpers, module);
            match cx.builder.inst_results(call).first().copied() {
                Some(r) => V { val: r, ty: Ty::Str, owned: true },
                None => {
                    return Err(NativeError::Backend("json.stringify produced no value".into()))
                }
            }
        }
        // `db.*`: the database a native build answers. The handle, the change
        // count and the three transaction calls are the interpreter's own
        // calls through the same fifteen SQLite symbols; `db.query` is refused
        // by name, because it answers a list of maps whose values are typed per
        // column and per row and the native subset has no dynamic value to put
        // them in. A backend that cannot do something exactly refuses it.
        ExprKind::Call("db.open", args) if args.len() == 1 => {
            let path = build_expr(cx, &args[0], funcs, helpers, module)?;
            if path.ty != Ty::Str {
                return Err(NativeError::Unsupported("db.open takes a path string".into()));
            }
            let callee = module.declare_func_in_func(helpers.db_open, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[path.val]);
            drop_temp(cx, path, helpers, module);
            match cx.builder.inst_results(call).first().copied() {
                Some(r) => V::plain(r, Ty::Int),
                None => return Err(NativeError::Backend("db.open produced no value".into())),
            }
        }
        ExprKind::Call("db.exec", args) if args.len() == 3 => {
            let handle = build_expr(cx, &args[0], funcs, helpers, module)?;
            let sql = build_expr(cx, &args[1], funcs, helpers, module)?;
            if handle.ty != Ty::Int {
                return Err(NativeError::Unsupported(
                    "db.exec takes a connection handle first".into(),
                ));
            }
            if sql.ty != Ty::Str {
                return Err(NativeError::Unsupported("db.exec takes an SQL string second".into()));
            }
            let call = if matches!(&args[2].kind, ExprKind::List(_)) {
                // A parameter list written out at the call becomes an array of
                // `[tag, value]` pairs on the stack, one per parameter: a native
                // list holds one element type, and `insert into t (n, s)` binds
                // a number and a string in the same statement.
                let items = match &args[2].kind {
                    ExprKind::List(items) => items,
                    _ => unreachable!(),
                };
                let n = items.len() as u32;
                let slot = cx.builder.create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
                    cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
                    (16 * n).max(16),
                    3,
                ));
                let mut temps = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    let v = build_expr(cx, item, funcs, helpers, module)?;
                    let (tag, payload) = match v.ty {
                        Ty::Str => (1, v.val),
                        Ty::Int => (2, v.val),
                        Ty::Float => (
                            3,
                            cx.builder.ins().bitcast(
                                types::I64,
                                cranelift_codegen::ir::MemFlags::new(),
                                v.val,
                            ),
                        ),
                        Ty::Bool => (4, cx.builder.ins().uextend(types::I64, v.val)),
                        _ => {
                            return Err(NativeError::Unsupported(
                                "db.exec parameters are strings, numbers, floats or booleans"
                                    .into(),
                            ))
                        }
                    };
                    let tag = cx.builder.ins().iconst(types::I64, tag);
                    let at = (16 * i) as i32;
                    cx.builder.ins().stack_store(tag, slot, at);
                    cx.builder.ins().stack_store(payload, slot, at + 8);
                    temps.push(v);
                }
                let base = cx.builder.ins().stack_addr(types::I64, slot, 0);
                let count = cx.builder.ins().iconst(types::I64, i64::from(n));
                let callee = module.declare_func_in_func(helpers.db_exec_args, cx.builder.func);
                let call = cx.builder.ins().call(callee, &[handle.val, sql.val, base, count]);
                for t in temps {
                    drop_temp(cx, t, helpers, module);
                }
                call
            } else {
                // A list held in a variable: a native list is typed, so its
                // element type is the parameter kind the runtime binds by.
                let params = build_expr(cx, &args[2], funcs, helpers, module)?;
                let kind = match params.ty {
                    Ty::ListS => 1,
                    Ty::ListI => 2,
                    Ty::ListF => 3,
                    _ => {
                        return Err(NativeError::Unsupported(
                            "db.exec takes a list of strings, numbers or floats as its parameters"
                                .into(),
                        ))
                    }
                };
                let kind = cx.builder.ins().iconst(types::I64, kind);
                let callee = module.declare_func_in_func(helpers.db_exec, cx.builder.func);
                let call = cx.builder.ins().call(callee, &[handle.val, sql.val, params.val, kind]);
                drop_temp(cx, params, helpers, module);
                call
            };
            drop_temp(cx, sql, helpers, module);
            match cx.builder.inst_results(call).first().copied() {
                Some(r) => V::plain(r, Ty::Int),
                None => return Err(NativeError::Backend("db.exec produced no value".into())),
            }
        }
        // These answer null, and the native subset has no null value: as a
        // statement they are the call, and anywhere else they are refused
        // rather than answered with a number that is not the interpreter's
        // answer.
        ExprKind::Call(name @ ("db.close" | "db.begin" | "db.commit" | "db.rollback"), _) => {
            return Err(NativeError::Unsupported(format!(
                "`{name}` answers null and a native build has no null value: call it as a statement"
            )))
        }
        ExprKind::Call("db.query", _) => {
            return Err(NativeError::Unsupported(
                "`db.query` answers a list of maps whose values are typed per column, and the native subset has no dynamic value: run the program interpreted, or build it with the C backend (`--backend c`)".into(),
            ))
        }
        ExprKind::Call(name @ ("read_file" | "write_file" | "http_get" | "json_get"), args) => {
            let want = if matches!(*name, "write_file" | "json_get") { 2 } else { 1 };
            if args.len() != want {
                return Err(NativeError::Unsupported(format!(
                    "{name} takes {want} string args"
                )));
            }
            let mut argv = Vec::new();
            let mut temps = Vec::new();
            for a in args {
                let v = build_expr(cx, a, funcs, helpers, module)?;
                if v.ty != Ty::Str {
                    return Err(NativeError::Unsupported(format!(
                        "{name} takes string args"
                    )));
                }
                argv.push(v.val);
                temps.push(v);
            }
            let fid = match *name {
                "read_file" => helpers.read_file,
                "write_file" => helpers.write_file,
                "http_get" => helpers.http_get,
                _ => helpers.json_get,
            };
            let callee = module.declare_func_in_func(fid, cx.builder.func);
            let call = cx.builder.ins().call(callee, &argv);
            for t in temps {
                drop_temp(cx, t, helpers, module);
            }
            let results = cx.builder.inst_results(call);
            let raw = match results.first() {
                Some(v) => *v,
                None => return Err(NativeError::Backend("stdlib call produced no value".into())),
            };
            if *name == "write_file" {
                // The shim answers a result block now: Ok(bytes), Err(message).
                V { val: raw, ty: Ty::ResI, owned: true }
            } else {
                V { val: raw, ty: Ty::OptS, owned: true }
            }
        }
        ExprKind::Call("Some", args) if args.len() == 1 => {
            let v = build_expr(cx, &args[0], funcs, helpers, module)?;
            match v.ty {
                // Some(string) IS the string block pointer; ownership carries over.
                Ty::Str => V { val: v.val, ty: Ty::OptS, owned: v.owned },
                Ty::Int | Ty::Float | Ty::Bool => {
                    let (bits, oty) = match v.ty {
                        Ty::Int => (v.val, Ty::OptI),
                        Ty::Float => (cx.builder.ins().bitcast(types::I64, cranelift_codegen::ir::MemFlags::new(), v.val), Ty::OptF),
                        Ty::Bool => (cx.builder.ins().uextend(types::I64, v.val), Ty::OptB),
                        _ => return Err(NativeError::Backend("unreachable Some payload".into())),
                    };
                    let callee = module.declare_func_in_func(helpers.box_i64, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[bits]);
                    let results = cx.builder.inst_results(call);
                    let raw = match results.first() {
                        Some(r) => *r,
                        None => return Err(NativeError::Backend("box_i64 produced no value".into())),
                    };
                    V { val: raw, ty: oty, owned: true }
                }
                _ => {
                    return Err(NativeError::Unsupported(
                        "native Some() only wraps strings and scalars for now".into(),
                    ))
                }
            }
        }
        ExprKind::Call("Ok", args) if args.len() == 1 => {
            let v = build_expr(cx, &args[0], funcs, helpers, module)?;
            match v.ty {
                Ty::Str => {
                    let o = own(cx, v, helpers, module);
                    let callee = module.declare_func_in_func(helpers.res_ok_str, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[o]);
                    let results = cx.builder.inst_results(call);
                    match results.first() {
                        Some(r) => V { val: *r, ty: Ty::ResS, owned: true },
                        None => return Err(NativeError::Backend("res_ok_str produced no value".into())),
                    }
                }
                Ty::Int | Ty::Float | Ty::Bool => {
                    let (bits, rty) = match v.ty {
                        Ty::Int => (v.val, Ty::ResI),
                        Ty::Float => (cx.builder.ins().bitcast(types::I64, cranelift_codegen::ir::MemFlags::new(), v.val), Ty::ResF),
                        Ty::Bool => (cx.builder.ins().uextend(types::I64, v.val), Ty::ResB),
                        _ => return Err(NativeError::Backend("unreachable Ok payload".into())),
                    };
                    let callee = module.declare_func_in_func(helpers.res_ok_i64, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[bits]);
                    let results = cx.builder.inst_results(call);
                    match results.first() {
                        Some(r) => V { val: *r, ty: rty, owned: true },
                        None => return Err(NativeError::Backend("res_ok_i64 produced no value".into())),
                    }
                }
                _ => {
                    return Err(NativeError::Unsupported(
                        "native Ok() only wraps strings and scalars for now".into(),
                    ))
                }
            }
        }
        ExprKind::Call("Err", args) if args.len() == 1 => {
            let v = build_expr(cx, &args[0], funcs, helpers, module)?;
            // an Err block is layout-identical for every Ok payload type, so
            // adopt the expected parameter type at a call argument, else the
            // enclosing function's inferred result type
            let rty = match (cx.expect, cx.fn_ret) {
                (Some(t), _) if t.is_res() => t,
                (_, Some(t)) if t.is_res() => t,
                // No context names the Ok payload type, so the value is typed
                // as a result whose Ok type is unknown. The block is the same
                // for every payload type, and this value is always an Err.
                _ => Ty::ResAny,
            };
            match v.ty {
                Ty::Str => {
                    let o = own(cx, v, helpers, module);
                    let callee = module.declare_func_in_func(helpers.res_err, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[o]);
                    let results = cx.builder.inst_results(call);
                    match results.first() {
                        Some(r) => V { val: *r, ty: rty, owned: true },
                        None => return Err(NativeError::Backend("res_err produced no value".into())),
                    }
                }
                Ty::Int | Ty::Float | Ty::Bool => {
                    let bits = match v.ty {
                        Ty::Int => v.val,
                        Ty::Float => cx.builder.ins().bitcast(types::I64, cranelift_codegen::ir::MemFlags::new(), v.val),
                        Ty::Bool => cx.builder.ins().uextend(types::I64, v.val),
                        _ => return Err(NativeError::Backend("unreachable Err payload".into())),
                    };
                    let callee = module.declare_func_in_func(helpers.res_err_scalar, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[bits]);
                    let results = cx.builder.inst_results(call);
                    match results.first() {
                        Some(r) => V { val: *r, ty: rty, owned: true },
                        None => return Err(NativeError::Backend("res_err_scalar produced no value".into())),
                    }
                }
                Ty::ListI | Ty::MapS => {
                    // the payload block is refcounted: hand the constructor
                    // one owned reference
                    let id = if v.ty == Ty::ListI {
                        helpers.res_err_list
                    } else {
                        helpers.res_err_map
                    };
                    let o = own(cx, v, helpers, module);
                    let callee = module.declare_func_in_func(id, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[o]);
                    let results = cx.builder.inst_results(call);
                    match results.first() {
                        Some(r) => V { val: *r, ty: rty, owned: true },
                        None => return Err(NativeError::Backend("res_err block produced no value".into())),
                    }
                }
                t if t.is_opt() => {
                    // the option representation itself is the payload
                    let o = own(cx, v, helpers, module);
                    let callee = module.declare_func_in_func(helpers.res_err_opt, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[o]);
                    let results = cx.builder.inst_results(call);
                    match results.first() {
                        Some(r) => V { val: *r, ty: rty, owned: true },
                        None => return Err(NativeError::Backend("res_err_opt produced no value".into())),
                    }
                }
                _ => {
                    return Err(NativeError::Unsupported(
                        "native Err() wraps strings, scalars, lists, maps and options for now".into(),
                    ))
                }
            }
        }
        ExprKind::List(items) => {
            // The first element decides the element type: numbers give a list of
            // numbers, floats one of floats (slots hold the bit pattern), and
            // strings one of strings, which the runtime stores as string
            // pointers and releases with str_list_decref. An empty literal is a
            // list of numbers.
            let base = emit_list_new(cx, helpers, module)?;
            let mut cur = V { val: base, ty: Ty::ListI, owned: true };
            for (idx, it) in items.iter().enumerate() {
                let v = build_expr(cx, it, funcs, helpers, module)?;
                let elem_ty = match v.ty {
                    Ty::Str => Ty::ListS,
                    Ty::Float => Ty::ListF,
                    Ty::Int => Ty::ListI,
                    _ => {
                        return Err(NativeError::Unsupported(
                            "native list literals hold numbers, floats or strings".into(),
                        ))
                    }
                };
                if idx == 0 {
                    cur.ty = elem_ty;
                } else if cur.ty != elem_ty {
                    return Err(NativeError::Unsupported(
                        "native list literals hold numbers, floats or strings, all of one kind"
                            .into(),
                    ));
                }
                let slot = if elem_ty == Ty::ListS {
                    // the list takes its own reference; ours is released here
                    let inc = module.declare_func_in_func(helpers.incref, cx.builder.func);
                    cx.builder.ins().call(inc, &[v.val]);
                    drop_temp(cx, v, helpers, module);
                    v.val
                } else if elem_ty == Ty::ListF {
                    cx.builder.ins().bitcast(types::I64, MemFlags::new(), v.val)
                } else {
                    v.val
                };
                let ty = cur.ty;
                cur = emit_builder_call(cx, helpers.list_push, cur, &[slot], ty, helpers, module)?;
            }
            cur
        }
        ExprKind::Call("idiv", args) if args.len() == 2 => {
            let a = build_expr(cx, &args[0], funcs, helpers, module)?;
            let b = build_expr(cx, &args[1], funcs, helpers, module)?;
            if a.ty != Ty::Int || b.ty != Ty::Int {
                return Err(NativeError::Unsupported("idiv takes two numbers".into()));
            }
            guard_nonzero(cx, b.val, helpers, module)?;
            guard_min_over_neg1(cx, a.val, b.val, helpers, module);
            let bb = &mut *cx.builder;
            let q = bb.ins().sdiv(a.val, b.val);
            let r = bb.ins().srem(a.val, b.val);
            let zero = bb.ins().iconst(types::I64, 0);
            let one = bb.ins().iconst(types::I64, 1);
            // Floor, not truncate: -7 / 2 is -3.5, so -4.
            let rnz = bb.ins().icmp(IntCC::NotEqual, r, zero);
            let rneg = bb.ins().icmp(IntCC::SignedLessThan, r, zero);
            let bneg = bb.ins().icmp(IntCC::SignedLessThan, b.val, zero);
            let diff = bb.ins().bxor(rneg, bneg);
            let adj = bb.ins().band(rnz, diff);
            let q1 = bb.ins().isub(q, one);
            let res = bb.ins().select(adj, q1, q);
            V::plain(res, Ty::Int)
        }
        ExprKind::Call("at", args) if args.len() == 2 => {
            let l = build_expr(cx, &args[0], funcs, helpers, module)?;
            let i = build_expr(cx, &args[1], funcs, helpers, module)?;
            if !matches!(l.ty, Ty::ListI | Ty::ListS | Ty::ListF) || i.ty != Ty::Int {
                return Err(NativeError::Unsupported(
                    "native at() needs (list, number index)".into(),
                ));
            }
            let elem = l.ty;
            let callee = module.declare_func_in_func(helpers.list_at, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[l.val, i.val]);
            drop_temp(cx, l, helpers, module);
            let got = cx.builder.inst_results(call).first().copied();
            match got {
                Some(r) if elem == Ty::ListS => {
                    // the list keeps its reference; the caller gets a new one
                    let inc = module.declare_func_in_func(helpers.incref, cx.builder.func);
                    cx.builder.ins().call(inc, &[r]);
                    V { val: r, ty: Ty::Str, owned: true }
                }
                Some(r) if elem == Ty::ListF => {
                    let f = cx.builder.ins().bitcast(types::F64, MemFlags::new(), r);
                    V::plain(f, Ty::Float)
                }
                Some(r) => V::plain(r, Ty::Int),
                None => return Err(NativeError::Backend("list_at produced no value".into())),
            }
        }
        // at_or(list, i, d): the item at `i`, or `d` when the index is outside
        // the list. The default has to be the same kind of value as the items,
        // because a native list holds one kind; the interpreter answers any
        // default, so this refuses rather than answering something else.
        ExprKind::Call("at_or", args) if args.len() == 3 => {
            let l = build_expr(cx, &args[0], funcs, helpers, module)?;
            let i = build_expr(cx, &args[1], funcs, helpers, module)?;
            let d = build_expr(cx, &args[2], funcs, helpers, module)?;
            let elem = match l.ty {
                Ty::ListI | Ty::ListS | Ty::ListF => l.ty,
                _ => return Err(NativeError::Unsupported("native at_or() needs a list first".into())),
            };
            if i.ty != Ty::Int {
                return Err(NativeError::Unsupported("native at_or() needs (list, number index, default)".into()));
            }
            let fits = match elem {
                Ty::ListI => d.ty == Ty::Int,
                Ty::ListF => d.ty == Ty::Float,
                _ => d.ty == Ty::Str,
            };
            if !fits {
                return Err(NativeError::Unsupported(
                    "native at_or() needs a default of the same type as the list's items".into(),
                ));
            }
            // The default is a value the program wrote, so the result has to
            // own it: on a hit the element is incref'd and the default
            // released, on a miss the incref and the release cancel out and
            // the default's own reference passes to the caller.
            let mut default_owned = d.owned;
            if elem == Ty::ListS && !default_owned {
                let inc = module.declare_func_in_func(helpers.incref, cx.builder.func);
                cx.builder.ins().call(inc, &[d.val]);
                default_owned = true;
            }
            let dval = if elem == Ty::ListF { cx.builder.ins().bitcast(types::I64, MemFlags::new(), d.val) } else { d.val };
            let callee = module.declare_func_in_func(helpers.list_at_or, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[l.val, i.val, dval]);
            drop_temp(cx, l, helpers, module);
            let got = cx.builder.inst_results(call).first().copied();
            match got {
                Some(r) if elem == Ty::ListS => {
                    let inc = module.declare_func_in_func(helpers.incref, cx.builder.func);
                    cx.builder.ins().call(inc, &[r]);
                    if default_owned {
                        let dec = module.declare_func_in_func(helpers.decref, cx.builder.func);
                        cx.builder.ins().call(dec, &[d.val]);
                    }
                    V { val: r, ty: Ty::Str, owned: true }
                }
                Some(r) if elem == Ty::ListF => {
                    let f = cx.builder.ins().bitcast(types::F64, MemFlags::new(), r);
                    V::plain(f, Ty::Float)
                }
                Some(r) => V::plain(r, Ty::Int),
                None => return Err(NativeError::Backend("list_at_or produced no value".into())),
            }
        }
        // split(s, sep): list of strings. Each element is a fresh string block
        // owned by the list, so the list is released with str_list_decref.
        ExprKind::Call("split", args) if args.len() == 2 => {
            let s = build_expr(cx, &args[0], funcs, helpers, module)?;
            let sep = build_expr(cx, &args[1], funcs, helpers, module)?;
            if s.ty != Ty::Str || sep.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native split() needs (string, string)".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.split, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[s.val, sep.val]);
            drop_temp(cx, s, helpers, module);
            drop_temp(cx, sep, helpers, module);
            match cx.builder.inst_results(call).first() {
                Some(r) => V { val: *r, ty: Ty::ListS, owned: true },
                None => return Err(NativeError::Backend("split produced no value".into())),
            }
        }
        // join(list of strings, sep): one new string.
        ExprKind::Call("join", args) if args.len() == 2 => {
            let l = build_expr(cx, &args[0], funcs, helpers, module)?;
            let sep = build_expr(cx, &args[1], funcs, helpers, module)?;
            if l.ty != Ty::ListS || sep.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native join() needs (list of strings, string)".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.join, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[l.val, sep.val]);
            drop_temp(cx, l, helpers, module);
            drop_temp(cx, sep, helpers, module);
            match cx.builder.inst_results(call).first() {
                Some(r) => V { val: *r, ty: Ty::Str, owned: true },
                None => return Err(NativeError::Backend("join produced no value".into())),
            }
        }
        // abs, min, max: the type they were given is the type they answer, and
        // a mix of int and float is refused here rather than widened, because
        // the interpreter refuses it too (the language has no implicit numeric
        // conversion).
        ExprKind::Call("abs", args) if args.len() == 1 => {
            let v = build_expr(cx, &args[0], funcs, helpers, module)?;
            let (id, ty) = match v.ty {
                Ty::Int => (helpers.abs_i64, Ty::Int),
                Ty::Float => (helpers.abs_f64, Ty::Float),
                _ => {
                    return Err(NativeError::Unsupported(
                        "native abs() needs a number".into(),
                    ))
                }
            };
            let callee = module.declare_func_in_func(id, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[v.val]);
            drop_temp(cx, v, helpers, module);
            match cx.builder.inst_results(call).first().copied() {
                Some(r) => V::plain(r, ty),
                None => return Err(NativeError::Backend("abs produced no value".into())),
            }
        }
        ExprKind::Call(name @ ("min" | "max"), args) if args.len() == 2 => {
            let a = build_expr(cx, &args[0], funcs, helpers, module)?;
            let b = build_expr(cx, &args[1], funcs, helpers, module)?;
            let want_min = *name == "min";
            let (id, ty) = match (a.ty, b.ty) {
                (Ty::Int, Ty::Int) => (if want_min { helpers.min_i64 } else { helpers.max_i64 }, Ty::Int),
                (Ty::Float, Ty::Float) => (if want_min { helpers.min_f64 } else { helpers.max_f64 }, Ty::Float),
                _ => {
                    return Err(NativeError::Unsupported(
                        "native min()/max() needs two ints or two floats: convert one side with int() or float()".into(),
                    ))
                }
            };
            let callee = module.declare_func_in_func(id, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[a.val, b.val]);
            drop_temp(cx, a, helpers, module);
            drop_temp(cx, b, helpers, module);
            match cx.builder.inst_results(call).first().copied() {
                Some(r) => V::plain(r, ty),
                None => return Err(NativeError::Backend("min/max produced no value".into())),
            }
        }
        // round, floor, ceil: a whole number out, from the same Rust methods the
        // interpreter calls, and an int argument answers itself.
        ExprKind::Call(name @ ("round" | "floor" | "ceil"), args) if args.len() == 1 => {
            let v = build_expr(cx, &args[0], funcs, helpers, module)?;
            match v.ty {
                Ty::Int => V { val: v.val, ty: Ty::Int, owned: false },
                Ty::Float => {
                    let id = match *name {
                        "round" => helpers.round_i64,
                        "floor" => helpers.floor_i64,
                        _ => helpers.ceil_i64,
                    };
                    let callee = module.declare_func_in_func(id, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[v.val]);
                    drop_temp(cx, v, helpers, module);
                    match cx.builder.inst_results(call).first().copied() {
                        Some(r) => V::plain(r, Ty::Int),
                        None => return Err(NativeError::Backend("round/floor/ceil produced no value".into())),
                    }
                }
                _ => {
                    return Err(NativeError::Unsupported(
                        "native round()/floor()/ceil() needs a number".into(),
                    ))
                }
            }
        }
        // starts_with(a, b): byte prefix test, the interpreter's str::starts_with.
        ExprKind::Call("starts_with", args) if args.len() == 2 => {
            let a = build_expr(cx, &args[0], funcs, helpers, module)?;
            let b = build_expr(cx, &args[1], funcs, helpers, module)?;
            if a.ty != Ty::Str || b.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native starts_with() needs (string, string)".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.starts_with, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[a.val, b.val]);
            drop_temp(cx, a, helpers, module);
            drop_temp(cx, b, helpers, module);
            let raw = match cx.builder.inst_results(call).first() {
                Some(r) => *r,
                None => return Err(NativeError::Backend("starts_with produced no value".into())),
            };
            let z = cx.builder.ins().iconst(types::I64, 0);
            V::plain(cx.builder.ins().icmp(IntCC::NotEqual, raw, z), Ty::Bool)
        }
        // ends_with(a, b): byte suffix test, the other half of starts_with.
        ExprKind::Call("ends_with", args) if args.len() == 2 => {
            let a = build_expr(cx, &args[0], funcs, helpers, module)?;
            let b = build_expr(cx, &args[1], funcs, helpers, module)?;
            if a.ty != Ty::Str || b.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native ends_with() needs (string, string)".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.ends_with, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[a.val, b.val]);
            drop_temp(cx, a, helpers, module);
            drop_temp(cx, b, helpers, module);
            let raw = match cx.builder.inst_results(call).first() {
                Some(r) => *r,
                None => return Err(NativeError::Backend("ends_with produced no value".into())),
            };
            let z = cx.builder.ins().iconst(types::I64, 0);
            V::plain(cx.builder.ins().icmp(IntCC::NotEqual, raw, z), Ty::Bool)
        }
        // lines(s): a list of strings, one per line.
        ExprKind::Call("lines", args) if args.len() == 1 => {
            let s = build_expr(cx, &args[0], funcs, helpers, module)?;
            if s.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native lines() needs a string".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.lines, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[s.val]);
            drop_temp(cx, s, helpers, module);
            match cx.builder.inst_results(call).first() {
                Some(r) => V { val: *r, ty: Ty::ListS, owned: true },
                None => return Err(NativeError::Backend("lines produced no value".into())),
            }
        }
        // contains(a, b) on strings. The interpreter also accepts (list, any),
        // which compares whole values; a native list slot holds one scalar, so
        // that form is refused by name rather than compared wrongly.
        ExprKind::Call("contains", args) if args.len() == 2 => {
            let a = build_expr(cx, &args[0], funcs, helpers, module)?;
            let b = build_expr(cx, &args[1], funcs, helpers, module)?;
            if a.ty != Ty::Str || b.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native contains() needs (string, string); the list form is not in the subset".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.contains, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[a.val, b.val]);
            drop_temp(cx, a, helpers, module);
            drop_temp(cx, b, helpers, module);
            let raw = match cx.builder.inst_results(call).first() {
                Some(r) => *r,
                None => return Err(NativeError::Backend("contains produced no value".into())),
            };
            let z = cx.builder.ins().iconst(types::I64, 0);
            V::plain(cx.builder.ins().icmp(IntCC::NotEqual, raw, z), Ty::Bool)
        }
        // trim/upper/lower: one string in, one new string out, from the same
        // std methods the interpreter calls.
        ExprKind::Call(name @ ("trim" | "upper" | "lower" | "url_encode" | "url_decode"), args)
            if args.len() == 1 =>
        {
            let s = build_expr(cx, &args[0], funcs, helpers, module)?;
            if s.ty != Ty::Str {
                return Err(NativeError::Unsupported(format!(
                    "native {name}() needs a string"
                )));
            }
            let id = match *name {
                "trim" => helpers.trim,
                "upper" => helpers.upper,
                "lower" => helpers.lower,
                "url_encode" => helpers.url_encode,
                _ => helpers.url_decode,
            };
            let callee = module.declare_func_in_func(id, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[s.val]);
            drop_temp(cx, s, helpers, module);
            match cx.builder.inst_results(call).first() {
                Some(r) => V { val: *r, ty: Ty::Str, owned: true },
                None => return Err(NativeError::Backend(format!("{name} produced no value"))),
            }
        }
        // crypto.hmac_sha256(key, msg): the interpreter's hex HMAC, from the
        // runtime's copy of the same algorithm.
        ExprKind::Call("crypto.hmac_sha256", args) if args.len() == 2 => {
            let k = build_expr(cx, &args[0], funcs, helpers, module)?;
            if k.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native crypto.hmac_sha256() needs two strings".into(),
                ));
            }
            let m = build_expr(cx, &args[1], funcs, helpers, module)?;
            if m.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native crypto.hmac_sha256() needs two strings".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.hmac_sha256_hex, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[k.val, m.val]);
            drop_temp(cx, k, helpers, module);
            drop_temp(cx, m, helpers, module);
            match cx.builder.inst_results(call).first() {
                Some(r) => V { val: *r, ty: Ty::Str, owned: true },
                None => {
                    return Err(NativeError::Backend(
                        "crypto.hmac_sha256 produced no value".into(),
                    ))
                }
            }
        }
        // crypto.sha256(s): the interpreter's lowercase hex digest, from the
        // runtime's copy of the same algorithm.
        ExprKind::Call("crypto.sha256", args) if args.len() == 1 => {
            let s = build_expr(cx, &args[0], funcs, helpers, module)?;
            if s.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native crypto.sha256() needs a string".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.sha256_hex, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[s.val]);
            drop_temp(cx, s, helpers, module);
            match cx.builder.inst_results(call).first() {
                Some(r) => V { val: *r, ty: Ty::Str, owned: true },
                None => {
                    return Err(NativeError::Backend(
                        "crypto.sha256 produced no value".into(),
                    ))
                }
            }
        }
        // chars(s): a list of one-character strings, each owned by the list.
        ExprKind::Call("chars", args) if args.len() == 1 => {
            let s = build_expr(cx, &args[0], funcs, helpers, module)?;
            if s.ty != Ty::Str {
                return Err(NativeError::Unsupported("native chars() needs a string".into()));
            }
            let callee = module.declare_func_in_func(helpers.chars, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[s.val]);
            drop_temp(cx, s, helpers, module);
            match cx.builder.inst_results(call).first() {
                Some(r) => V { val: *r, ty: Ty::ListS, owned: true },
                None => return Err(NativeError::Backend("chars produced no value".into())),
            }
        }
        // replace(s, from, to): one new string; an empty `from` fails in the
        // runtime with the interpreter's message.
        ExprKind::Call("replace", args) if args.len() == 3 => {
            let s = build_expr(cx, &args[0], funcs, helpers, module)?;
            let f = build_expr(cx, &args[1], funcs, helpers, module)?;
            let t = build_expr(cx, &args[2], funcs, helpers, module)?;
            if s.ty != Ty::Str || f.ty != Ty::Str || t.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native replace() needs (string, string, string)".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.replace, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[s.val, f.val, t.val]);
            drop_temp(cx, s, helpers, module);
            drop_temp(cx, f, helpers, module);
            drop_temp(cx, t, helpers, module);
            match cx.builder.inst_results(call).first() {
                Some(r) => V { val: *r, ty: Ty::Str, owned: true },
                None => return Err(NativeError::Backend("replace produced no value".into())),
            }
        }
        // substr(s, start, count): characters, clamped, as the interpreter does.
        ExprKind::Call("substr", args) if args.len() == 3 => {
            let s = build_expr(cx, &args[0], funcs, helpers, module)?;
            let start = build_expr(cx, &args[1], funcs, helpers, module)?;
            let count = build_expr(cx, &args[2], funcs, helpers, module)?;
            if s.ty != Ty::Str || start.ty != Ty::Int || count.ty != Ty::Int {
                return Err(NativeError::Unsupported(
                    "native substr() needs (string, number, number)".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.substr, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[s.val, start.val, count.val]);
            drop_temp(cx, s, helpers, module);
            match cx.builder.inst_results(call).first() {
                Some(r) => V { val: *r, ty: Ty::Str, owned: true },
                None => return Err(NativeError::Backend("substr produced no value".into())),
            }
        }
        // keys(map): the map's keys as a list of strings, each owned by the list.
        ExprKind::Call("keys", args) if args.len() == 1 => {
            let m = build_expr(cx, &args[0], funcs, helpers, module)?;
            if m.ty != Ty::MapS && m.ty != Ty::MapStr {
                return Err(NativeError::Unsupported(
                    "native keys() needs a map".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.map_keys, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[m.val]);
            drop_temp(cx, m, helpers, module);
            match cx.builder.inst_results(call).first() {
                Some(r) => V { val: *r, ty: Ty::ListS, owned: true },
                None => return Err(NativeError::Backend("map_keys produced no value".into())),
            }
        }
        ExprKind::Call("push", args) if args.len() == 2 => {
            let l = build_expr(cx, &args[0], funcs, helpers, module)?;
            let v = build_expr(cx, &args[1], funcs, helpers, module)?;
            let slot = match (l.ty, v.ty) {
                (Ty::ListI, Ty::Int) => v.val,
                (Ty::ListF, Ty::Float) => cx.builder.ins().bitcast(types::I64, MemFlags::new(), v.val),
                _ => {
                    return Err(NativeError::Unsupported(
                        "native push() needs (list, an element of the list's kind)".into(),
                    ))
                }
            };
            let list_ty = l.ty;
            emit_builder_call(cx, helpers.list_push, l, &[slot], list_ty, helpers, module)?
        }
        ExprKind::Call("set_at", args) if args.len() == 3 => {
            let l = build_expr(cx, &args[0], funcs, helpers, module)?;
            let i = build_expr(cx, &args[1], funcs, helpers, module)?;
            let v = build_expr(cx, &args[2], funcs, helpers, module)?;
            let slot = match (l.ty, v.ty) {
                (Ty::ListI, Ty::Int) => v.val,
                (Ty::ListF, Ty::Float) => cx.builder.ins().bitcast(types::I64, MemFlags::new(), v.val),
                _ => {
                    return Err(NativeError::Unsupported(
                        "native set_at() needs (list, number index, an element of the list's kind)"
                            .into(),
                    ))
                }
            };
            let list_ty = l.ty;
            emit_builder_call(cx, helpers.list_set, l, &[i.val, slot], list_ty, helpers, module)?
        }
        ExprKind::Call(name @ ("is_some" | "is_none"), args) if args.len() == 1 => {
            let v = build_expr(cx, &args[0], funcs, helpers, module)?;
            if !v.ty.is_opt() {
                return Err(NativeError::Unsupported(format!(
                    "{name} needs an option"
                )));
            }
            let callee = module.declare_func_in_func(helpers.opt_is_some, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[v.val]);
            drop_temp(cx, v, helpers, module);
            let results = cx.builder.inst_results(call);
            let raw = match results.first() {
                Some(r) => *r,
                None => return Err(NativeError::Backend("is_some produced no value".into())),
            };
            let z = cx.builder.ins().iconst(types::I64, 0);
            let cc = if *name == "is_some" { IntCC::NotEqual } else { IntCC::Equal };
            V::plain(cx.builder.ins().icmp(cc, raw, z), Ty::Bool)
        }
        ExprKind::Call(name @ ("is_ok" | "is_err"), args) if args.len() == 1 => {
            let v = build_expr(cx, &args[0], funcs, helpers, module)?;
            if !v.ty.is_res() {
                return Err(NativeError::Unsupported(format!(
                    "{name} needs a result"
                )));
            }
            let callee = module.declare_func_in_func(helpers.res_is_err, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[v.val]);
            drop_temp(cx, v, helpers, module);
            let results = cx.builder.inst_results(call);
            let raw = match results.first() {
                Some(r) => *r,
                None => return Err(NativeError::Backend("is_err produced no value".into())),
            };
            let z = cx.builder.ins().iconst(types::I64, 0);
            let cc = if *name == "is_err" { IntCC::NotEqual } else { IntCC::Equal };
            V::plain(cx.builder.ins().icmp(cc, raw, z), Ty::Bool)
        }
        ExprKind::Call("unwrap_or", args) if args.len() == 2 => {
            let o = build_expr(cx, &args[0], funcs, helpers, module)?;
            let d = build_expr(cx, &args[1], funcs, helpers, module)?;
            if matches!(o.ty, Ty::ResI | Ty::ResF | Ty::ResB) {
                let want_d = match o.ty {
                    Ty::ResI => Ty::Int,
                    Ty::ResF => Ty::Float,
                    _ => Ty::Bool,
                };
                if d.ty != want_d {
                    return Err(NativeError::Unsupported(
                        "unwrap_or default type must match the result payload".into(),
                    ));
                }
                let d_bits = match d.ty {
                    Ty::Int => d.val,
                    Ty::Float => cx.builder.ins().bitcast(types::I64, cranelift_codegen::ir::MemFlags::new(), d.val),
                    Ty::Bool => cx.builder.ins().uextend(types::I64, d.val),
                    _ => return Err(NativeError::Backend("unreachable unwrap_or result default".into())),
                };
                let callee = module.declare_func_in_func(helpers.res_unwrap_or_i64, cx.builder.func);
                let call = cx.builder.ins().call(callee, &[o.val, d_bits]);
                drop_temp(cx, o, helpers, module);
                let results = cx.builder.inst_results(call);
                let raw = match results.first() {
                    Some(r) => *r,
                    None => return Err(NativeError::Backend("unwrap_or produced no value".into())),
                };
                return Ok(match o.ty {
                    Ty::ResI => V::plain(raw, Ty::Int),
                    Ty::ResF => V::plain(cx.builder.ins().bitcast(types::F64, cranelift_codegen::ir::MemFlags::new(), raw), Ty::Float),
                    _ => {
                        let z = cx.builder.ins().iconst(types::I64, 0);
                        V::plain(cx.builder.ins().icmp(IntCC::NotEqual, raw, z), Ty::Bool)
                    }
                });
            }
            if o.ty == Ty::ResS {
                if d.ty != Ty::Str {
                    return Err(NativeError::Unsupported(
                        "unwrap_or default type must match the result payload".into(),
                    ));
                }
                // the helper consumes one reference to o and returns an owned string
                let o_owned = own(cx, o, helpers, module);
                let d_owned = own(cx, d, helpers, module);
                let callee = module.declare_func_in_func(helpers.res_unwrap_or_str, cx.builder.func);
                let call = cx.builder.ins().call(callee, &[o_owned, d_owned]);
                let results = cx.builder.inst_results(call);
                return match results.first() {
                    Some(r) => Ok(V { val: *r, ty: Ty::Str, owned: true }),
                    None => Err(NativeError::Backend("unwrap_or produced no value".into())),
                };
            }
            if matches!(o.ty, Ty::OptI | Ty::OptF | Ty::OptB) {
                let want_d = match o.ty {
                    Ty::OptI => Ty::Int,
                    Ty::OptF => Ty::Float,
                    _ => Ty::Bool,
                };
                if d.ty != want_d {
                    return Err(NativeError::Unsupported(
                        "unwrap_or default type must match the option payload".into(),
                    ));
                }
                let d_bits = match d.ty {
                    Ty::Int => d.val,
                    Ty::Float => cx.builder.ins().bitcast(types::I64, cranelift_codegen::ir::MemFlags::new(), d.val),
                    Ty::Bool => cx.builder.ins().uextend(types::I64, d.val),
                    _ => return Err(NativeError::Backend("unreachable unwrap_or default".into())),
                };
                let callee = module.declare_func_in_func(helpers.opt_unwrap_or_i64, cx.builder.func);
                let call = cx.builder.ins().call(callee, &[o.val, d_bits]);
                drop_temp(cx, o, helpers, module);
                let results = cx.builder.inst_results(call);
                let raw = match results.first() {
                    Some(r) => *r,
                    None => return Err(NativeError::Backend("unwrap_or produced no value".into())),
                };
                return Ok(match o.ty {
                    Ty::OptI => V::plain(raw, Ty::Int),
                    Ty::OptF => V::plain(cx.builder.ins().bitcast(types::F64, cranelift_codegen::ir::MemFlags::new(), raw), Ty::Float),
                    Ty::OptB => {
                        let z = cx.builder.ins().iconst(types::I64, 0);
                        V::plain(cx.builder.ins().icmp(IntCC::NotEqual, raw, z), Ty::Bool)
                    }
                    _ => return Err(NativeError::Backend("unreachable unwrap_or option".into())),
                });
            }
            if o.ty == Ty::ResAny {
                return Err(NativeError::Unsupported(
                    "unwrap_or on a result whose Ok payload type is unknown: give the enclosing function a result return type".into(),
                ));
            }
            if o.ty != Ty::OptS || d.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "unwrap_or needs (option, string default)".into(),
                ));
            }
            // take our own references: when Some, the result IS o's block,
            // and the caller's local still decrefs its own reference
            let o_owned = own(cx, o, helpers, module);
            let d_owned = own(cx, d, helpers, module);
            let callee = module.declare_func_in_func(helpers.opt_unwrap_or, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[o_owned, d_owned]);
            let results = cx.builder.inst_results(call);
            match results.first() {
                Some(r) => Ok(V { val: *r, ty: Ty::Str, owned: true }),
                None => Err(NativeError::Backend("unwrap_or produced no value".into())),
            }?
        }
        ExprKind::Map(pairs) => {
            let base = emit_map_new(cx, helpers, module)?;
            let mut cur = V { val: base, ty: Ty::MapS, owned: true };
            // the literal's value type, set by the first pair: a map is all
            // numbers or all strings, and a mixed one is refused by name
            let mut val_ty: Option<Ty> = None;
            for (k, x) in pairs {
                let kv = build_expr(cx, k, funcs, helpers, module)?;
                let vv = build_expr(cx, x, funcs, helpers, module)?;
                if kv.ty != Ty::Str {
                    return Err(NativeError::Unsupported(
                        "a compiled program needs a string key in a map literal".into(),
                    ));
                }
                // a literal is all numbers or all strings; a mixed one is
                // refused by name rather than given a type it does not have
                let ty = match vv.ty {
                    Ty::Int => Ty::MapS,
                    Ty::Str => Ty::MapStr,
                    _ => {
                        return Err(NativeError::Unsupported(
                            "a compiled program can hold a map of numbers or of strings, nothing else: run this program with `midad run` to use another value type".into(),
                        ))
                    }
                };
                match val_ty {
                    None => val_ty = Some(ty),
                    Some(seen) if seen != ty => {
                        return Err(NativeError::Unsupported(
                            "a map literal whose values are not all the same type is not in the native subset yet".into(),
                        ))
                    }
                    Some(_) => {}
                }
                let k_owned = own(cx, kv, helpers, module);
                // the map now owns the key reference, and for a map of strings
                // one reference to the value as well
                let v_slot = if ty == Ty::MapStr {
                    own(cx, vv, helpers, module)
                } else {
                    vv.val
                };
                // map_put moves the entries into a fresh block, so the block
                // this call replaces no longer owns any value: release it with
                // the number path (keys only), or the values would be freed
                // here and again by the map that now holds them.
                let old_block = V { val: cur.val, ty: Ty::MapS, owned: true };
                cur = emit_builder_call(cx, helpers.map_put, old_block, &[k_owned, v_slot], ty, helpers, module)?;
            }
            cur
        }
        ExprKind::Call("put", args) if args.len() == 3 => {
            let m = build_expr(cx, &args[0], funcs, helpers, module)?;
            let k = build_expr(cx, &args[1], funcs, helpers, module)?;
            let v = build_expr(cx, &args[2], funcs, helpers, module)?;
            if m.ty == Ty::MapStr {
                if k.ty != Ty::Str || v.ty != Ty::Str {
                    return Err(NativeError::Unsupported(
                        "native put() needs (map of strings, string key, string value)".into(),
                    ));
                }
                // the map keeps the key and the value it stores, so both go in
                // as owned references, the way the key does for a map of
                // numbers
                let k_owned = own(cx, k, helpers, module);
                let v_owned = own(cx, v, helpers, module);
                // put answers a new map and leaves its argument as it was, the
                // way the interpreter's put does. The runtime copies only a map
                // that is shared, so hand it a second reference: the builder
                // call releases the one it is given.
                let m_owned = V { val: own(cx, m, helpers, module), ty: Ty::MapStr, owned: true };
                return emit_builder_call(
                    cx,
                    helpers.map_put,
                    m_owned,
                    &[k_owned, v_owned],
                    Ty::MapStr,
                    helpers,
                    module,
                );
            }
            if m.ty != Ty::MapS || k.ty != Ty::Str || v.ty != Ty::Int {
                return Err(NativeError::Unsupported(
                    "native put() needs (map, string key, number value)".into(),
                ));
            }
            let k_owned = own(cx, k, helpers, module);
            // same as the map of strings above: a second reference, so a shared
            // map is copied rather than changed in place
            let m_owned = V { val: own(cx, m, helpers, module), ty: Ty::MapS, owned: true };
            emit_builder_call(cx, helpers.map_put, m_owned, &[k_owned, v.val], Ty::MapS, helpers, module)?
        }
        ExprKind::Call("del", args) if args.len() == 2 => {
            let m = build_expr(cx, &args[0], funcs, helpers, module)?;
            let k = build_expr(cx, &args[1], funcs, helpers, module)?;
            let out_ty = if m.ty == Ty::MapStr { Ty::MapStr } else { Ty::MapS };
            if (m.ty != Ty::MapS && m.ty != Ty::MapStr) || k.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native del() needs (map, string key)".into(),
                ));
            }
            // del answers a new map too: the second reference makes a shared map
            // copy instead of losing the key from the caller's map
            let m_owned = own(cx, m, helpers, module);
            let callee = module.declare_func_in_func(helpers.map_del, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[m_owned, k.val]);
            drop_temp(cx, k, helpers, module);
            let results = cx.builder.inst_results(call);
            let raw = match results.first() {
                Some(r) => *r,
                None => return Err(NativeError::Backend("map_del produced no value".into())),
            };
            // release the reference taken above (for an owned temporary that is
            // the one it already had, so nothing leaks and nothing is freed twice)
            emit_decref_ty(cx, m_owned, out_ty, helpers, module);
            V { val: raw, ty: out_ty, owned: true }
        }
        ExprKind::Call("get", args) if args.len() == 2 => {
            let m = build_expr(cx, &args[0], funcs, helpers, module)?;
            let k = build_expr(cx, &args[1], funcs, helpers, module)?;
            if (m.ty != Ty::MapS && m.ty != Ty::MapStr) || k.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native get() needs (map, string key)".into(),
                ));
            }
            let map_ty = m.ty;
            // a map of strings answers an option, so it asks for the lookup that
            // answers 0 on a miss instead of trapping
            let helper = if map_ty == Ty::MapStr { helpers.map_get_opt } else { helpers.map_get };
            let callee = module.declare_func_in_func(helper, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[m.val, k.val]);
            drop_temp(cx, m, helpers, module);
            drop_temp(cx, k, helpers, module);
            let results = cx.builder.inst_results(call);
            match results.first() {
                Some(r) if map_ty == Ty::MapStr => {
                    // get answers an option: Some is the block pointer itself,
                    // and the map keeps its own reference to that value, so the
                    // answer needs a reference of its own. A missing key is the
                    // none sentinel, a static block, so the incref is a no-op on
                    // it and one path serves both answers.
                    let raw = *r;
                    let zero = cx.builder.ins().iconst(types::I64, 0);
                    let hit = cx.builder.ins().icmp(IntCC::NotEqual, raw, zero);
                    let none = emit_opt_none(cx, helpers, module)?;
                    let val = cx.builder.ins().select(hit, raw, none);
                    emit_incref(cx, val, helpers, module);
                    V { val, ty: Ty::OptS, owned: true }
                }
                Some(r) => V::plain(*r, Ty::Int),
                None => return Err(NativeError::Backend("map_get produced no value".into())),
            }
        }
        ExprKind::Call("has", args) if args.len() == 2 => {
            let m = build_expr(cx, &args[0], funcs, helpers, module)?;
            let k = build_expr(cx, &args[1], funcs, helpers, module)?;
            if (m.ty != Ty::MapS && m.ty != Ty::MapStr) || k.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native has() needs (map, string key)".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.map_has, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[m.val, k.val]);
            drop_temp(cx, m, helpers, module);
            drop_temp(cx, k, helpers, module);
            let results = cx.builder.inst_results(call);
            let raw = match results.first() {
                Some(r) => *r,
                None => return Err(NativeError::Backend("map_has produced no value".into())),
            };
            let z = cx.builder.ins().iconst(types::I64, 0);
            V::plain(cx.builder.ins().icmp(IntCC::NotEqual, raw, z), Ty::Bool)
        }
        ExprKind::Call("len", args) if args.len() == 1 => {
            let v = build_expr(cx, &args[0], funcs, helpers, module)?;
            if v.ty == Ty::ListI || v.ty == Ty::ListS || v.ty == Ty::ListF {
                let callee = module.declare_func_in_func(helpers.list_len, cx.builder.func);
                let call = cx.builder.ins().call(callee, &[v.val]);
                drop_temp(cx, v, helpers, module);
                let results = cx.builder.inst_results(call);
                return match results.first() {
                    Some(r) => Ok(V::plain(*r, Ty::Int)),
                    None => Err(NativeError::Backend("list_len produced no value".into())),
                };
            }
            if v.ty == Ty::MapS || v.ty == Ty::MapStr {
                let callee = module.declare_func_in_func(helpers.map_len, cx.builder.func);
                let call = cx.builder.ins().call(callee, &[v.val]);
                drop_temp(cx, v, helpers, module);
                let results = cx.builder.inst_results(call);
                return match results.first() {
                    Some(r) => Ok(V::plain(*r, Ty::Int)),
                    None => Err(NativeError::Backend("map_len produced no value".into())),
                };
            }
            if v.ty != Ty::Str {
                return Err(NativeError::Unsupported(
                    "native len() only supports strings, lists and maps for now".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.strlen, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[v.val]);
            drop_temp(cx, v, helpers, module);
            let results = cx.builder.inst_results(call);
            match results.first() {
                Some(v) => V::plain(*v, Ty::Int),
                None => return Err(NativeError::Backend("strlen produced no value".into())),
            }
        }
        // int(x): identity for a number, a cast for a float, a parse for a
        // string (which aborts on non-numeric text, exactly like the interpreter)
        ExprKind::Call("int", args) if args.len() == 1 => {
            let v = build_expr(cx, &args[0], funcs, helpers, module)?;
            match v.ty {
                Ty::Int => V { val: v.val, ty: Ty::Int, owned: false },
                Ty::Float => {
                    let callee = module.declare_func_in_func(helpers.float_to_int, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[v.val]);
                    match cx.builder.inst_results(call).first() {
                        Some(r) => V::plain(*r, Ty::Int),
                        None => return Err(NativeError::Backend("int() produced no value".into())),
                    }
                }
                Ty::Str => {
                    let callee = module.declare_func_in_func(helpers.parse_int, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[v.val]);
                    drop_temp(cx, v, helpers, module);
                    let results = cx.builder.inst_results(call);
                    match results.first() {
                        Some(r) => V::plain(*r, Ty::Int),
                        None => return Err(NativeError::Backend("int() produced no value".into())),
                    }
                }
                _ => return Err(NativeError::Unsupported("int() takes a number or a string in native subset".into())),
            }
        }
        ExprKind::Call("float.fixed", args) if args.len() == 2 => {
            let v = build_expr(cx, &args[0], funcs, helpers, module)?;
            let d = build_expr(cx, &args[1], funcs, helpers, module)?;
            let f = match v.ty {
                Ty::Float => v.val,
                Ty::Int => cx.builder.ins().fcvt_from_sint(types::F64, v.val),
                _ => {
                    return Err(NativeError::Unsupported(
                        "float.fixed needs a number in the native subset".into(),
                    ))
                }
            };
            if d.ty != Ty::Int {
                return Err(NativeError::Unsupported(
                    "float.fixed needs a whole number of decimals in the native subset".into(),
                ));
            }
            let callee = module.declare_func_in_func(helpers.float_fixed, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[f, d.val]);
            drop_temp(cx, v, helpers, module);
            drop_temp(cx, d, helpers, module);
            match cx.builder.inst_results(call).first().copied() {
                Some(r) => V { val: r, ty: Ty::Str, owned: true },
                None => return Err(NativeError::Backend("float.fixed produced no value".into())),
            }
        }
        ExprKind::Call("float", args) if args.len() == 1 => {
            let v = build_expr(cx, &args[0], funcs, helpers, module)?;
            match v.ty {
                Ty::Float => V { val: v.val, ty: Ty::Float, owned: false },
                Ty::Int => {
                    let f = cx.builder.ins().fcvt_from_sint(types::F64, v.val);
                    V::plain(f, Ty::Float)
                }
                _ => return Err(NativeError::Unsupported("float() takes a number in native subset".into())),
            }
        }
ExprKind::Call("str", args) if args.len() == 1 => {
            let v = build_expr(cx, &args[0], funcs, helpers, module)?;
            stringify(cx, v, helpers, module)?
        }
        // A hole in a string stringifies exactly as `str` does. The checker has
        // already refused one over an option or a result (E0262), so the value
        // here is a string, a number, a float or a boolean.
        ExprKind::Hole(inner) => {
            let v = build_expr(cx, inner, funcs, helpers, module)?;
            stringify(cx, v, helpers, module)?
        }
        // html("NAME"): render an `html:NAME` template. The template compiles to
        // a plan of escaped literal text and hole positions (crate::html::plan)
        // and the string is built with the ordinary concat helper, so the bytes
        // match what the interpreter renders. A user-defined `html` still wins,
        // as it does for any builtin.
        ExprKind::Call(name, args)
            if *name == "html" && !cx.html.is_empty() && !funcs.contains_key("html") =>
        {
            let tname = match (args.len(), args.first().map(|a| &a.kind)) {
                (1 | 2, Some(ExprKind::Str(t))) => t.as_str(),
                _ => {
                    return Err(NativeError::Unsupported(
                        "native `html` takes one template name literal, e.g. html(\"page\")".into(),
                    ))
                }
            };
            // A native build reads a template's holes from variables of the
            // same name, so the map form is accepted only when every key maps
            // the variable of that name: anything else would read a different
            // variable and silently render the wrong thing.
            if let Some(m) = args.get(1) {
                let ExprKind::Map(pairs) = &m.kind else {
                    return Err(NativeError::Unsupported(
                        "`html` with a map held in a variable: a native build binds a template's holes by name, so write the map out at the call as {\"name\": name}".into(),
                    ));
                };
                for (k, v) in pairs {
                    let ExprKind::Str(key) = &k.kind else {
                        return Err(NativeError::Unsupported(
                            "`html` with a computed hole name".into(),
                        ));
                    };
                    if !matches!(&v.kind, ExprKind::Ident(n) if *n == key.as_str()) {
                        return Err(NativeError::Unsupported(format!(
                            "`html` mapping `{key}` to something other than the variable `{key}`: a native build reads a template's holes by name"
                        )));
                    }
                }
            }
            let templates = cx.html;
            let tpl = match templates.iter().find(|t| t.name == tname) {
                Some(t) => t,
                None => {
                    return Err(NativeError::Unsupported(format!(
                        "no `html:{tname}` block in this file"
                    )))
                }
            };
            // Every template goes out as its instruction list, flat or not:
            // one growable buffer takes the literals and the holes, so a
            // render allocates one block and nothing per piece.
            let (ops, sites) = midad_core::html::program(&tpl.nodes);
            emit_html_ops(cx, &ops, &sites, funcs, helpers, module)?
        }
        ExprKind::Call(name, args) => {
            if !funcs.contains_key(*name) {
                if let Some(intent) = cx.intents.iter().find(|i| i.name == *name) {
                    return match &intent.fallback {
                        Some(fb) => build_expr(cx, fb, funcs, helpers, module),
                        None => Err(NativeError::Unsupported(format!(
                            "`ai:intent {name}`: a native build has no model, and the intent has no fallback to use instead"
                        ))),
                    };
                }
            }
            let sig = match funcs.get(*name) {
                Some(s) => s,
                None => {
                    return Err(NativeError::Unsupported(format!(
                        "call to non-native function {name} in native subset"
                    )))
                }
            };
            if args.len() != sig.params.len() {
                return Err(NativeError::Unsupported(format!(
                    "arity mismatch in call to {name}"
                )));
            }
            let mut argv = Vec::with_capacity(args.len());
            for (i, (a, want)) in args.iter().zip(&sig.params).enumerate() {
                let prev_expect = cx.expect;
                if want.is_res() || want.is_opt() {
                    cx.expect = Some(*want);
                }
                let built = build_expr(cx, a, funcs, helpers, module);
                cx.expect = prev_expect;
                let v = built?;
                if v.ty != *want {
                    return Err(NativeError::Unsupported(format!(
                        "type mismatch in call to {name}: expected {want:?}, got {:?}",
                        v.ty
                    )));
                }
                // a result argument's Err payload must match the parameter's,
                // or `if let Err(e)` on the parameter would mistype the payload
                if want.is_res() && v.ty.is_res() {
                    if let Some(Some(want_err)) = sig.param_errs.get(i) {
                        let arg_err = err_ty_of(a, cx, funcs).unwrap_or(Ty::Str);
                        if arg_err != *want_err {
                            return Err(NativeError::Unsupported(format!(
                                "Err payload mismatch in call to {name}: expected {want_err:?}, got {arg_err:?}"
                            )));
                        }
                    }
                }
                argv.push(own(cx, v, helpers, module));
            }
            // Every compiled call is counted, so a recursive function stops
            // with the diagnostic the interpreter gives instead of running out
            // of C stack and killing the process.
            let enter = module.declare_func_in_func(helpers.depth_enter, cx.builder.func);
            cx.builder.ins().call(enter, &[]);
            let callee = module.declare_func_in_func(sig.id, cx.builder.func);
            let call = cx.builder.ins().call(callee, &argv);
            let results: Vec<cranelift_codegen::ir::Value> = cx.builder.inst_results(call).to_vec();
            let leave = module.declare_func_in_func(helpers.depth_leave, cx.builder.func);
            cx.builder.ins().call(leave, &[]);
            match (sig.ret, results.first()) {
                (Some(t), Some(v)) => V { val: *v, ty: t, owned: t == Ty::Str },
                (None, _) => {
                    return Err(NativeError::Unsupported(
                        "void call used as a value in native subset".into(),
                    ))
                }
                (Some(_), None) => {
                    return Err(NativeError::Backend("call produced no value".into()))
                }
            }
        }
        ExprKind::Try(inner) => {
            let v = build_expr(cx, inner, funcs, helpers, module)?;
            if v.ty.is_res() {
                match cx.fn_ret {
                    Some(t) if t.is_res() => t,
                    _ => {
                        return Err(NativeError::Unsupported(
                            "native `?` on a result needs the function to return a result".into(),
                        ))
                    }
                };
                let callee = module.declare_func_in_func(helpers.res_is_err, cx.builder.func);
                let call = cx.builder.ins().call(callee, &[v.val]);
                let results = cx.builder.inst_results(call);
                let raw = match results.first() {
                    Some(r) => *r,
                    None => return Err(NativeError::Backend("is_err produced no value".into())),
                };
                let z = cx.builder.ins().iconst(types::I64, 0);
                let is_err = cx.builder.ins().icmp(IntCC::NotEqual, raw, z);
                let err_b = cx.builder.create_block();
                let ok_b = cx.builder.create_block();
                cx.builder.ins().brif(is_err, err_b, &[], ok_b, &[]);

                // Err: the value already IS a valid return value (Err
                // payloads are always strings and the block layout is
                // uniform), so release locals and return it unchanged.
                cx.builder.switch_to_block(err_b);
                let out = own(cx, v, helpers, module);
                decref_all(cx, helpers, module);
                cx.builder.ins().return_(&[out]);
                cx.builder.seal_block(err_b);

                // Ok: yield the payload.
                cx.builder.switch_to_block(ok_b);
                cx.builder.seal_block(ok_b);
                return extract_res_payload(cx, v, helpers, module);
            }
            if !v.ty.is_opt() {
                return Err(NativeError::Unsupported(
                    "native `?` only unwraps options and results for now".into(),
                ));
            }
            match cx.fn_ret {
                Some(t) if t.is_opt() => t,
                _ => {
                    return Err(NativeError::Unsupported(
                        "native `?` needs the function to return an option".into(),
                    ))
                }
            };
            let callee = module.declare_func_in_func(helpers.opt_is_some, cx.builder.func);
            let call = cx.builder.ins().call(callee, &[v.val]);
            let results = cx.builder.inst_results(call);
            let raw = match results.first() {
                Some(r) => *r,
                None => return Err(NativeError::Backend("is_some produced no value".into())),
            };
            let z = cx.builder.ins().iconst(types::I64, 0);
            let is_none = cx.builder.ins().icmp(IntCC::Equal, raw, z);
            let none_b = cx.builder.create_block();
            let ok_b = cx.builder.create_block();
            cx.builder.ins().brif(is_none, none_b, &[], ok_b, &[]);

            // None: release every local and return the shared None sentinel.
            // `v` itself is the sentinel on this path, so nothing leaks.
            cx.builder.switch_to_block(none_b);
            decref_all(cx, helpers, module);
            let sentinel = emit_opt_none(cx, helpers, module)?;
            cx.builder.ins().return_(&[sentinel]);
            cx.builder.seal_block(none_b);

            // Some: yield the payload, releasing the box for scalar options.
            cx.builder.switch_to_block(ok_b);
            cx.builder.seal_block(ok_b);
            match v.ty {
                // the payload IS the option's string block pointer
                Ty::OptS => V { val: v.val, ty: Ty::Str, owned: v.owned },
                Ty::OptI | Ty::OptF | Ty::OptB => {
                    let owned_v = own(cx, v, helpers, module);
                    let callee = module.declare_func_in_func(helpers.box_value, cx.builder.func);
                    let call = cx.builder.ins().call(callee, &[owned_v]);
                    let results = cx.builder.inst_results(call);
                    let raw = match results.first() {
                        Some(r) => *r,
                        None => return Err(NativeError::Backend("box_value produced no value".into())),
                    };
                    emit_decref(cx, owned_v, helpers, module);
                    match v.ty {
                        Ty::OptI => V::plain(raw, Ty::Int),
                        Ty::OptF => V::plain(
                            cx.builder.ins().bitcast(types::F64, cranelift_codegen::ir::MemFlags::new(), raw),
                            Ty::Float,
                        ),
                        _ => {
                            let z = cx.builder.ins().iconst(types::I64, 0);
                            V::plain(cx.builder.ins().icmp(IntCC::NotEqual, raw, z), Ty::Bool)
                        }
                    }
                }
                _ => return Err(NativeError::Backend("unreachable `?` option".into())),
            }
        }
        // Every expression form is handled above; this arm is kept so a new
        // variant added to the AST fails loudly here instead of silently
        // falling through.
        #[allow(unreachable_patterns)]
        other => {
            return Err(NativeError::Unsupported(format!(
                "expression form {other:?} not in native subset"
            )))
        }
    };
    Ok(v)
}

/// Integer div/rem with a zero-divisor check: routes to midad_rt_div_zero
/// (clean exit 1) instead of trapping the process.
/// Trap the way a division by zero always has, unless `den` is non-zero.
fn guard_nonzero<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    den: cranelift_codegen::ir::Value,
    helpers: &Helpers,
    module: &mut M,
) -> Result<(), NativeError> {
    let zero = cx.builder.ins().iconst(types::I64, 0);
    let is_zero = cx.builder.ins().icmp(IntCC::Equal, den, zero);
    let trap_b = cx.builder.create_block();
    let ok_b = cx.builder.create_block();
    cx.builder.ins().brif(is_zero, trap_b, &[], ok_b, &[]);

    cx.builder.switch_to_block(trap_b);
    let callee = module.declare_func_in_func(helpers.div_zero, cx.builder.func);
    cx.builder.ins().call(callee, &[]);
    cx.builder.ins().trap(cranelift_codegen::ir::TrapCode::user(1).unwrap_or(cranelift_codegen::ir::TrapCode::STACK_OVERFLOW));
    cx.builder.seal_block(trap_b);

    cx.builder.switch_to_block(ok_b);
    cx.builder.seal_block(ok_b);
    Ok(())
}

/// Leave through `midad_rt_overflow` when `cond` (an i8/bool value) is true.
fn guard_overflow_if<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    cond: cranelift_codegen::ir::Value,
    helpers: &Helpers,
    module: &mut M,
) {
    let trap_b = cx.builder.create_block();
    let ok_b = cx.builder.create_block();
    cx.builder.set_cold_block(trap_b);
    cx.builder.ins().brif(cond, trap_b, &[], ok_b, &[]);
    cx.builder.switch_to_block(trap_b);
    let callee = module.declare_func_in_func(helpers.overflow, cx.builder.func);
    cx.builder.ins().call(callee, &[]);
    cx.builder.ins().trap(cranelift_codegen::ir::TrapCode::user(1).unwrap_or(cranelift_codegen::ir::TrapCode::STACK_OVERFLOW));
    cx.builder.seal_block(trap_b);
    cx.builder.switch_to_block(ok_b);
    cx.builder.seal_block(ok_b);
}

/// `+`, `-` and `*` on numbers refuse to wrap, like the interpreter and the C
/// backend, using Cranelift's overflow-reporting instructions.
fn checked_int_op<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    op: &BinOp,
    a: cranelift_codegen::ir::Value,
    b: cranelift_codegen::ir::Value,
    helpers: &Helpers,
    module: &mut M,
) -> cranelift_codegen::ir::Value {
    let (r, ov) = {
        let ins = &mut *cx.builder;
        match op {
            BinOp::Add => ins.ins().sadd_overflow(a, b),
            BinOp::Sub => ins.ins().ssub_overflow(a, b),
            _ => ins.ins().smul_overflow(a, b),
        }
    };
    guard_overflow_if(cx, ov, helpers, module);
    r
}

/// The one quotient that does not fit: the smallest number divided by -1.
fn guard_min_over_neg1<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    num: cranelift_codegen::ir::Value,
    den: cranelift_codegen::ir::Value,
    helpers: &Helpers,
    module: &mut M,
) {
    let ov = {
        let ins = &mut *cx.builder;
        let min = ins.ins().iconst(types::I64, i64::MIN);
        let m1 = ins.ins().iconst(types::I64, -1);
        let a = ins.ins().icmp(IntCC::Equal, num, min);
        let b = ins.ins().icmp(IntCC::Equal, den, m1);
        ins.ins().band(a, b)
    };
    guard_overflow_if(cx, ov, helpers, module);
}

fn guard_div<M: Module>(
    cx: &mut BodyCx<'_, '_, '_>,
    num: cranelift_codegen::ir::Value,
    den: cranelift_codegen::ir::Value,
    helpers: &Helpers,
    module: &mut M,
    rem: bool,
) -> Result<cranelift_codegen::ir::Value, NativeError> {
    guard_nonzero(cx, den, helpers, module)?;
    guard_min_over_neg1(cx, num, den, helpers, module);
    let v = if rem {
        cx.builder.ins().srem(num, den)
    } else {
        cx.builder.ins().sdiv(num, den)
    };
    Ok(v)
}

fn build_binary<'s, M: Module>(
    cx: &mut BodyCx<'s, '_, '_>,
    op: BinOp,
    l: &Expr<'s>,
    r: &Expr<'s>,
    funcs: &HashMap<String, FuncSig>,
    helpers: &Helpers,
    module: &mut M,
) -> Result<V, NativeError> {
    // boolean operators first: operands must be bool
    if matches!(op, BinOp::And | BinOp::Or) {
        let lv = build_expr(cx, l, funcs, helpers, module)?;
        let rv = build_expr(cx, r, funcs, helpers, module)?;
        if lv.ty != Ty::Bool || rv.ty != Ty::Bool {
            return Err(NativeError::Unsupported(
                "&&/|| need boolean operands in native subset".into(),
            ));
        }
        let val = match op {
            BinOp::And => cx.builder.ins().band(lv.val, rv.val),
            _ => cx.builder.ins().bor(lv.val, rv.val),
        };
        return Ok(V::plain(val, Ty::Bool));
    }
    let lv = build_expr(cx, l, funcs, helpers, module)?;
    let rv = build_expr(cx, r, funcs, helpers, module)?;
    if lv.ty != rv.ty {
        return Err(NativeError::Unsupported(
            "no implicit number/float conversion in native subset".into(),
        ));
    }
    if lv.ty == Ty::Str {
        return match op {
            BinOp::Add => {
                let callee = module.declare_func_in_func(helpers.concat, cx.builder.func);
                let call = cx.builder.ins().call(callee, &[lv.val, rv.val]);
                drop_temp(cx, lv, helpers, module);
                drop_temp(cx, rv, helpers, module);
                let results = cx.builder.inst_results(call);
                match results.first() {
                    Some(v) => Ok(V { val: *v, ty: Ty::Str, owned: true }),
                    None => Err(NativeError::Backend("concat produced no value".into())),
                }
            }
            BinOp::Eq | BinOp::Ne => {
                let callee = module.declare_func_in_func(helpers.streq, cx.builder.func);
                let call = cx.builder.ins().call(callee, &[lv.val, rv.val]);
                let results = cx.builder.inst_results(call);
                let eq = match results.first() {
                    Some(v) => *v,
                    None => return Err(NativeError::Backend("streq produced no value".into())),
                };
                let z = cx.builder.ins().iconst(types::I64, 0);
                let cc = if matches!(op, BinOp::Eq) { IntCC::NotEqual } else { IntCC::Equal };
                let cmp = cx.builder.ins().icmp(cc, eq, z);
                drop_temp(cx, lv, helpers, module);
                drop_temp(cx, rv, helpers, module);
                Ok(V::plain(cmp, Ty::Bool))
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let callee = module.declare_func_in_func(helpers.str_cmp, cx.builder.func);
                let call = cx.builder.ins().call(callee, &[lv.val, rv.val]);
                let results = cx.builder.inst_results(call);
                let ord = match results.first() {
                    Some(v) => *v,
                    None => return Err(NativeError::Backend("str_cmp produced no value".into())),
                };
                let z = cx.builder.ins().iconst(types::I64, 0);
                let cc = match op {
                    BinOp::Lt => IntCC::SignedLessThan,
                    BinOp::Le => IntCC::SignedLessThanOrEqual,
                    BinOp::Gt => IntCC::SignedGreaterThan,
                    _ => IntCC::SignedGreaterThanOrEqual,
                };
                let cmp = cx.builder.ins().icmp(cc, ord, z);
                drop_temp(cx, lv, helpers, module);
                drop_temp(cx, rv, helpers, module);
                Ok(V::plain(cmp, Ty::Bool))
            }
            _ => Err(NativeError::Unsupported(
                "operator on strings not in native subset".into(),
            )),
        };
    }
    if op == BinOp::Div && lv.ty == Ty::Int {
        // `/` is real division: guard the zero, then divide as doubles.
        guard_nonzero(cx, rv.val, helpers, module)?;
        let b = &mut *cx.builder;
        let lf = b.ins().fcvt_from_sint(types::F64, lv.val);
        let rf = b.ins().fcvt_from_sint(types::F64, rv.val);
        return Ok(V::plain(b.ins().fdiv(lf, rf), Ty::Float));
    }
    if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) && lv.ty == Ty::Int {
        let r = checked_int_op(cx, &op, lv.val, rv.val, helpers, module);
        return Ok(V::plain(r, Ty::Int));
    }
    let b = &mut *cx.builder;
    let v = match (&op, lv.ty) {
        (BinOp::Div, Ty::Int) => V::plain(guard_div(cx, lv.val, rv.val, helpers, module, false)?, Ty::Int),
        (BinOp::Rem, Ty::Int) => V::plain(guard_div(cx, lv.val, rv.val, helpers, module, true)?, Ty::Int),
        (BinOp::Add, Ty::Float) => V::plain(b.ins().fadd(lv.val, rv.val), Ty::Float),
        (BinOp::Sub, Ty::Float) => V::plain(b.ins().fsub(lv.val, rv.val), Ty::Float),
        (BinOp::Mul, Ty::Float) => V::plain(b.ins().fmul(lv.val, rv.val), Ty::Float),
        (BinOp::Div, Ty::Float) => V::plain(b.ins().fdiv(lv.val, rv.val), Ty::Float),
        (BinOp::Rem, Ty::Float) => {
            return Err(NativeError::Unsupported(
                "% is not defined on float in midad".into(),
            ))
        }
        (BinOp::Eq | BinOp::Ne, Ty::Bool) => {
            let cc = if matches!(op, BinOp::Eq) { IntCC::Equal } else { IntCC::NotEqual };
            let cmp = b.ins().icmp(cc, lv.val, rv.val);
            V::plain(cmp, Ty::Bool)
        }
        (BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, Ty::Int) => {
            let cc = match op {
                BinOp::Eq => IntCC::Equal,
                BinOp::Ne => IntCC::NotEqual,
                BinOp::Lt => IntCC::SignedLessThan,
                BinOp::Le => IntCC::SignedLessThanOrEqual,
                BinOp::Gt => IntCC::SignedGreaterThan,
                _ => IntCC::SignedGreaterThanOrEqual,
            };
            let cmp = b.ins().icmp(cc, lv.val, rv.val);
            V::plain(cmp, Ty::Bool)
        }
        (BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, Ty::Float) => {
            let cc = match op {
                BinOp::Eq => FloatCC::Equal,
                BinOp::Ne => FloatCC::NotEqual,
                BinOp::Lt => FloatCC::LessThan,
                BinOp::Le => FloatCC::LessThanOrEqual,
                BinOp::Gt => FloatCC::GreaterThan,
                _ => FloatCC::GreaterThanOrEqual,
            };
            let cmp = b.ins().fcmp(cc, lv.val, rv.val);
            V::plain(cmp, Ty::Bool)
        }
        _ => {
            return Err(NativeError::Unsupported(format!(
                "operator on {:?} not in native subset",
                lv.ty
            )))
        }
    };
    Ok(v)
}
