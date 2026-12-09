//! Expression typing and lowering: `ty`, `coerce`, `expr` and the call path.
use super::*;
use super::analyze::*;

impl<'a> Emitter<'a> {
    pub(super) fn ty(&self, e: &Expr<'a>) -> Result<Cty, NativeError> {
        match &e.kind {
            ExprKind::Int(_) => Ok(Cty::Int),
            ExprKind::Float(_) => Ok(Cty::Float),
            ExprKind::Bool(_) => Ok(Cty::Bool),
            ExprKind::Str(_) => Ok(Cty::Str),
            // A hole stringifies the inner value, so its type is a string; the
            // checker has already refused one over an option or a result.
            ExprKind::Hole(inner) => {
                self.ty(inner)?;
                Ok(Cty::Str)
            }
            ExprKind::Ident(n) => self
                .vars
                .get(n)
                .or_else(|| self.states.get(n))
                .copied()
                .ok_or_else(|| {
                    refuse(&format!(
                        "variable `{n}` (it is not a local or a `state` variable, and `ai` blocks are not covered)"
                    ))
                }),
            ExprKind::Unary(UnOp::Not, _) => Ok(Cty::Bool),
            ExprKind::Unary(UnOp::Neg, inner) => self.ty(inner),
            ExprKind::Binary(op, l, r) => match op {
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::And | BinOp::Or => Ok(Cty::Bool),
                BinOp::Div => Ok(Cty::Float),
                // A dynamic value (an element read with `at`, a `get`, an
                // option binding) takes the type of the other side, and two
                // dynamic values are numbers. This has to say what the
                // lowering actually emits: reporting the left operand's
                // `MxVal` declared a boxed slot for an expression the lowering
                // had already made a `MxStr *`, so the generated C did not
                // compile (issue #132).
                _ => {
                    let lt = self.ty(l)?;
                    let rt = self.ty(r)?;
                    Ok(if lt != Cty::Val {
                        lt
                    } else if rt != Cty::Val {
                        rt
                    } else {
                        Cty::Int
                    })
                }
            },
            ExprKind::List(_) => Ok(Cty::List),
            ExprKind::Map(_) => Ok(Cty::Map),
            ExprKind::OptNone => Ok(Cty::Val),
            ExprKind::Null => Ok(Cty::Val),
            ExprKind::Try(_) => Err(refuse("the `?` operator")),
            ExprKind::Call(name, args) => {
                if let Some(t) = self.builtin_ty(name, args)? {
                    return Ok(t);
                }
                if self.intents.iter().any(|i| i.name == *name) {
                    // an intent returns its declared output type; native lowers
                    // it to the fallback, which the checker already tied to it
                    return Ok(Cty::Str);
                }
                if let Some(n) = self.natives.iter().find(|n| n.name == *name) {
                    return ty_of_ast(n.ret.clone())
                        .ok_or_else(|| refuse(&format!("calling void extern `{name}` in an expression")));
                }
                match self.funcs.get(name) {
                    Some((_, Some(r))) => Ok(*r),
                    Some((_, None)) => Err(refuse(&format!("calling void function `{name}` in an expression"))),
                    None => Err(refuse(&format!("builtin `{name}`"))),
                }
            }
        }
    }

