//! Functions as arguments, by specialization.
//!
//! A parameter typed `fn` takes the name of a function. There is no function
//! value at run time: for every distinct set of function names a caller passes,
//! this pass writes one ordinary copy of the callee with the names substituted,
//! and calls that copy. After it runs the program has no `fn` parameters, so the
//! checker, the tree walker, the VM, the C backend and Cranelift all see plain
//! code and agree by construction.
//!
//! What that buys: permissions stay static (the callee is a known function, and
//! the program-wide grant applies to it like to any other call), and each copy is
//! type-checked on its own, so `fn` needs no signature syntax.
//!
//! What it costs: a function name is not a value. It cannot be stored in a
//! list, returned, or bound with `let`; it is only an argument for a `fn`
//! parameter, directly or forwarded by another function's `fn` parameter.

use crate::ast::*;
use crate::diag::Diagnostic;
use std::collections::{HashMap, HashSet};

pub fn specialize<'a>(prog: &mut Program<'a>, diags: &mut Vec<Diagnostic>) {
    reject_stray_fn(prog, diags);
    let all = std::mem::take(&mut prog.functions);
    let (generic, plain): (Vec<_>, Vec<_>) = all.into_iter().partition(|f| f.params.iter().any(|p| p.1 == Type::Func));
    prog.functions = plain;
    if generic.is_empty() {
        return;
    }
    let mut callable: HashSet<&'a str> = HashSet::new();
    callable.extend(prog.functions.iter().map(|f| f.name));
    callable.extend(prog.natives.iter().map(|n| n.name));
    callable.extend(prog.intents.iter().map(|i| i.name));
    let mut sp = Spec {
        generics: generic.iter().map(|g| (g.name, g.clone())).collect(),
        callable,
        done: HashMap::new(),
        out: Vec::new(),
        diags: Vec::new(),
        bound: HashSet::new(),
    };
    let none = HashMap::new();
    for f in prog.functions.iter_mut() {
        sp.enter(&f.params, &f.body);
        sp.stmts(&mut f.body, &none);
    }
    sp.enter(&[], &prog.exec);
    sp.stmts(&mut prog.exec, &none);
    for b in prog.before.iter_mut() {
        sp.enter(&[], &b.body);
        sp.stmts(&mut b.body, &none);
    }
    for r in prog.routes.iter_mut() {
        sp.enter(&[], &r.body);
        sp.stmts(&mut r.body, &none);
    }
    for c in prog.commands.iter_mut() {
        sp.enter(&[], &c.body);
        sp.stmts(&mut c.body, &none);
    }
    for t in prog.html.iter_mut() {
        sp.enter(&[], &[]);
        sp.nodes(&mut t.nodes, &none);
    }
    for g in &generic {
        let used = sp.done.keys().any(|(n, _)| *n == g.name);
        if !used {
            sp.diags.push(
                Diagnostic::warn("W009", format!("`{}` takes a `fn` parameter and is never called, so its body is not checked", g.name), g.span.start, g.span.len)
                    .help("a function with a `fn` parameter is checked once per function it is called with"),
            );
        }
    }
    prog.functions.append(&mut sp.out);
    diags.append(&mut sp.diags);
}

/// `fn` is a parameter type and nothing else.
fn reject_stray_fn(prog: &Program<'_>, diags: &mut Vec<Diagnostic>) {
    let bad = |what: String, span: Span| {
        Diagnostic::new("E0343", format!("`fn` is only a parameter type, not {what}"), span.start, span.len)
            .help("a function name can be passed as an argument to a `fn` parameter, and nowhere else")
    };
    for f in &prog.functions {
        if f.ret == Type::Func {
            diags.push(bad(format!("the return type of `{}`", f.name), f.span));
        }
    }
    for s in &prog.states {
        if s.ty == Type::Func {
            diags.push(bad(format!("the type of state `{}`", s.name), s.span));
        }
    }
    for n in &prog.natives {
        if n.ret == Type::Func || n.params.contains(&Type::Func) {
            diags.push(bad(format!("part of the signature of native `{}`", n.name), n.span));
        }
    }
    for i in &prog.intents {
        if i.output == Type::Func || i.params.iter().any(|p| p.1 == Type::Func) {
            diags.push(bad(format!("part of the signature of ai:intent `{}`", i.name), i.span));
        }
    }
}

