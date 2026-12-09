//! The block parser: walks the trimmed lines of one fenced block into statements,
//! functions and type declarations.
use super::*;

mod decl;
mod stmt;

/// The deepest nesting of `if`/`while`/`for` blocks accepted. Statement parsing
/// recurses once per level, so unbounded input overflowed the stack.
const MAX_BLOCK_DEPTH: usize = 64;

thread_local! {
    static BLOCK_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Block parser: walks the trimmed lines of one fenced block. One statement
/// per line; `{` opens a nested statement list, a line starting with `}`
/// closes it.
pub(super) struct BP<'x, 'a> {
    pub(super) lines: &'x [Line<'a>],
    /// The whole source, so a statement written across lines can be taken as one
    /// slice of it: the physical lines are contiguous in the file.
    pub(super) src: &'a str,
    pub(super) cur: usize,
    pub(super) diags: &'x mut Vec<Diagnostic>,
    /// Counts `for` loops so each one gets its own hidden index variable.
    pub(super) failed: &'x mut Vec<&'a str>,
}

impl<'x, 'a> BP<'x, 'a> {
    pub(super) fn peek(&self) -> Option<&'a str> {
        self.lines.get(self.cur).map(|(_, l)| strip_comment(l))
    }

    /// The current statement, joined with the lines that continue it while a
    /// bracket is still open: `let xs = [` on one line and `];` on another is
    /// one statement, and the slice spans the newlines between them, so every
    /// offset in a diagnostic still points into the real file.
    ///
    /// A line that closes a block is returned without being consumed, because
    /// the caller decides what a leading `}` means.
    pub(super) fn logical(&mut self) -> Option<(usize, &'a str)> {
        let (o, l) = *self.lines.get(self.cur)?;
        let t = strip_comment(l);
        if t.starts_with('}') {
            return Some((o, t));
        }
        self.cur += 1;
        if t.is_empty() || block_opener(t) || open_string(t) {
            return Some((o, t));
        }
        let mut d = bracket_delta(t);
        if d <= 0 {
            return Some((o, t));
        }
        let mut end = o + l.len();
        while d > 0 {
            let Some(&(o2, l2)) = self.lines.get(self.cur) else {
                break;
            };
            self.cur += 1;
            end = o2 + l2.len();
            d += bracket_delta(l2);
            if open_string(l2) {
                break;
            }
        }
        let joined = &self.src[o..end];
        if d > 0 {
            match unclosed_bracket(joined) {
                Some((idx, open, close)) => {
                    self.diags.push(
                        err("E0101", format!("`{open}` is never closed"), o + idx, 1)
                            .help(format!("add `{close}` where this `{open}` ends")),
                    );
                }
                None => self.diags.push(err("E0101", "a bracket is never closed", o, l.len())),
            }
            return None;
        }
        Some((o, joined))
    }

    /// Parse statements until a line starting with `}` (not consumed) or EOF.
    pub(super) fn stmts(&mut self) -> Vec<Stmt<'a>> {
        let depth = BLOCK_DEPTH.with(|d| {
            d.set(d.get() + 1);
            d.get()
        });
        let out = if depth > MAX_BLOCK_DEPTH {
            let (o, l) = self.lines.get(self.cur).copied().unwrap_or((0, ""));
            self.diags.push(
                err("E0102", "blocks are nested too deeply", o, l.len().max(1))
                    .help("move the inner part into its own function"),
            );
            self.cur = self.lines.len();
            Vec::new()
        } else {
            self.stmts_at_depth()
        };
        BLOCK_DEPTH.with(|d| d.set(d.get() - 1));
        out
    }

    fn stmts_at_depth(&mut self) -> Vec<Stmt<'a>> {
        let mut out = Vec::new();
        while self.cur < self.lines.len() {
            let Some((o, t)) = self.logical() else {
                break;
            };
            if t.is_empty() {
                continue;
            }
            if t.starts_with('}') {
                return out;
            }
            if t.starts_with("for ") {
                // `for` is spelled out here into statements the rest of the
                // compiler already understands, the way compound assignment is.
                out.extend(self.for_loop(o, t));
                continue;
            }
            if let Some(s) = self.stmt(o, t) {
                out.push(s);
            }
        }
        out
    }

    /// Consume the closing `}` line of a block. Returns the text after `}`
    /// (e.g. `else {`) when present.
    pub(super) fn close(&mut self, kw: &str, o: usize) -> Option<&'a str> {
        match self.peek() {
            Some(t) if t.starts_with('}') => {
                self.cur += 1;
                Some(t[1..].trim())
            }
            _ => {
                self.diags.push(err("E0162", format!("`{kw}` block is missing a closing `}}`"), o, 2));
                None
            }
        }
    }

    /// Extract `(cond) {` after the keyword. Returns the condition text and
    /// its absolute offset.
    pub(super) fn cond_of(&mut self, t: &'a str, o: usize, kw: &str) -> Option<(&'a str, usize)> {
        let rest = t[kw.len()..].trim_start();
        let rest_off = o + kw.len() + (t[kw.len()..].len() - t[kw.len()..].trim_start().len());
        let inner = if let Some(r) = rest.strip_prefix('(') {
            // find the matching close paren
            let b = r.as_bytes();
            let mut depth = 1;
            let mut i = 0;
            let mut in_str = false;
            while i < b.len() && depth > 0 {
                match b[i] {
                    b'"' if !in_str => in_str = true,
                    b'"' => in_str = false,
                    b'\\' if in_str && i + 1 < b.len() => i += 1,
                    b'(' if !in_str => depth += 1,
                    b')' if !in_str => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            if depth == 0 && r[i..].trim() == "{" {
                return Some((&r[..i - 1], rest_off + 1));
            }
            // optional parens omitted: accept `if cond {`
            rest.strip_suffix('{').map(|c| (c.trim(), rest_off))
        } else {
            rest.strip_suffix('{').map(|c| (c.trim(), rest_off))
        };
        match inner {
            Some((c, coff)) if !c.is_empty() => Some((c, coff)),
            _ => {
                // A body written on the same line as the `{` used to report
                // "needs a condition and an opening brace", pointing at a brace
                // that is right there. Say what is actually wrong.
                if t.contains('{') {
                    self.diags.push(
                        err(
                            "E0161",
                            format!("`{kw}` wants the `{{` at the end of the line, with the body on the lines below"),
                            o,
                            t.len(),
                        )
                        .help("put the opening brace last on its line, the statements under it, and `}` on its own line; a body on the same line as the `{` is not supported"),
                    );
                } else {
                    self.diags.push(err(
                        "E0161",
                        format!("`{kw}` needs a condition and an opening brace: `{kw} (condition) {{`"),
                        o,
                        t.len(),
                    ));
                }
                None
            }
        }
    }

    /// `for name in list { body }`.
    ///
    /// Spelled out as an index over the list, so every backend that runs a
    /// `while` runs this too, and `break`/`continue` keep their meaning: the
    /// index is advanced at the top of the body, so `continue` cannot skip it
    /// and spin forever.
    ///
    /// ```text
    /// let __for_i42 = 0;            // 42 is the loop's byte offset
    /// let __for_l42 = <list>;
    /// while (__for_i42 < len(__for_l42)) {
    ///   let name = at(__for_l42, __for_i42);
    ///   __for_i42 = __for_i42 + 1;
    ///   <body>
    /// }
    /// ```
    ///
    /// The name carries the loop's byte offset, which is unique in a file. A
    /// counter cannot be: every block is parsed by its own parser, so the count
    /// restarted at 1 in each block and two loops in two blocks of one file were
    /// both `__for_i1`, which the checker refused as a redeclaration.
    ///
    /// The hidden names are leaked: a parse allocates one short string per
    /// `for` loop, the program is parsed once, and the names have to live as
    /// long as the source they sit next to.
    pub(super) fn for_loop(&mut self, o: usize, t: &'a str) -> Vec<Stmt<'a>> {
        let span = Span { start: o, len: t.len() };
        let rest = t[3..].trim_end();
        let Some(header) = rest.strip_suffix('{') else {
            self.diags.push(err("E0166", "`for` needs an opening brace at the end of the line: `for x in xs {`", o, t.len()));
            self.skip_block(o);
            return Vec::new();
        };
        let header = header.trim();
        let Some((var, after)) = header.split_once(" in ") else {
            let help = if header.contains(" of ") {
                "midad spells it `for x in xs {`, with `in`"
            } else {
                "to loop over a range, use `par i in A..B with total {` or a `while` loop"
            };
            self.diags.push(err("E0166", "`for` takes a name, `in`, and the list: `for x in xs {`", o, t.len()).help(help));
            self.skip_block(o);
            return Vec::new();
        };
        let var = var.trim();
        if !is_ident(var) {
            let mut d = err("E0166", format!("invalid loop variable `{var}` in `for`"), o, t.len());
            if var.starts_with('(') {
                d = d.help("write `for x in xs {` without parentheses");
            }
            self.diags.push(d);
            self.skip_block(o);
            return Vec::new();
        }
        let iter = after.trim();
        if iter.is_empty() {
            self.diags.push(err("E0166", "`for` needs a list to loop over: `for x in xs {`", o, t.len()));
            self.skip_block(o);
            return Vec::new();
        }
        let iter_off = o + t.find(iter).unwrap_or(t.len() - iter.len());
        let list = match parse_expr(iter, iter_off) {
            Ok(e) => e,
            Err(d) => {
                let d = if iter.contains("..") {
                    err("E0166", "`for` loops over a list, and `..` is not an expression", iter_off, iter.len())
                        .help("a range only exists in `par i in A..B with total {`; to count, use a `while` loop")
                } else {
                    d
                };
                self.diags.push(d);
                self.skip_block(o);
                return Vec::new();
            }
        };
        let body = self.stmts();
        self.close("for", o);

        let idx: &'a str = Box::leak(format!("__for_i{o}").into_boxed_str());
        let lst: &'a str = Box::leak(format!("__for_l{o}").into_boxed_str());
        let ident = |name: &'a str| Expr { kind: ExprKind::Ident(name), span };
        let int = |v: i64| Expr { kind: ExprKind::Int(v), span };

        let init_idx = Stmt::Let { name: idx, expr: int(0), mutable: true, span, ty: None };
        let init_lst = Stmt::Let { name: lst, expr: list, mutable: false, span, ty: None };
        let cond = Expr {
            kind: ExprKind::Binary(BinOp::Lt, Box::new(ident(idx)), Box::new(Expr { kind: ExprKind::Call("len", vec![ident(lst)]), span })),
            span,
        };
        let bind = Stmt::Let {
            name: var,
            expr: Expr { kind: ExprKind::Call("at", vec![ident(lst), ident(idx)]), span },
            mutable: true,
            span,
            ty: None,
        };
        let bump = Stmt::Set {
            name: idx,
            expr: Expr { kind: ExprKind::Binary(BinOp::Add, Box::new(ident(idx)), Box::new(int(1))), span },
            span,
        };
        let mut loop_body = vec![bind, bump];
        loop_body.extend(body);
        vec![init_idx, init_lst, Stmt::While { cond, body: loop_body, span }]
    }

    /// Consume the lines of a block whose header could not be used, so one
    /// mistake does not turn every following line into another one.
    pub(super) fn skip_block(&mut self, o: usize) {
        let mut depth = 1usize;
        while let Some(t) = self.peek() {
            self.cur += 1;
            if t.starts_with('}') {
                depth -= 1;
                if depth == 0 {
                    return;
                }
            }
            if t.ends_with('{') {
                depth += 1;
            }
        }
        self.diags.push(err("E0162", "`for` block is missing a closing `}`", o, 2));
    }
}