    /// Convert an expression of type `from` into one of type `to`, where the
    /// conversion is one the runtime can make without losing information we
    /// rely on. Dynamic values (options, results, `at`, `get`) coerce to the
    /// static type their use demands.
    pub(super) fn coerce(&self, from: Cty, to: Cty, code: String) -> Result<String, NativeError> {
        if from == to {
            return Ok(code);
        }
        Ok(match (from, to) {
            (Cty::Val, Cty::Int) | (Cty::Val, Cty::Bool) => format!("mx_as_long({code})"),
            (Cty::Val, Cty::Float) => format!("mx_as_double({code})"),
            (Cty::Val, Cty::Str) => format!("mx_to_str({code})"),
            (Cty::Val, Cty::List) => format!("mx_as_list({code})"),
            (Cty::Val, Cty::Map) => format!("mx_as_map({code})"),
            (Cty::Int, Cty::Val) | (Cty::Bool, Cty::Val) => format!("mx_int({code})"),
            (Cty::Float, Cty::Val) => format!("mx_float({code})"),
            (Cty::Str, Cty::Val) => format!("mx_str({code})"),
            (Cty::List, Cty::Val) => format!("mx_list_val({code})"),
            (Cty::Map, Cty::Val) => format!("mx_map_val({code})"),
            (Cty::Int, Cty::Float) | (Cty::Bool, Cty::Float) => format!("((double)({code}))"),
            (Cty::Float, Cty::Int) | (Cty::Float, Cty::Bool) => format!("((long)({code}))"),
            (Cty::Int, Cty::Str) | (Cty::Bool, Cty::Str) => format!("mx_of_long({code})"),
            (Cty::Float, Cty::Str) => format!("mx_of_double({code})"),
            _ => return Err(refuse(&format!("converting {} to {}", from.c(), to.c()))),
        })
    }

