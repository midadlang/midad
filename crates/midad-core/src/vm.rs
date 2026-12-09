//! A small bytecode executor for the common shape of midad code.
//!
//! The tree walker stays the interpreter of record. This module compiles a
//! block only when every statement in it falls inside a deliberately small
//! subset, and the caller runs the tree walker exactly as before otherwise, so
//! the fast path is an optimisation and never a second language definition.
//!
//! What the subset allows:
//! - `let` at the top level of the block (these become slots);
//! - `set` to those slots, at any depth;
//! - `while`, `if`/`else` with blocks that declare nothing;
//! - expressions of literals, slot reads, unary and binary operators, and calls.
//!
//! Anything else, including a `let` inside a loop body or an assignment to a
//! state variable, makes the compiler refuse the block, and the tree walker
//! runs it. Both paths produce the same values, which is what the tests check.

use crate::ast::{BinOp, Expr, ExprKind, Span, Stmt, UnOp};
use crate::value::{Key, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The comparison a fused loop test performs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cmp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Instr {
    PushK(u32),
    Load(u16),
    Store(u16),
    Pop,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Neg,
    Not,
    Jump(u32),
    JumpIfFalse(u32),
    JumpIfTrue(u32),
    /// Call a function or builtin by name with `argc` arguments on the stack.
    Call(u32, u8),
    /// One unit of fuel, carrying the span used for errors.
    Tick(u32),
    /// Leave the block with the value on top of the stack.
    Return,
    /// Pop `n` values and push them as a list, first pushed first.
    MakeList(u32),
    /// `consts[k] + <top>` where the constant is a string literal: one string of
    /// the right size instead of a copy of the literal that then has to grow.
    AddKL(u32),
    /// `consts[k] + str(<top>)`: as `AddKL`, and a number is written straight
    /// into the result instead of into a string of its own first.
    AddKLStr(u32),
    /// Pop one value per key of `keysets[i]` and push them as a map. The keys are
    /// string literals; a repeated key keeps the last value, as the tree walker's
    /// insert does.
    MakeMap(u32),
    /// `push(xs, v)`, `put(m, k, v)` and the other in-place collection calls whose
    /// first argument is the slot `slot`. The arguments after the first are on
    /// the stack. When the slot holds the kind of collection the call works on,
    /// it is taken out of the slot, handed to the call (so a collection nothing
    /// else holds is changed in place instead of copied) and the answer is stored
    /// back into the slot, which is what the tree walker does; otherwise the call
    /// runs as an ordinary one on a copy of the slot.
    CallInPlace { call: u32, argc: u8, slot: u16 },
    /// `slots[i] <op> consts[k]`, and jump to `to` when it is false: the loop
    /// condition `i < 20000000`, which is otherwise a Load, a PushK, a compare
    /// and a jump on every iteration.
    CmpJump { cmp: Cmp, slot: u16, k: u32, to: u32 },
    /// `slots[i] = slots[i] + consts[k]`: the counter pattern `n = n + 1`,
    /// which is a Load, a PushK, an Add and a Store as four instructions and
    /// one here.
    AddConst(u16, u32),
    /// `slots[src] % consts[kmod] <cmp> consts[kcmp]`, jumping to `to` when it
    /// is false: the branch `if (i % 7 == 0)`, which is a Load, a PushK, a Rem,
    /// a PushK, a compare and a jump as six instructions and one here.
    RemCmpJump { src: u16, kmod: u32, kcmp: u32, cmp: Cmp, to: u32 },
    /// `slots[dst] = slots[dst] + slots[src] % consts[k]`: the body
    /// `total = total + i % 13`, six instructions as one.
    AddRem { dst: u16, src: u16, k: u32 },
    /// `slots[dst] = slots[dst] + slots[src]`: the accumulator
    /// `sum = sum + i`, a Load, a Load, an Add and a Store as one.
    AddSlot { dst: u16, src: u16 },
}

/// The comparison operator a `Cmp` stands for, so the fused instructions and
/// `CmpJump` build the same general fallback.
pub fn cmp_binop(cmp: Cmp) -> BinOp {
    match cmp {
        Cmp::Lt => BinOp::Lt,
        Cmp::Le => BinOp::Le,
        Cmp::Gt => BinOp::Gt,
        Cmp::Ge => BinOp::Ge,
        Cmp::Eq => BinOp::Eq,
        Cmp::Ne => BinOp::Ne,
    }
}

/// A compiled block. `slots` names the variables the block declares, in order.
pub struct Program<'a> {
    pub code: Vec<Instr>,
    pub consts: Vec<Value>,
    pub calls: Vec<&'a str>,
    pub spans: Vec<Span>,
    pub slots: Vec<&'a str>,
    /// Key lists of the map literals, in the order their values are pushed.
    pub keysets: Vec<Vec<Key>>,
}

