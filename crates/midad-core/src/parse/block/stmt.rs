//! Statement parsing: one trimmed line into a statement, plus the one-line
//! `if (cond) { body }` form.
use super::*;

impl<'x, 'a> BP<'x, 'a> {

    /// Split a block written on one line, `if (cond) { body }`. Returns the
    /// condition, the body, and whatever follows the closing brace (`else { … }`
    /// or `else if (…) { … }`), each with its offset. `None` when the line is not
    /// of that shape, so the caller falls through to the multi-line form.
    #[allow(clippy::type_complexity)]
    pub(super) fn inline_block(
        &self,
        t: &'a str,
        o: usize,
        kw: &str,
    ) -> Option<(&'a str, usize, &'a str, usize, &'a str, usize)> {
        let t = t.trim_end();
        let open = t.find('{')?;
        let close = matching_brace(t, open)?;
        let head_raw = &t[kw.len()..open];
        let head = head_raw.trim();
        let head_off = o + kw.len() + (head_raw.len() - head_raw.trim_start().len());
        let (cond, cond_off) = if let Some(r) = head.strip_prefix('(') {
            (r.strip_suffix(')')?.trim(), head_off + 1)
        } else {
            (head, head_off)
        };
        if cond.is_empty() {
            return None;
        }
        let body_raw = &t[open + 1..close];
        let body = body_raw.trim();
        if body.is_empty() {
            return None;
        }
        let body_off = o + open + 1 + (body_raw.len() - body_raw.trim_start().len());
        let rest_raw = &t[close + 1..];
        let rest = rest_raw.trim();
        let rest_off = o + close + 1 + (rest_raw.len() - rest_raw.trim_start().len());
        Some((cond, cond_off, body, body_off, rest, rest_off))
    }