    pub(super) fn expr(&mut self, e: &Expr<'a>) -> Result<String, NativeError> {
        if let Some(name) = self.bound.get(&(e as *const Expr as usize)) {
            return Ok(name.clone());
        }
        Ok(match &e.kind {
            ExprKind::Int(i) => format!("{i}L"),
            ExprKind::Float(f) => format!("{f:?}"),
            ExprKind::Bool(b) => (if *b { "1L" } else { "0L" }).to_string(),
            ExprKind::Str(text) => match self.lits.get(&text.to_string()) {
                Some(i) => format!("(&mx_lit_{i})"),
                None => return Err(NativeError::Backend("string literal missing from the table".into())),
            },
            ExprKind::Hole(inner) => {
                let v = self.expr(inner)?;
                match self.ty(inner)? {
                    Cty::Str => v,
                    Cty::Int => format!("mx_of_long({v})"),
                    Cty::Float => format!("mx_of_double({v})"),
                    Cty::Bool => format!("mx_of_bool({v})"),
                    _ => return Err(refuse("a hole over this type")),
                }
            }
            ExprKind::Ident(n) => {
                if self.vars.contains_key(n) {
                    n.to_string()
                } else if let Some(st) = self.states.get(n) {
                    st.hold(&format!("st_{n}"))
                } else {
                    return Err(refuse(&format!("variable `{n}`")));
                }
            }
            ExprKind::OptNone => "mx_none()".to_string(),
            ExprKind::Null => "mx_null()".to_string(),
            ExprKind::Unary(UnOp::Neg, inner) => {
                let v = self.expr(inner)?;
                if self.checks && self.ty(inner)? == Cty::Int {
                    format!("mx_chk_sub(0, {v})")
                } else {
                    format!("(-{v})")
                }
            }
            ExprKind::Unary(UnOp::Not, inner) => format!("(!{})", self.expr(inner)?),
            ExprKind::List(items) => {
                if items.is_empty() {
                    "mx_list_new()".to_string()
                } else {
                    let mut vals = Vec::new();
                    for it in items {
                        let t = self.ty(it)?;
                        let v = self.expr(it)?;
                        vals.push(to_val(t, &v));
                    }
                    format!("mx_list_lit({}, (MxVal[]){{{}}})", vals.len(), vals.join(", "))
                }
            }
            ExprKind::Map(entries) => {
                if entries.is_empty() {
                    "mx_map_new()".to_string()
                } else {
                    let mut ks = Vec::new();
                    let mut vs = Vec::new();
                    let mut lits: Vec<&str> = Vec::new();
                    let mut all_lit = true;
                    for (k, v) in entries {
                        if self.ty(k)? != Cty::Str {
                            return Err(refuse("a map key that is not a string"));
                        }
                        ks.push(self.expr(k)?);
                        let vt = self.ty(v)?;
                        let vc = self.expr(v)?;
                        vs.push(to_val(vt, &vc));
                        match &k.kind {
                            ExprKind::Str(text) => {
                                if all_lit {
                                    lits.push(text.as_str());
                                }
                            }
                            // a key that is not a literal is hashed at run time
                            _ => all_lit = false,
                        }
                    }
                    let slots = if all_lit && lits.len() == entries.len() {
                        map_slots(&lits)
                    } else {
                        None
                    };
                    match slots {
                        Some((slots, cap)) => format!(
                            "mx_map_tmpl({}, (long[]){{{}}}, (MxStr *[]){{{}}}, (MxVal[]){{{}}}, {})",
                            ks.len(),
                            slots
                                .iter()
                                .map(|s| s.to_string())
                                .collect::<Vec<_>>()
                                .join(", "),
                            ks.join(", "),
                            vs.join(", "),
                            cap
                        ),
                        None => format!(
                            "mx_map_lit({}, (MxStr *[]){{{}}}, (MxVal[]){{{}}})",
                            ks.len(),
                            ks.join(", "),
                            vs.join(", ")
                        ),
                    }
                }
            }
            ExprKind::Binary(op, l, r) => {
                let mut lt = self.ty(l)?;
                let rt = self.ty(r)?;
                // `s + str(x)` formats `x` straight into the result instead of
                // building `str(x)` first. Only when the left side has no side
                // effects: then the two operands can be evaluated in either
                // order, which is what passing them as two C arguments means.
                if matches!(op, BinOp::Add) && lt == Cty::Str && !has_side_effects(l) {
                    if let ExprKind::Call(name, args) = &r.kind {
                        if **name == *"str" && args.len() == 1 {
                            let at = self.ty(&args[0])?;
                            let a = self.expr(l)?;
                            let av = self.expr(&args[0])?;
                            return Ok(format!("mx_concat_of({a}, {})", to_val(at, &av)));
                        }
                    }
                }
                // Left to right, the way the interpreter evaluates. `&&` and
                // `||` are already sequenced in C, and pinning them would
                // evaluate the right side when the left one decides the answer.
                let ordered = !matches!(op, BinOp::And | BinOp::Or)
                    && (has_side_effects(l) || has_side_effects(r));
                let mut head = String::new();
                let (mut a, mut b) = if ordered {
                    let a = self.pin(l, &mut head)?;
                    let b = self.pin(r, &mut head)?;
                    (a, b)
                } else {
                    (self.expr(l)?, self.expr(r)?)
                };
                // a dynamic value (from `at`, `get`, an option binding) takes
                // the type of the other side; two dynamic values are numbers
                if lt == Cty::Val || rt == Cty::Val {
                    let want = if lt != Cty::Val {
                        lt
                    } else if rt != Cty::Val {
                        rt
                    } else {
                        Cty::Int
                    };
                    a = self.coerce(lt, want, a)?;
                    b = self.coerce(rt, want, b)?;
                    lt = want;
                }
                let out = match op {
                    BinOp::Add if lt == Cty::Str => format!("mx_concat({a}, {b})"),
                    BinOp::Eq if lt == Cty::Str => format!("(mx_streq({a}, {b}))"),
                    BinOp::Ne if lt == Cty::Str => format!("(!mx_streq({a}, {b}))"),
                    BinOp::Lt if lt == Cty::Str => format!("(mx_strcmp({a}, {b}) < 0)"),
                    BinOp::Le if lt == Cty::Str => format!("(mx_strcmp({a}, {b}) <= 0)"),
                    BinOp::Gt if lt == Cty::Str => format!("(mx_strcmp({a}, {b}) > 0)"),
                    BinOp::Ge if lt == Cty::Str => format!("(mx_strcmp({a}, {b}) >= 0)"),
                    BinOp::Add if self.checks && lt != Cty::Float => format!("mx_chk_add({a}, {b})"),
                    BinOp::Sub if self.checks && lt != Cty::Float => format!("mx_chk_sub({a}, {b})"),
                    BinOp::Mul if self.checks && lt != Cty::Float => format!("mx_chk_mul({a}, {b})"),
                    BinOp::Div if lt != Cty::Float => format!("mx_div({a}, {b})"),
                    BinOp::Rem if self.checks && lt != Cty::Float => format!("mx_chk_rem({a}, {b})"),
                    BinOp::Add => format!("({a} + {b})"),
                    BinOp::Sub => format!("({a} - {b})"),
                    BinOp::Mul => format!("({a} * {b})"),
                    BinOp::Div => format!("({a} / {b})"),
                    BinOp::Rem => format!("({a} % {b})"),
                    BinOp::Eq => format!("({a} == {b})"),
                    BinOp::Ne => format!("({a} != {b})"),
                    BinOp::Lt => format!("({a} < {b})"),
                    BinOp::Le => format!("({a} <= {b})"),
                    BinOp::Gt => format!("({a} > {b})"),
                    BinOp::Ge => format!("({a} >= {b})"),
                    BinOp::And => format!("({a} && {b})"),
                    BinOp::Or => format!("({a} || {b})"),
                };
                if !ordered {
                    return Ok(out);
                }
                self.unpin(l);
                self.unpin(r);
                format!("({{ {head}{out}; }})")
            }
            ExprKind::Call(name, args) => {
                // Arguments are evaluated left to right, the way the
                // interpreter does; C leaves the order to the compiler, and gcc
                // goes right to left. A statement expression is the one place
                // in C where the written order is the order that runs.
                let ordered = args.len() > 1 && args.iter().any(has_side_effects);
                let mut head = String::new();
                if ordered {
                    for a in args.iter() {
                        self.pin(a, &mut head)?;
                    }
                }
                let out = self.call_expr(name, args)?;
                if !ordered {
                    return Ok(out);
                }
                for a in args.iter() {
                    self.unpin(a);
                }
                format!("({{ {head}{out}; }})")
            }
            ExprKind::Try(_) => return Err(refuse("the `?` operator")),
        })
    }