/// Builtins the fast path may call: pure, answered by the builtin dispatcher,
/// and with no special meaning in the tree walker.
const BUILTINS: &[&str] = &[
    "print", "str", "len", "int", "float", "type_of",
    "split", "join", "upper", "lower", "replace", "trim", "chars",
    "contains", "starts_with", "ends_with", "lines",
    "at", "get", "keys", "has",
    "json.stringify", "json.parse",
    "abs", "min", "max", "round", "floor", "ceil", "idiv", "respond",
];

/// Calls the tree walker runs in place when their first argument is a bare
/// variable holding the right kind of collection, and the kind each works on
/// (true: a list, false: a map).
fn in_place_kind(name: &str) -> Option<bool> {
    // `true`: the call changes its first argument in place and answers nothing.
    // `false`: it answers a new collection and leaves the argument alone, so it
    // takes the in-place path only when the answer is stored straight back into
    // that same slot (`m = put(m, ...)`). The names live in one table in
    // `check`, which the interpreter's in-place path reads too.
    match name {
        "put" | "del" => Some(false),
        other => crate::check::in_place_kind(other),
    }
}

struct Compiler<'a> {
    code: Vec<Instr>,
    consts: Vec<Value>,
    calls: Vec<&'a str>,
    spans: Vec<Span>,
    slots: Vec<&'a str>,
    keysets: Vec<Vec<Key>>,
    /// A function body: its frame is dropped when it returns, so a `return` needs
    /// no write-back of the block's slots into an enclosing scope.
    fn_body: bool,
    /// The target of the assignment being compiled, when its answer is stored
    /// straight back into the same slot (`m = put(m, ...)`). Only that shape may
    /// change a map slot in place: the old map cannot be reached afterwards.
    set_target: Option<&'a str>,
}

/// Refusal: the block is not in the subset, so the tree walker should run it.
struct No;

type C<T> = Result<T, No>;

impl<'a> Compiler<'a> {
    fn k(&mut self, v: Value) -> u32 {
        self.consts.push(v);
        (self.consts.len() - 1) as u32
    }

    fn span(&mut self, s: Span) -> u32 {
        self.spans.push(s);
        (self.spans.len() - 1) as u32
    }

    fn slot(&self, name: &str) -> Option<u16> {
        self.slots.iter().position(|n| *n == name).map(|i| i as u16)
    }