    /// The `else` half of a one-line `if`: `else { … }` or `else if (…) { … }`.
    /// Anything else after the closing brace is reported rather than dropped.
    pub(super) fn inline_else(&mut self, rest: &'a str, roff: usize, o: usize, whole: &'a str) -> Vec<Stmt<'a>> {
        if rest.is_empty() {
            return Vec::new();
        }
        let Some(after) = rest.strip_prefix("else") else {
            self.diags.push(err("E0163", format!("unexpected text after `}}`: `{rest}`"), o, whole.len()));
            return Vec::new();
        };
        let trimmed = after.trim_start();
        let off = roff + "else".len() + (after.len() - trimmed.len());
        if trimmed.starts_with('{') {
            let Some(end) = matching_brace(trimmed, 0) else {
                self.diags.push(err("E0162", "`else` block is missing a closing `}`", off, 1));
                return Vec::new();
            };
            let body_raw = &trimmed[1..end];
            let body = body_raw.trim();
            let tail = trimmed[end + 1..].trim();
            if !tail.is_empty() {
                self.diags.push(err("E0163", format!("unexpected text after `}}`: `{tail}`"), o, whole.len()));
            }
            if body.is_empty() {
                return Vec::new();
            }
            let body_off = off + 1 + (body_raw.len() - body_raw.trim_start().len());
            return self.inline_body(body, body_off);
        }
        if trimmed.starts_with("if ") || trimmed.starts_with("if(") {
            return self.stmt(off, trimmed).into_iter().collect();
        }
        self.diags.push(err("E0163", format!("expected `else {{` or `else if`, found `{trimmed}`"), off, trimmed.len().max(1)));
        Vec::new()
    }

    /// Parse the statements of a one-line body, `i++; break;`.
    pub(super) fn inline_body(&mut self, body: &'a str, off: usize) -> Vec<Stmt<'a>> {
        let mut out = Vec::new();
        let b = body.as_bytes();
        let mut in_str = false;
        let mut start = 0usize;
        let mut i = 0usize;
        while i < b.len() {
            match b[i] {
                b'"' if !in_str => in_str = true,
                b'"' => in_str = false,
                b'\\' if in_str && i + 1 < b.len() => i += 1,
                b';' if !in_str => {
                    self.inline_push(&mut out, &body[start..=i], off + start);
                    start = i + 1;
                }
                _ => {}
            }
            i += 1;
        }
        self.inline_push(&mut out, &body[start..], off + start);
        out
    }

    pub(super) fn inline_push(&mut self, out: &mut Vec<Stmt<'a>>, raw: &'a str, off: usize) {
        let lead = raw.len() - raw.trim_start().len();
        let part = raw.trim();
        if part.is_empty() {
            return;
        }
        if let Some(s) = self.stmt(off + lead, part) {
            out.push(s);
        }
    }

    pub(super) fn stmt(&mut self, o: usize, t: &'a str) -> Option<Stmt<'a>> {
        let span = Span { start: o, len: t.len() };
        if let Some(body) = t.strip_prefix("if let ") {
            // `if let Some(name) = expr {`, `if let Ok(name) = ...`, `if let Err(name) = ...`
            let (pat, after_some) = if let Some(rest) = body.strip_prefix("Some(") {
                (IfLetPat::Some, rest)
            } else if let Some(rest) = body.strip_prefix("Ok(") {
                (IfLetPat::Ok, rest)
            } else if let Some(rest) = body.strip_prefix("Err(") {
                (IfLetPat::Err, rest)
            } else {
                self.diags.push(err("E0164", "`if let` supports the `Some(name)`, `Ok(name)` and `Err(name)` patterns", o, t.len()));
                return None;
            };
            let Some(close) = after_some.find(')') else {
                self.diags.push(err("E0164", "expected `)` after the binding name", o, t.len()));
                return None;
            };
            let name = after_some[..close].trim();
            if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                self.diags.push(err("E0164", format!("invalid binding name `{name}`"), o, t.len()));
                return None;
            }
            let rest = after_some[close + 1..].trim();
            let Some(expr_text) = rest.strip_prefix('=') else {
                self.diags.push(err("E0164", "expected `=` after the binding", o, t.len()));
                return None;
            };
            let expr_text = expr_text.trim().strip_suffix('{').map(str::trim_end).unwrap_or_else(|| expr_text.trim());
            let coff = o + t.len() - t.trim_start_matches('{').len().max(expr_text.len());
            let expr = match parse_expr(expr_text, coff) {
                Ok(e) => e,
                Err(d) => {
                    self.diags.push(d);
                    return None;
                }
            };
            let then = self.stmts();
            let mut els = Vec::new();
            if let Some(rest) = self.close("if", o) {
                if rest == "else {" {
                    els = self.stmts();
                    self.close("else", o);
                } else if !rest.is_empty() {
                    self.diags.push(err("E0163", format!("unexpected text after `}}`: `{rest}`"), o, t.len()));
                }
            }
            return Some(Stmt::IfLet { pat, name, expr, then, els, span });
        }
        if t.starts_with("if ") || t.starts_with("if(") || t == "if" {
            if let Some((ct, coff, bt, boff, rest, roff)) = self.inline_block(t, o, "if") {
                let cond = match parse_expr(ct, coff) {
                    Ok(c) => c,
                    Err(d) => {
                        self.diags.push(d);
                        return None;
                    }
                };
                let then = self.inline_body(bt, boff);
                let els = self.inline_else(rest, roff, o, t);
                return Some(Stmt::If { cond, then, els, span });
            }
            let (ct, coff) = self.cond_of(t, o, "if")?;
            let cond = match parse_expr(ct, coff) {
                Ok(c) => c,
                Err(d) => {
                    self.diags.push(d);
                    return None;
                }
            };
            let then = self.stmts();
            let mut els = Vec::new();
            if let Some(rest) = self.close("if", o) {
                if rest == "else {" {
                    els = self.stmts();
                    self.close("else", o);
                } else if let Some(ei) = rest.strip_prefix("else") {
                    let ei = ei.trim();
                    if ei.starts_with("if ") || ei.starts_with("if(") {
                        if let Some(s) = self.stmt(o, ei) {
                            els = vec![s];
                        }
                    } else if !rest.is_empty() {
                        self.diags.push(err("E0163", format!("unexpected text after `}}`: `{rest}`"), o, t.len()));
                    }
                } else if !rest.is_empty() {
                    self.diags.push(err("E0163", format!("unexpected text after `}}`: `{rest}`"), o, t.len()));
                }
            }
            return Some(Stmt::If { cond, then, els, span });
        }
        if t.starts_with("while ") || t.starts_with("while(") || t == "while" {
            if let Some((ct, coff, bt, boff, rest, _)) = self.inline_block(t, o, "while") {
                let cond = match parse_expr(ct, coff) {
                    Ok(c) => c,
                    Err(d) => {
                        self.diags.push(d);
                        return None;
                    }
                };
                let body = self.inline_body(bt, boff);
                if !rest.is_empty() {
                    self.diags.push(err("E0163", format!("unexpected text after `}}`: `{rest}`"), o, t.len()));
                }
                return Some(Stmt::While { cond, body, span });
            }
            let (ct, coff) = self.cond_of(t, o, "while")?;
            let cond = match parse_expr(ct, coff) {
                Ok(c) => c,
                Err(d) => {
                    self.diags.push(d);
                    return None;
                }
            };
            let body = self.stmts();
            self.close("while", o);
            return Some(Stmt::While { cond, body, span });
        }
        if t == "par" || t.starts_with("par ") {
            return self.par(t, o, span);
        }
        if t == "}" || t.starts_with("else") {
            self.diags.push(err("E0163", format!("unexpected `{t}` without an opening block"), o, t.len()));
            return None;
        }
        for kw in ["let ", "const "] {
            if t.strip_prefix(kw).is_some() {
                let mutable = kw == "let ";
                let (body, had) = self.semi(t);
                let r = &body[kw.len()..];
                let ro = o + kw.len();
                let st = self.let_like(r, ro, span, mutable, true);
                if st.is_some() && !had {
                    self.missing_semi(o, t);
                }
                return st;
            }
        }
        if let Some(r) = t.strip_prefix("return") {
            let r = r.trim();
            if r == ";" {
                return Some(Stmt::Return { expr: None, span });
            }
            if r.is_empty() {
                self.missing_semi(o, t);
                return Some(Stmt::Return { expr: None, span });
            }
            let (body, had) = self.semi(t);
            let after = &body["return".len()..];
            let expr_txt = after.trim();
            let eo = o + "return".len() + (after.len() - after.trim_start().len());
            return match parse_expr(expr_txt, eo) {
                Ok(e) => {
                    if !had {
                        self.missing_semi(o, t);
                    }
                    Some(Stmt::Return { expr: Some(e), span })
                }
                Err(d) => {
                    self.diags.push(d);
                    None
                }
            };
        }
        // `break;` and `continue;`
        for (word, mk) in [("break", 0usize), ("continue", 1usize)] {
            if let Some(rest) = t.strip_prefix(word) {
                let rest = rest.trim();
                if rest == ";" || rest.is_empty() {
                    if rest.is_empty() {
                        self.missing_semi(o, t);
                    }
                    return Some(if mk == 0 { Stmt::Break { span } } else { Stmt::Continue { span } });
                }
            }
        }
        // `i++;` and `i--;`: sugar for `i = i + 1`, for the same reason as
        // compound assignment, and resolved in the same place so every path
        // sees one statement. The postfix form is a statement here, not an
        // expression: `y = i++` stays an error.
        {
            let (body, had) = self.semi(t);
            let body = body.trim();
            for (suffix, op) in [("++", BinOp::Add), ("--", BinOp::Sub)] {
                if let Some(name) = body.strip_suffix(suffix).map(str::trim) {
                    if is_ident(name) {
                        let lhs = Expr { kind: ExprKind::Ident(name), span: Span { start: o, len: name.len() } };
                        let one = Expr { kind: ExprKind::Int(1), span };
                        let expr = Expr { kind: ExprKind::Binary(op, Box::new(lhs), Box::new(one)), span };
                        if !had {
                            self.missing_semi(o, t);
                        }
                        return Some(Stmt::Set { name, expr, span });
                    }
                }
            }
        }
        // assignment: `name = expr;` (name is a plain identifier)
        if let Some(set) = self.assignment(o, t, span) {
            return Some(set);
        }
        // call statement
        let (body, had) = self.semi(t);
        let lead = body.len() - body.trim_start().len();
        match parse_expr(body.trim(), o + lead) {
            Ok(e) if matches!(e.kind, ExprKind::Call(..)) => {
                if !had {
                    self.missing_semi(o, t);
                }
                Some(Stmt::Call { expr: e, span })
            }
            Ok(_) => {
                self.diags.push(err("E0164", "unknown statement; expected let, const, return, if, while, an assignment or a call", o, t.len()));
                None
            }
            Err(d) => {
                self.diags.push(d);
                None
            }
        }
    }

    /// Strip the statement-terminating `;`. Returns (body, had_semi); the
    /// caller reports E0165 only when the statement itself parsed.
    /// `par NAME in START..END with ACCUMULATOR {`
    pub(super) fn par(&mut self, t: &'a str, o: usize, span: Span) -> Option<Stmt<'a>> {
        let rest = t[3..].trim_start();
        let rest_off = o + 3 + (t[3..].len() - t[3..].trim_start().len());
        let Some((var, after)) = rest.split_once(" in ") else {
            self.diags.push(err(
                "E0170",
                "`par` needs a loop variable and a range: `par i in 0..n with total {`",
                o,
                t.len(),
            ));
            return None;
        };
        let var = var.trim();
        if !is_ident(var) {
            self.diags.push(err("E0170", format!("invalid loop variable `{var}` in `par`"), rest_off, var.len().max(1)));
            return None;
        }
        let header = after.trim();
        let Some(header) = header.strip_suffix('{').map(str::trim_end) else {
            self.diags.push(err("E0161", "`par` needs an opening brace at the end of the line", o, t.len()));
            return None;
        };
        let (range, acc) = match header.split_once(" with ") {
            Some((r, a)) => (r.trim(), Some(a.trim())),
            None => (header.trim(), None),
        };
        let Some(acc) = acc else {
            self.diags.push(
                err("E0171", "`par` needs an accumulator: `par i in 0..n with total {`", o, t.len())
                    .help("iterations must be independent, so the only value they share is one they add to"),
            );
            return None;
        };
        if !is_ident(acc) {
            self.diags.push(err("E0171", format!("invalid accumulator name `{acc}` in `par`"), o, t.len()));
            return None;
        }
        let Some((lo_txt, hi_txt)) = range.split_once("..") else {
            self.diags.push(err("E0172", "`par` needs a range written `START..END`", o, t.len()).help("the end is exclusive: `par i in 0..n` runs n times"));
            return None;
        };
        let ro = o + t.find(range).unwrap_or(0);
        let lo = match parse_expr(lo_txt.trim(), ro) {
            Ok(e) => e,
            Err(d) => {
                self.diags.push(d);
                return None;
            }
        };
        let hi = match parse_expr(hi_txt.trim(), ro + lo_txt.len() + 2) {
            Ok(e) => e,
            Err(d) => {
                self.diags.push(d);
                return None;
            }
        };
        let body = self.stmts();
        self.close("par", o);
        Some(Stmt::Par { var, lo, hi, acc, body, span })
    }

    pub(super) fn semi(&self, t: &'a str) -> (&'a str, bool) {
        match t.strip_suffix(';') {
            Some(b) => (b, true),
            None => (t, false),
        }
    }

    pub(super) fn missing_semi(&mut self, o: usize, t: &str) {
        self.diags.push(err("E0165", "expected `;` at the end of the statement", o + t.len(), 1).help("terminate let/const/assignment/return/call statements with `;`"));
    }

    /// `name[: type] = expr` — used for let/const (declares) and plain
    /// assignment (declares == false).
    pub(super) fn let_like(&mut self, r: &'a str, ro: usize, span: Span, mutable: bool, declares: bool) -> Option<Stmt<'a>> {
        let eq = r.find('=')?;
        let left = r[..eq].trim();
        let expr_txt = r[eq + 1..].trim();
        let eo = ro + eq + 1 + (r[eq + 1..].len() - r[eq + 1..].trim_start().len());
        // left side: `name` or `name: type`
        let (name, ann) = match left.split_once(':') {
            Some((n, ty)) => (n.trim(), Some(ty.trim())),
            None => (left, None),
        };
        if !is_ident(name) {
            self.diags.push(err("E0160", format!("invalid variable name `{name}`"), ro, name.len().max(1)));
            return None;
        }
        let mut ann_ty: Option<crate::ast::Type> = None;
        if let Some(ty) = ann {
            if declares {
                // The annotation travels with the declaration: the checker reads
                // it, and a collection's element type comes from it.
                let ann_off = ro + r[..eq].find(':').unwrap_or(0) + 1 + (ty.len() - ty.trim_start().len());
                ann_ty = parse_ty(ty, ann_off, self.diags);
            } else {
                self.diags.push(err("E0160", "type annotations are only allowed on `let`/`const` declarations", ro, left.len().max(1)));
                return None;
            }
        }
        match parse_expr(expr_txt, eo) {
            Ok(expr) => Some(if declares { Stmt::Let { name, expr, mutable, span, ty: ann_ty } } else { Stmt::Set { name, expr, span } }),
            Err(d) => {
                self.diags.push(d);
                if declares {
                    self.failed.push(name);
                }
                None
            }
        }
    }

    pub(super) fn assignment(&mut self, o: usize, t: &'a str, span: Span) -> Option<Stmt<'a>> {
        // `ident = ...` where `=` is not `==`, `<=`, `>=`, `!=`
        let b = t.as_bytes();
        let mut i = 0;
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
            i += 1;
        }
        // a line that is all identifier characters has no `=` to find
        if i == 0 || i >= b.len() {
            return None;
        }
        if !b[i].is_ascii_whitespace() && b[i] != b'=' {
            return None;
        }
        let rest = &t[i..];
        let after = rest.trim_start();
        // `x += e` and friends: sugar for `x = x + e`, resolved in the parser so
        // the tree walker, the VM and both native backends never see it and
        // cannot disagree about it.
        let mut compound = None;
        for (txt, op) in [("+=", BinOp::Add), ("-=", BinOp::Sub), ("*=", BinOp::Mul), ("/=", BinOp::Div)] {
            if after.starts_with(txt) {
                compound = Some((op, txt.len()));
                break;
            }
        }
        if compound.is_none() && (!after.starts_with('=') || after.starts_with("==")) {
            return None;
        }
        // keyword guard: `let`/`const`/`return` handled earlier
        let name = &t[..i];
        if matches!(name, "if" | "while" | "else" | "function") {
            return None;
        }
        if let Some((op, skip)) = compound {
            let (body, had) = self.semi(t);
            let after_body = body[i..].trim_start();
            let rhs = &after_body[skip..];
            let rhs_txt = rhs.trim();
            let rhs_off = o + (body.len() - after_body.len()) + skip + (rhs.len() - rhs.trim_start().len());
            let expr = match parse_expr(rhs_txt, rhs_off) {
                Ok(r) => Expr {
                    kind: ExprKind::Binary(op, Box::new(Expr { kind: ExprKind::Ident(name), span: Span { start: o, len: i } }), Box::new(r)),
                    span,
                },
                Err(d) => {
                    self.diags.push(d);
                    return None;
                }
            };
            if !had {
                self.missing_semi(o, t);
            }
            return Some(Stmt::Set { name, expr, span });
        }
        let (body, had) = self.semi(t);
        let st = self.let_like(body, o, span, false, false);
        if st.is_some() && !had {
            self.missing_semi(o, t);
        }
        let _ = name;
        st
    }
}