/// Every name a body binds: `let`, `par`, `if let`. A name bound in a function
/// cannot also stand for a function there, or a reader could not tell which a
/// bare `double` means.
fn bound_names<'a>(body: &[Stmt<'a>], out: &mut HashSet<&'a str>) {
    for s in body {
        match s {
            Stmt::Let { name, .. } => {
                out.insert(*name);
            }
            Stmt::If { then, els, .. } => {
                bound_names(then, out);
                bound_names(els, out);
            }
            Stmt::IfLet { name, then, els, .. } => {
                out.insert(*name);
                bound_names(then, out);
                bound_names(els, out);
            }
            Stmt::While { body, .. } => bound_names(body, out),
            Stmt::Par { var, acc, body, .. } => {
                out.insert(*var);
                out.insert(*acc);
                bound_names(body, out);
            }
            Stmt::Set { .. } | Stmt::Return { .. } | Stmt::Call { .. } | Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
}

struct Spec<'a> {
    generics: HashMap<&'a str, FunctionBlock<'a>>,
    callable: HashSet<&'a str>,
    done: HashMap<(&'a str, Vec<&'a str>), &'a str>,
    out: Vec<FunctionBlock<'a>>,
    diags: Vec<Diagnostic>,
    /// Names bound as variables or parameters in the body being rewritten.
    bound: HashSet<&'a str>,
}

type Env<'a> = HashMap<&'a str, &'a str>;