    /// Compile a statement list. `top` allows `let`; nested blocks do not, so
    /// that a loop body never re-declares a slot.
    fn block(&mut self, body: &'a [Stmt<'a>], top: bool) -> C<()> {
        for s in body {
            match s {
                Stmt::Let { name, expr, span, .. } if top => {
                    let at = self.span(*span);
                    self.code.push(Instr::Tick(at));
                    self.expr(expr)?;
                    if self.slot(name).is_none() {
                        self.slots.push(name);
                    }
                    let idx = self.slot(name).ok_or(No)?;
                    self.code.push(Instr::Store(idx));
                }
                Stmt::Set { name, expr, span } => {
                    let at = self.span(*span);
                    self.code.push(Instr::Tick(at));
                    if let Some(idx) = self.counter(name, expr) {
                        self.code.push(idx);
                        continue;
                    }
                    if let Some(idx) = self.add_rem(name, expr) {
                        self.code.push(idx);
                        continue;
                    }
                    if let Some(idx) = self.add_slot(name, expr) {
                        self.code.push(idx);
                        continue;
                    }
                    // Tell the call compiler when the answer lands in this same
                    // slot: `m = put(m, k, v)` is the one shape where the map can
                    // change in place, because nothing can reach the old one
                    // afterwards.
                    let same = match &expr.kind {
                        ExprKind::Call(fname, args) if matches!(*fname, "put" | "del") => {
                            matches!(args.first().map(|a| &a.kind), Some(ExprKind::Ident(n)) if *n == *name)
                        }
                        _ => false,
                    };
                    if same {
                        self.set_target = Some(name);
                    }
                    let compiled = self.expr(expr);
                    self.set_target = None;
                    compiled?;
                    let idx = self.slot(name).ok_or(No)?;
                    self.code.push(Instr::Store(idx));
                }
                Stmt::If { cond, then, els, span } => {
                    let at = self.span(*span);
                    self.code.push(Instr::Tick(at));
                    let fused = self.rem_cmp_jump(cond);
                    let jf = match fused {
                        Some(i) => {
                            let jf = self.code.len();
                            self.code.push(i);
                            jf
                        }
                        None => {
                            self.expr(cond)?;
                            let jf = self.code.len();
                            self.code.push(Instr::JumpIfFalse(0));
                            jf
                        }
                    };
                    self.block(then, false)?;
                    let jend = self.code.len();
                    self.code.push(Instr::Jump(0));
                    let else_at = self.code.len() as u32;
                    self.code[jf] = match fused {
                        Some(Instr::RemCmpJump { src, kmod, kcmp, cmp, .. }) => {
                            Instr::RemCmpJump { src, kmod, kcmp, cmp, to: else_at }
                        }
                        _ => Instr::JumpIfFalse(else_at),
                    };
                    self.block(els, false)?;
                    let end = self.code.len() as u32;
                    self.code[jend] = Instr::Jump(end);
                }
                Stmt::While { cond, body, span } => {
                    let at = self.span(*span);
                    let start = self.code.len() as u32;
                    self.code.push(Instr::Tick(at));
                    let fused = self.cmp_jump(cond, start);
                    // The placeholder is pushed after the condition's code, and
                    // `jf` names it. Taking `jf` before emitting the condition
                    // pointed it at the condition's first instruction, which the
                    // patch below then overwrote with the jump: the loop tested
                    // nothing and ran zero times whenever the bound was not a
                    // literal the fused compare could take.
                    let jf = match fused {
                        Some(i) => {
                            let jf = self.code.len();
                            self.code.push(i);
                            jf
                        }
                        None => {
                            self.expr(cond)?;
                            let jf = self.code.len();
                            self.code.push(Instr::JumpIfFalse(0));
                            jf
                        }
                    };
                    self.block(body, false)?;
                    self.code.push(Instr::Jump(start));
                    let end = self.code.len() as u32;
                    if let Some(Instr::CmpJump { cmp, slot, k, .. }) = fused {
                        self.code[jf] = Instr::CmpJump { cmp, slot, k, to: end };
                    } else {
                        self.code[jf] = Instr::JumpIfFalse(end);
                    }
                }
                Stmt::Call { expr, span } => {
                    let at = self.span(*span);
                    self.code.push(Instr::Tick(at));
                    self.expr(expr)?;
                    self.code.push(Instr::Pop);
                }
                Stmt::Return { expr, span } => {
                    // A compiled block writes its slots back into the enclosing
                    // scope when it finishes, and a `return` skips that. Refuse
                    // the block when it declares any slot, so the only compiled
                    // returns are in blocks with nothing to write back and the
                    // two paths cannot disagree.
                    if !self.slots.is_empty() && !self.fn_body {
                        return Err(No);
                    }
                    let at = self.span(*span);
                    self.code.push(Instr::Tick(at));
                    match expr {
                        Some(e) => self.expr(e)?,
                        None => {
                            let k = self.k(Value::Null);
                            self.code.push(Instr::PushK(k));
                        }
                    }
                    self.code.push(Instr::Return);
                }
                // `par`, `if let` and anything newer: leave it to the tree
                // walker rather than teach this executor every feature.
                _ => return Err(No),
            }
        }
        Ok(())
    }

    /// `name = name + <int or float literal>`, as one instruction. Returns
    /// `None` for anything else, including `name = other + 1`, so the general
    /// path keeps its meaning.
    fn counter(&mut self, name: &str, e: &Expr<'a>) -> Option<Instr> {
        let ExprKind::Binary(BinOp::Add, l, r) = &e.kind else { return None };
        let lit = |x: &Expr<'a>| match &x.kind {
            ExprKind::Int(i) => Some(Value::Int(*i)),
            ExprKind::Float(f) => Some(Value::Float(*f)),
            _ => None,
        };
        let is_self = |x: &Expr<'a>| matches!(&x.kind, ExprKind::Ident(n) if *n == name);
        let v = if is_self(l) {
            lit(r)?
        } else if is_self(r) {
            lit(l)?
        } else {
            return None;
        };
        let idx = self.slot(name)?;
        let k = self.k(v);
        Some(Instr::AddConst(idx, k))
    }

    /// `name = name + x % k` where `name` and `x` are slots and `k` is an int
    /// literal, as one instruction. Anything else returns `None`.
    fn add_rem(&mut self, name: &str, e: &Expr<'a>) -> Option<Instr> {
        let ExprKind::Binary(BinOp::Add, l, r) = &e.kind else { return None };
        let is_self = |x: &Expr<'a>| matches!(&x.kind, ExprKind::Ident(n) if *n == name);
        let other = if is_self(l) {
            r
        } else if is_self(r) {
            l
        } else {
            return None;
        };
        let dst = self.slot(name)?;
        let ExprKind::Binary(BinOp::Rem, m, d) = &other.kind else { return None };
        let ExprKind::Ident(src) = &m.kind else { return None };
        let ExprKind::Int(kv) = &d.kind else { return None };
        let src = self.slot(src)?;
        let k = self.k(Value::Int(*kv));
        Some(Instr::AddRem { dst, src, k })
    }

    /// `name = name + x` where both are slots, as one instruction.
    fn add_slot(&mut self, name: &str, e: &Expr<'a>) -> Option<Instr> {
        let ExprKind::Binary(BinOp::Add, l, r) = &e.kind else { return None };
        let is_self = |x: &Expr<'a>| matches!(&x.kind, ExprKind::Ident(n) if *n == name);
        let other = if is_self(l) {
            r
        } else if is_self(r) {
            l
        } else {
            return None;
        };
        let dst = self.slot(name)?;
        let ExprKind::Ident(src) = &other.kind else { return None };
        let src = self.slot(src)?;
        if src == dst {
            return None;
        }
        Some(Instr::AddSlot { dst, src })
    }

    /// `x % a <cmp> b` where `x` is a slot and `a`, `b` are int literals, as one
    /// instruction. `to` is filled in by the caller. Anything else returns
    /// `None` and the general path runs.
    fn rem_cmp_jump(&mut self, cond: &Expr<'a>) -> Option<Instr> {
        let ExprKind::Binary(op, l, r) = &cond.kind else { return None };
        let cmp = match op {
            BinOp::Lt => Cmp::Lt,
            BinOp::Le => Cmp::Le,
            BinOp::Gt => Cmp::Gt,
            BinOp::Ge => Cmp::Ge,
            BinOp::Eq => Cmp::Eq,
            BinOp::Ne => Cmp::Ne,
            _ => return None,
        };
        let ExprKind::Binary(BinOp::Rem, m, d) = &l.kind else { return None };
        let ExprKind::Ident(n) = &m.kind else { return None };
        let ExprKind::Int(dv) = &d.kind else { return None };
        let ExprKind::Int(y) = &r.kind else { return None };
        let src = self.slot(n)?;
        let kmod = self.k(Value::Int(*dv));
        let kcmp = self.k(Value::Int(*y));
        Some(Instr::RemCmpJump { src, kmod, kcmp, cmp, to: 0 })
    }

    /// `ident <op> literal` as one fused instruction, when the ident is a slot
    /// and the literal is an int or a float. `to` is filled in by the caller.
    fn cmp_jump(&mut self, cond: &Expr<'a>, _start: u32) -> Option<Instr> {
        let ExprKind::Binary(op, l, r) = &cond.kind else { return None };
        let cmp = match op {
            BinOp::Lt => Cmp::Lt,
            BinOp::Le => Cmp::Le,
            BinOp::Gt => Cmp::Gt,
            BinOp::Ge => Cmp::Ge,
            BinOp::Eq => Cmp::Eq,
            BinOp::Ne => Cmp::Ne,
            _ => return None,
        };
        let ExprKind::Ident(n) = &l.kind else { return None };
        let v = match &r.kind {
            ExprKind::Int(i) => Value::Int(*i),
            ExprKind::Float(f) => Value::Float(*f),
            _ => return None,
        };
        let slot = self.slot(n)?;
        let k = self.k(v);
        Some(Instr::CmpJump { cmp, slot, k, to: 0 })
    }

    fn expr(&mut self, e: &'a Expr<'a>) -> C<()> {
        match &e.kind {
            ExprKind::Int(i) => {
                let k = self.k(Value::Int(*i));
                self.code.push(Instr::PushK(k));
            }
            ExprKind::Float(f) => {
                let k = self.k(Value::Float(*f));
                self.code.push(Instr::PushK(k));
            }
            ExprKind::Bool(b) => {
                let k = self.k(Value::Bool(*b));
                self.code.push(Instr::PushK(k));
            }
            ExprKind::Str(s) => {
                let k = self.k(Value::Str(s.clone()));
                self.code.push(Instr::PushK(k));
            }
            ExprKind::Ident(n) => {
                let idx = self.slot(n).ok_or(No)?;
                self.code.push(Instr::Load(idx));
            }
            ExprKind::Unary(op, inner) => {
                self.expr(inner)?;
                self.code.push(match op {
                    UnOp::Neg => Instr::Neg,
                    UnOp::Not => Instr::Not,
                });
            }
            ExprKind::Binary(BinOp::And, l, r) => {
                self.expr(l)?;
                let jf = self.code.len();
                self.code.push(Instr::JumpIfFalse(0));
                self.expr(r)?;
                let je = self.code.len();
                self.code.push(Instr::Jump(0));
                let short_false = self.code.len() as u32;
                let fk = self.k(Value::Bool(false));
                self.code.push(Instr::PushK(fk));
                let end = self.code.len() as u32;
                self.code[jf] = Instr::JumpIfFalse(short_false);
                self.code[je] = Instr::Jump(end);
            }
            ExprKind::Binary(BinOp::Or, l, r) => {
                self.expr(l)?;
                let jt = self.code.len();
                self.code.push(Instr::JumpIfTrue(0));
                self.expr(r)?;
                let je = self.code.len();
                self.code.push(Instr::Jump(0));
                let short_true = self.code.len() as u32;
                let tk = self.k(Value::Bool(true));
                self.code.push(Instr::PushK(tk));
                let end = self.code.len() as u32;
                self.code[jt] = Instr::JumpIfTrue(short_true);
                self.code[je] = Instr::Jump(end);
            }
            ExprKind::Binary(BinOp::Add, l, r) if matches!(l.kind, ExprKind::Str(_)) => {
                let ExprKind::Str(ls) = &l.kind else { return Err(No) };
                let k = self.k(Value::Str(ls.clone()));
                match &r.kind {
                    ExprKind::Call("str", args) if args.len() == 1 && BUILTINS.contains(&"str") => {
                        self.expr(&args[0])?;
                        self.code.push(Instr::AddKLStr(k));
                    }
                    _ => {
                        self.expr(r)?;
                        self.code.push(Instr::AddKL(k));
                    }
                }
            }
            ExprKind::Binary(op, l, r) => {
                self.expr(l)?;
                self.expr(r)?;
                self.code.push(match op {
                    BinOp::Add => Instr::Add,
                    BinOp::Sub => Instr::Sub,
                    BinOp::Mul => Instr::Mul,
                    BinOp::Div => Instr::Div,
                    BinOp::Rem => Instr::Rem,
                    BinOp::Eq => Instr::Eq,
                    BinOp::Ne => Instr::Ne,
                    BinOp::Lt => Instr::Lt,
                    BinOp::Le => Instr::Le,
                    BinOp::Gt => Instr::Gt,
                    BinOp::Ge => Instr::Ge,
                    BinOp::And | BinOp::Or => return Err(No),
                });
            }
            ExprKind::Call(name, args) => {
                // Only calls that the builtin dispatcher answers directly. A
                // user function, or a call the tree walker treats specially
                // (`html`, `push`/`put` in-place mutation), sends the block back
                // to the tree walker rather than risk a different meaning.
                if let (Some(want_list), Some(first)) = (in_place_kind(name), args.first()) {
                    // `push(xs, v)` with a variable first: the tree walker changes the
                    // variable's collection in place. A map call (`put`, `del`) takes
                    // that path only when the answer is stored straight back into the
                    // same slot, so the old map is unreachable afterwards. Only a slot
                    // of this block can be one; anything else goes back to the tree
                    // walker.
                    if let ExprKind::Ident(vn) = &first.kind {
                        let same_slot = self.set_target == Some(*vn);
                        if want_list || same_slot {
                            let slot = self.slot(vn).ok_or(No)?;
                            let target = self.set_target.take();
                            for a in &args[1..] {
                                self.expr(a)?;
                            }
                            self.set_target = target;
                            self.calls.push(name);
                            let call = (self.calls.len() - 1) as u32;
                            self.code.push(Instr::CallInPlace { call, argc: u8::try_from(args.len()).map_err(|_| No)?, slot });
                            return Ok(());
                        }
                    }
                }
                if !BUILTINS.contains(name) {
                    return Err(No);
                }
                for a in args {
                    self.expr(a)?;
                }
                self.calls.push(name);
                let idx = (self.calls.len() - 1) as u32;
                self.code.push(Instr::Call(idx, args.len() as u8));
            }
            ExprKind::List(_) | ExprKind::Map(_) if const_value(e).is_some() => {
                // A literal made only of literals is built once, when the block
                // is compiled; each evaluation clones the `Arc` (a collection is
                // copied on write, so sharing it is the same as copying it).
                let v = const_value(e).ok_or(No)?;
                let k = self.k(v);
                self.code.push(Instr::PushK(k));
            }
            ExprKind::List(items) => {
                for i in items {
                    self.expr(i)?;
                }
                self.code.push(Instr::MakeList(u32::try_from(items.len()).map_err(|_| No)?));
            }
            ExprKind::Map(pairs) => {
                let mut keys = Vec::with_capacity(pairs.len());
                for (k, v) in pairs {
                    // only literal keys: a computed key could be a non-string, and
                    // its error belongs to the tree walker
                    let ExprKind::Str(ks) = &k.kind else { return Err(No) };
                    keys.push(Key::from(ks.as_str()));
                    self.expr(v)?;
                }
                self.keysets.push(keys);
                self.code.push(Instr::MakeMap((self.keysets.len() - 1) as u32));
            }
            // Options, `?` and `None` stay with the tree walker.
            _ => return Err(No),
        }
        Ok(())
    }
}