    /// A call's own expression. Its arguments are already pinned by `expr` when
    /// the call needed its argument order fixed.
    pub(super) fn call_expr(&mut self, name: &&'a str, args: &[Expr<'a>]) -> Result<String, NativeError> {
        if *name == "print" {
            if args.len() != 1 {
                return Err(refuse("print with more than one argument"));
            }
            let t = self.ty(&args[0])?;
            let v = self.expr(&args[0])?;
            return Ok(match t {
                Cty::Int => format!("printf(\"%ld\\n\", {v})"),
                Cty::Bool => format!("printf(\"%s\\n\", {v} ? \"true\" : \"false\")"),
                Cty::Float => format!("printf(\"%s\\n\", mx_fmt_f64({v}))"),
                Cty::Str => format!("(mx_print_str({v}), putchar('\\n'))"),
                Cty::Val => format!("(mx_print_val({v}), putchar('\\n'))"),
                // A list or a map has no printer here, and `mx_print_val` takes a
                // value, not a pointer: emitting it on one produced C that did
                // not compile, so the build failed inside the C compiler instead
                // of saying the shape is outside the subset. Refuse by name, with
                // the words the Cranelift path uses for the same gap.
                Cty::List | Cty::Map => {
                    return Err(NativeError::Unsupported(
                        "print of this type is not in the native subset yet".into(),
                    ))
                }
            });
        }
        if let Some(t) = self.builtin_ty(name, args)? {
            return self.builtin_expr(name, args, t);
        }
        if let Some(intent) = self.intents.iter().find(|i| i.name == *name) {
            return match &intent.fallback {
                Some(fb) => {
                    let t = self.ty(fb)?;
                    let v = self.expr(fb)?;
                    Ok(self.coerce(t, Cty::Str, v)?)
                }
                None => Err(refuse(&format!(
                    "`ai:intent {name}`: a native build has no model, and the intent has no fallback to use instead"
                ))),
            };
        }
        if let Some(n) = self.natives.iter().find(|n| n.name == *name) {
            if n.params.len() != args.len() {
                return Err(refuse(&format!("arity mismatch calling `{name}`")));
            }
            let mut vals = Vec::new();
            for (i, a) in args.iter().enumerate() {
                let at = self.ty(a)?;
                let code = self.expr(a)?;
                let want = ty_of_ast(n.params[i].clone()).ok_or_else(|| {
                    refuse(&format!("argument {} of `{name}` has a type this backend cannot pass", i + 1))
                })?;
                vals.push(
                    self.coerce(at, want, code)
                        .map_err(|_| refuse(&format!("argument {} of `{name}` has the wrong type", i + 1)))?,
                );
            }
            return Ok(format!("{}({})", n.symbol, vals.join(", ")));
        }
        let (params, _) = self
            .funcs
            .get(name)
            .ok_or_else(|| refuse(&format!("builtin `{name}`")))?
            .clone();
        if params.len() != args.len() {
            return Err(refuse(&format!("arity mismatch calling `{name}`")));
        }
        let mut vals = Vec::new();
        for (i, a) in args.iter().enumerate() {
            let at = self.ty(a)?;
            let code = self.expr(a)?;
            vals.push(self.coerce(at, params[i], code).map_err(|_| {
                refuse(&format!("argument {} of `{name}` has the wrong type", i + 1))
            })?);
        }
        Ok(format!("{}({})", c_fn_name(name), vals.join(", ")))
    }

    /// Pin `e` into a local inside the statement expression being built, and
    /// answer the local's name. The statements land in `head` in the order they
    /// were written, which is the order the interpreter evaluates them in.
    pub(super) fn pin(&mut self, e: &Expr<'a>, head: &mut String) -> Result<String, NativeError> {
        let t = self.ty(e)?;
        let code = self.expr(e)?;
        let name = format!("mx_o{}", self.ord);
        self.ord += 1;
        head.push_str(&format!("{} {name} = {code}; ", t.c()));
        self.bound.insert(e as *const Expr as usize, name.clone());
        Ok(name)
    }

    /// Drop a pin once the expression that used it is built.
    pub(super) fn unpin(&mut self, e: &Expr<'a>) {
        self.bound.remove(&(e as *const Expr as usize));
    }
}