impl<'a> Spec<'a> {
    fn pieces(&mut self, ps: &mut [crate::html::Piece<'a>], env: &Env<'a>) {
        for p in ps.iter_mut() {
            if let crate::html::Piece::Hole { expr, .. } = p {
                self.expr(expr, env);
            }
        }
    }

    fn nodes(&mut self, ns: &mut [crate::html::Node<'a>], env: &Env<'a>) {
        for n in ns.iter_mut() {
            match n {
                crate::html::Node::Doctype => {}
                crate::html::Node::Text(ps) => self.pieces(ps, env),
                crate::html::Node::Element { attrs, children, .. } => {
                    for a in attrs.iter_mut() {
                        if let Some(v) = a.value.as_mut() {
                            self.pieces(v, env);
                        }
                    }
                    self.nodes(children, env);
                }
                crate::html::Node::If { cond, then, els } => {
                    self.expr(cond, env);
                    self.nodes(then, env);
                    self.nodes(els, env);
                }
                crate::html::Node::For { var, iter, body } => {
                    self.expr(iter, env);
                    // The loop variable is a name the body owns, so a
                    // specialization must not rewrite it as a parameter.
                    let var = *var;
                    let had = self.bound.insert(var);
                    self.nodes(body, env);
                    if !had {
                        self.bound.remove(var);
                    }
                }
            }
        }
    }

    fn enter(&mut self, params: &[(&'a str, Type)], body: &[Stmt<'a>]) {
        self.bound.clear();
        self.bound.extend(params.iter().map(|p| p.0));
        bound_names(body, &mut self.bound);
    }

    fn stmts(&mut self, body: &mut [Stmt<'a>], env: &Env<'a>) {
        for s in body.iter_mut() {
            self.stmt(s, env);
        }
    }

    fn stmt(&mut self, s: &mut Stmt<'a>, env: &Env<'a>) {
        let hit = match s {
            Stmt::Let { name, span, .. } | Stmt::Set { name, span, .. } | Stmt::IfLet { name, span, .. } => Some((*name, *span)),
            Stmt::Par { var, span, .. } => Some((*var, *span)),
            _ => None,
        };
        if let Some((n, span)) = hit {
            if env.contains_key(n) {
                self.diags.push(
                    Diagnostic::new("E0345", format!("`{n}` is a `fn` parameter, so it cannot be assigned or reused as a variable name"), span.start, span.len)
                        .help("pick another name for the variable"),
                );
            }
        }
        match s {
            Stmt::Let { expr, .. } | Stmt::Set { expr, .. } | Stmt::Call { expr, .. } => self.expr(expr, env),
            Stmt::Return { expr, .. } => {
                if let Some(e) = expr {
                    self.expr(e, env);
                }
            }
            Stmt::If { cond, then, els, .. } => {
                self.expr(cond, env);
                self.stmts(then, env);
                self.stmts(els, env);
            }
            Stmt::IfLet { expr, then, els, .. } => {
                self.expr(expr, env);
                self.stmts(then, env);
                self.stmts(els, env);
            }
            Stmt::While { cond, body, .. } => {
                self.expr(cond, env);
                self.stmts(body, env);
            }
            Stmt::Par { lo, hi, body, .. } => {
                self.expr(lo, env);
                self.expr(hi, env);
                self.stmts(body, env);
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }

    fn expr(&mut self, e: &mut Expr<'a>, env: &Env<'a>) {
        let span = e.span;
        match &mut e.kind {
            ExprKind::Ident(n) => {
                if let Some(c) = env.get(*n) {
                    *n = c;
                }
            }
            ExprKind::Hole(inner) => self.expr(inner, env),
            ExprKind::List(items) => {
                for i in items.iter_mut() {
                    self.expr(i, env);
                }
            }
            ExprKind::Map(pairs) => {
                for (k, v) in pairs.iter_mut() {
                    self.expr(k, env);
                    self.expr(v, env);
                }
            }
            ExprKind::Unary(_, x) | ExprKind::Try(x) => self.expr(x, env),
            ExprKind::Binary(_, l, r) => {
                self.expr(l, env);
                self.expr(r, env);
            }
            ExprKind::Call(name, args) => {
                if let Some(c) = env.get(*name) {
                    *name = c;
                }
                for a in args.iter_mut() {
                    self.expr(a, env);
                }
                let callee = *name;
                if self.generics.contains_key(callee) {
                    self.call_generic(name, args, span);
                }
            }
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) | ExprKind::Bool(_) | ExprKind::OptNone | ExprKind::Null => {}
        }
    }

    /// Rewrite `name(args)` to a call of the copy specialized for the function
    /// names in its `fn` positions.
    fn call_generic(&mut self, name: &mut &'a str, args: &mut Vec<Expr<'a>>, span: Span) {
        let Some(g) = self.generics.get(*name).cloned() else { return };
        if args.len() != g.params.len() {
            self.diags.push(
                Diagnostic::new("E0344", format!("`{}` takes {} arguments, this passes {}", g.name, g.params.len(), args.len()), span.start, span.len)
                    .help(format!("the parameters are ({})", g.params.iter().map(|p| format!("{}: {}", p.0, p.1.name())).collect::<Vec<_>>().join(", "))),
            );
            return;
        }
        let mut chosen: Vec<&'a str> = Vec::new();
        for (i, (pname, pty)) in g.params.iter().enumerate() {
            if *pty != Type::Func {
                continue;
            }
            let Some(arg) = args.get(i) else { return };
            match &arg.kind {
                ExprKind::Ident(n) if self.generics.contains_key(n) => {
                    self.diags.push(
                        Diagnostic::new("E0342", format!("`{n}` has a `fn` parameter itself, so it cannot be passed as one"), arg.span.start, arg.span.len)
                            .help("wrap it in a plain function that calls it with the function you mean"),
                    );
                    return;
                }
                ExprKind::Ident(n) if self.bound.contains(n) => {
                    self.diags.push(
                        Diagnostic::new("E0346", format!("`{n}` is both a variable here and the name of a function"), arg.span.start, arg.span.len)
                            .help("a variable cannot be passed as a function; rename the variable so the name means the function"),
                    );
                    return;
                }
                ExprKind::Ident(n) if self.callable.contains(n) || crate::check::builtin(n).is_some() => chosen.push(n),
                _ => {
                    self.diags.push(
                        Diagnostic::new("E0342", format!("the argument for `fn` parameter `{pname}` must be the name of a function"), arg.span.start, arg.span.len)
                            .help("write the function's name with no parentheses, for example `map_num(xs, double)`; a function is not a value you can compute, store or return"),
                    );
                    return;
                }
            }
        }
        let key = (g.name, chosen.clone());
        let spec_name: &'a str = match self.done.get(&key) {
            Some(n) => n,
            None => {
                let mut label = String::from(g.name);
                for c in &chosen {
                    label.push_str("__");
                    label.push_str(c);
                }
                let leaked: &'a str = Box::leak(label.into_boxed_str());
                self.done.insert(key, leaked);
                let mut env: Env<'a> = HashMap::new();
                let mut it = chosen.iter();
                for (pname, pty) in &g.params {
                    if *pty == Type::Func {
                        if let Some(c) = it.next() {
                            env.insert(*pname, *c);
                        }
                    }
                }
                let mut copy = g.clone();
                copy.name = leaked;
                copy.params.retain(|p| p.1 != Type::Func);
                copy.with = g.params.iter().filter(|p| p.1 == Type::Func).map(|p| p.0).zip(chosen.iter().copied()).collect();
                let mut body = std::mem::take(&mut copy.body);
                let saved = std::mem::take(&mut self.bound);
                self.enter(&copy.params, &body);
                self.stmts(&mut body, &env);
                self.bound = saved;
                copy.body = body;
                self.out.push(copy);
                leaked
            }
        };
        let mut idx = 0;
        args.retain(|_| {
            let keep = g.params.get(idx).map(|p| p.1 != Type::Func).unwrap_or(true);
            idx += 1;
            keep
        });
        *name = spec_name;
    }
}