/// The value of a literal that contains only literals, or `None`.
fn const_value(e: &Expr<'_>) -> Option<Value> {
    match &e.kind {
        ExprKind::Int(i) => Some(Value::Int(*i)),
        ExprKind::Float(f) => Some(Value::Float(*f)),
        ExprKind::Bool(b) => Some(Value::Bool(*b)),
        ExprKind::Str(s) => Some(Value::Str(s.clone())),
        ExprKind::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for i in items {
                out.push(const_value(i)?);
            }
            Some(Value::List(Arc::new(out)))
        }
        ExprKind::Map(pairs) => {
            let mut m = BTreeMap::new();
            for (k, v) in pairs {
                let ExprKind::Str(ks) = &k.kind else { return None };
                m.insert(Key::from(ks.as_str()), const_value(v)?);
            }
            Some(Value::Map(Arc::new(m)))
        }
        _ => None,
    }
}

/// Compile a block, or `None` when it is outside the subset.
pub fn compile<'a>(body: &'a [Stmt<'a>]) -> Option<Program<'a>> {
    compile_with(body, &[], false)
}

/// Compile a function body. The parameters are slots (read from the frame the
/// call set up), and a `return` may skip the write-back because the frame is
/// dropped.
pub fn compile_fn<'a>(params: &[&'a str], body: &'a [Stmt<'a>]) -> Option<Program<'a>> {
    compile_with(body, params, true)
}

fn compile_with<'a>(body: &'a [Stmt<'a>], params: &[&'a str], fn_body: bool) -> Option<Program<'a>> {
    let mut c = Compiler { code: Vec::new(), consts: Vec::new(), calls: Vec::new(), spans: Vec::new(), slots: params.to_vec(), keysets: Vec::new(), fn_body, set_target: None };
    c.block(body, true).ok()?;
    Some(Program { code: c.code, consts: c.consts, calls: c.calls, spans: c.spans, slots: c.slots, keysets: c.keysets })
}