/// The slots a map literal's keys occupy, worked out the way the runtime's
/// `mx_put` does it: FNV-1a over the key's bytes, then linear probing from
/// there. `None` when the map has to go through the run-time put loop anyway:
/// a key that is not a literal, a repeated key (the put loop would overwrite
/// the earlier one, a template would place both), or more entries than the 16
/// slots `mx_map_new` starts with can hold before `mx_put` would grow it.
fn map_slots(keys: &[&str]) -> Option<(Vec<usize>, usize)> {
    // A literal knows its size, so it gets the smallest table that holds it
    // without growing while it is built: eight slots up to five entries,
    // sixteen up to eleven (where `mx_put` would have grown a 16-slot map).
    // What that saves is the allocation and the zeroing of the slots the
    // literal does not use: measured, a one-key map gained as much as a
    // four-key one, so it is not where the entries land.
    if keys.is_empty() {
        return None;
    }
    let cap = if keys.len() <= 5 {
        8
    } else if keys.len() <= 11 {
        16
    } else {
        return None;
    };
    let cap_mask = cap - 1;
    let mut uniq = HashSet::new();
    for k in keys {
        if !uniq.insert(*k) {
            return None;
        }
    }
    let mut taken = [false; 16];
    let mut out = Vec::with_capacity(keys.len());
    for k in keys {
        let mut h: u64 = 1469598103934665603;
        for b in k.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(1099511628211);
        }
        let mut i = (h as usize) & cap_mask;
        while taken[i] {
            i = (i + 1) & cap_mask;
        }
        taken[i] = true;
        out.push(i);
    }
    Some((out, cap))
}
