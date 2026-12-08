//! Hand-written tokenizer and Pratt parser for expressions.
use crate::ast::*;
use crate::diag::Diagnostic;

#[derive(Debug, Clone, PartialEq)]
enum Tok<'a> {
    Int(i64),
    Float(f64),
    Str(String),
    /// A string with at least one hole in it: `"a {x} b"`. The parts are
    /// kept apart so the parser can turn them into a concatenation.
    Interp(Vec<TokPart<'a>>),
    Ident(&'a str),
    Op(&'a str),
}

/// One piece of an interpolated string: literal text, or a name with an
/// optional decimal count from a `.Nf` format spec.
#[derive(Debug, Clone, PartialEq)]
enum TokPart<'a> {
    Lit(String),
    Hole(&'a str, Option<usize>),
}

struct Lexed<'a> {
    tok: Tok<'a>,
    start: usize,
    len: usize,
}

fn lex<'a>(text: &'a str, base: usize) -> Result<Vec<Lexed<'a>>, Diagnostic> {
    let b = text.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        let c = b[i];
        if c == b' ' || c == b'\t' || c == b'\r' || c == b'\n' {
            // A statement can be written across lines while a bracket is open,
            // so the text handed to this lexer may contain newlines.
            i += 1;
        } else if c == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            // `//` is a comment on the same line; a continued statement keeps
            // the comments the line splitter already removed from one line.
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c.is_ascii_digit() {
            let s = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let mut float = false;
            if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
                float = true;
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let exp_at = i;
            if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                let mut j = i + 1;
                if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
                    j += 1;
                }
                if j < b.len() && b[j].is_ascii_digit() {
                    return Err(bad(base + s, exp_at + 1 - s, "exponent notation (1e3) is not supported; write the number out in full"));
                }
            }
            let lit = &text[s..i];
            let tok = if float {
                lit.parse::<f64>().map(Tok::Float).map_err(|_| bad(base + s, i - s, "invalid float literal"))?
            } else {
                lit.parse::<i64>().map(Tok::Int).map_err(|_| bad(base + s, i - s, "integer literal out of range"))?
            };
            out.push(Lexed { tok, start: base + s, len: i - s });
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'.') {
                i += 1;
            }
            out.push(Lexed { tok: Tok::Ident(&text[s..i]), start: base + s, len: i - s });
        } else if c == b'"' {
            let s = i;
            i += 1;
            let mut v = String::new();
            let mut parts: Vec<TokPart<'a>> = Vec::new();
            let mut closed = false;
            while i < b.len() {
                match b[i] {
                    b'"' => {
                        closed = true;
                        i += 1;
                        break;
                    }
                    b'\\' if i + 1 < b.len() => {
                        v.push(match b[i + 1] {
                            b'n' => '\n',
                            b't' => '\t',
                            b'"' => '"',
                            b'\\' => '\\',
                            _ => return Err(bad(base + i, 2, "unknown escape sequence")),
                        });
                        i += 2;
                    }
                    b'{' if i + 1 < b.len() && b[i + 1] == b'{' => {
                        v.push('{');
                        i += 2;
                    }
                    b'}' if i + 1 < b.len() && b[i + 1] == b'}' => {
                        v.push('}');
                        i += 2;
                    }
                    b'{' => {
                        // `{name}` or `{name:.2f}`: a hole. The name is sliced
                        // from the source, so it is a `&'a str` like an
                        // identifier and the parser can build an `Ident` node.
                        let open = i;
                        i += 1;
                        let name_start = i;
                        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                            i += 1;
                        }
                        let name = &text[name_start..i];
                        let starts_ok = name
                            .as_bytes()
                            .first()
                            .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_');
                        if !starts_ok {
                            return Err(bad_help(
                                base + open,
                                1,
                                "a `{` in a string opens a value, as `{name}`",
                                "write `{{` for a literal brace, or `{name}` for a value",
                            ));
                        }
                        let mut digits = None;
                        if i < b.len() && b[i] == b':' {
                            i += 1;
                            let spec_start = i;
                            if i < b.len() && b[i] == b'.' {
                                i += 1;
                                let d_start = i;
                                while i < b.len() && b[i].is_ascii_digit() {
                                    i += 1;
                                }
                                let d = &text[d_start..i];
                                let ends_ok = i < b.len() && b[i] == b'f';
                                if !d.is_empty() && ends_ok {
                                    i += 1;
                                    match d.parse::<usize>() {
                                        Ok(n) if n <= 20 => digits = Some(n),
                                        _ => {
                                            return Err(bad(
                                                base + d_start,
                                                d.len(),
                                                "a format spec allows at most 20 decimals",
                                            ))
                                        }
                                    }
                                }
                            }
                            if digits.is_none() {
                                return Err(bad_help(
                                    base + open,
                                    i - open,
                                    "only a decimal count is a format spec",
                                    "write `{price:.2f}`, or `{price}` with no format",
                                ));
                            }
                            let _ = spec_start;
                        }
                        if !(i < b.len() && b[i] == b'}') {
                            return Err(bad_help(
                                base + open,
                                i - open,
                                "a `{` in a string opens a value that has to close",
                                "close the hole with `}`, as in `{name}`",
                            ));
                        }
                        i += 1;
                        if !v.is_empty() {
                            parts.push(TokPart::Lit(std::mem::take(&mut v)));
                        }
                        parts.push(TokPart::Hole(name, digits));
                    }
                    b'}' => {
                        return Err(bad_help(
                            base + i,
                            1,
                            "a `}` in a string closes nothing here",
                            "write `}}` for a literal brace",
                        ));
                    }
                    _ => {
                        // push the full UTF-8 char
                        let ch_len = text[i..].chars().next().map(char::len_utf8).unwrap_or(1);
                        v.push_str(&text[i..i + ch_len]);
                        i += ch_len;
                    }
                }
            }
            if !closed {
                return Err(bad(base + s, i - s, "unterminated string literal"));
            }
            let tok = if parts.is_empty() {
                Tok::Str(v)
            } else {
                if !v.is_empty() {
                    parts.push(TokPart::Lit(v));
                }
                Tok::Interp(parts)
            };
            out.push(Lexed { tok, start: base + s, len: i - s });
        } else {
            let two = text.get(i..i + 2).unwrap_or("");
            // Constructs a TypeScript developer writes without thinking. Naming
            // the thing they wrote, and what to write here instead, is the
            // difference between a dead end and an instruction: every one of
            // these used to report "unexpected character".
            if c == b'`' {
                return Err(bad_help(
                    base + i,
                    1,
                    "midad has no template literals",
                    "write `\"a\" + str(x)`",
                ));
            }
            match two {
                "==" if text.get(i..i + 3) == Some("===") => {
                    return Err(bad_help(base + i, 3, "midad has no `===`", "write `==`"))
                }
                "=>" => {
                    return Err(bad_help(
                        base + i,
                        2,
                        "midad has no arrow functions",
                        "declare one with `function f(x: number): number { ... }`",
                    ))
                }
                "?." => {
                    return Err(bad_help(
                        base + i,
                        2,
                        "midad has no `?.`",
                        "use `get(m, \"k\")` with `unwrap_or`",
                    ))
                }
                _ => {}
            }
            if ["==", "!=", "<=", ">=", "&&", "||"].contains(&two) {
                out.push(Lexed { tok: Tok::Op(&text[i..i + 2]), start: base + i, len: 2 });
                i += 2;
            } else if "+-*/%<>()[]{},:!?".contains(c as char) {
                out.push(Lexed { tok: Tok::Op(&text[i..i + 1]), start: base + i, len: 1 });
                i += 1;
            } else {
                let ch_len = text[i..].chars().next().map(char::len_utf8).unwrap_or(1);
                return Err(bad(base + i, ch_len, "unexpected character"));
            }
        }
    }
    Ok(out)
}

fn bad(start: usize, len: usize, msg: &str) -> Diagnostic {
    Diagnostic::new("E0100", msg, start, len)
}

/// The same, with a help line: what to write instead. A message that names the
/// construct but not the way forward still leaves the reader to guess.
fn bad_help(start: usize, len: usize, msg: &str, help: &str) -> Diagnostic {
    Diagnostic { help: Some(help.to_string()), ..Diagnostic::new("E0100", msg, start, len) }
}

struct P<'a> {
    toks: Vec<Lexed<'a>>,
    pos: usize,
    end: usize,
    /// How many `expr`/`unary` calls are open. The parser recurses once per
    /// nesting level, so without a cap a few thousand `(` overflow the stack and
    /// abort the process instead of producing a diagnostic.
    depth: usize,
}

/// The deepest nesting of one expression the parser accepts. Every later pass
/// (checker, formatter, interpreter, drop) recurses over the same tree, so this
/// cap protects all of them. Real programs stay in single digits.
pub const MAX_EXPR_DEPTH: usize = 256;

/// Parse one full expression from `text` (located at byte offset `base`).
/// The one diagnostic for an expression too deep to walk: nesting, a binary
/// chain and a `?` chain all reach it, and all three mean the same thing to the
/// person reading it.
fn too_deep_diag(start: usize, len: usize) -> Diagnostic {
    bad_help(start, len, "expression is nested too deeply", "split it into several `let` statements")
}

/// The span of the first node deeper than `MAX_EXPR_DEPTH`, or `None`.
///
/// The parser's own counter caps *nesting*: each `(` or unary costs a level. A
/// long flat chain such as `1 + 1 + ...` has no nesting to cap and is still one
/// tree level per operator, and every later pass (checker, formatter,
/// interpreter, drop) walks that tree by recursion, so the tree depth is what
/// has to be bounded and not only the nesting. The walk here is iterative: a
/// check that could itself overflow would be no check at all.
fn too_deep(e: &Expr<'_>) -> Option<Span> {
    let mut stack: Vec<(&Expr<'_>, usize)> = vec![(e, 1)];
    while let Some((e, d)) = stack.pop() {
        if d > MAX_EXPR_DEPTH {
            return Some(e.span);
        }
        let next = d + 1;
        match &e.kind {
            ExprKind::Unary(_, a) | ExprKind::Try(a) | ExprKind::Hole(a) => stack.push((a, next)),
            ExprKind::Binary(_, a, b) => {
                stack.push((a, next));
                stack.push((b, next));
            }
            ExprKind::Call(_, args) => stack.extend(args.iter().map(|a| (a, next))),
            ExprKind::List(items) => stack.extend(items.iter().map(|a| (a, next))),
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    stack.push((k, next));
                    stack.push((v, next));
                }
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Bool(_)
            | ExprKind::OptNone
            | ExprKind::Null
            | ExprKind::Ident(_) => {}
        }
    }
    None
}

pub fn parse_expr<'a>(text: &'a str, base: usize) -> Result<Expr<'a>, Diagnostic> {
    let toks = lex(text, base)?;
    let mut p = P { toks, pos: 0, end: base + text.len(), depth: 0 };
    if p.toks.is_empty() {
        return Err(bad(base, 1, "expected an expression"));
    }
    let e = p.expr(0)?;
    if let Some(t) = p.toks.get(p.pos) {
        // `c ? a : b` parses as `c?` (the unwrap operator) followed by `a`.
        let prev_is_q = p.pos > 0 && p.toks.get(p.pos - 1).is_some_and(|x| matches!(x.tok, Tok::Op("?")));
        let has_colon = p.toks.iter().any(|x| matches!(x.tok, Tok::Op(":")));
        if prev_is_q && has_colon {
            return Err(bad_help(
                t.start.saturating_sub(1),
                1,
                "midad has no `?:` conditional expression",
                "use a variable and an `if`: `let y = b; if (c) { y = a; }`",
            ));
        }
        return Err(bad(t.start, t.len, "unexpected token after expression"));
    }
    if let Some(span) = too_deep(&e) {
        return Err(bad_help(
            span.start,
            span.len.clamp(1, 8),
            "expression is nested too deeply",
            "split it into several `let` statements",
        ));
    }
    Ok(e)
}

impl<'a> P<'a> {
    fn peek(&self) -> Option<&Tok<'a>> {
        self.toks.get(self.pos).map(|l| &l.tok)
    }
    fn is_op(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Op(o)) if *o == s)
    }
    fn is_kw(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Ident(o)) if *o == s)
    }
    fn here(&self) -> (usize, usize) {
        self.toks.get(self.pos).map(|l| (l.start, l.len)).unwrap_or((self.end, 1))
    }
    fn expect_op(&mut self, s: &str) -> Result<(), Diagnostic> {
        if self.is_op(s) {
            self.pos += 1;
            Ok(())
        } else {
            let (st, ln) = self.here();
            Err(bad(st, ln, &format!("expected `{s}`")))
        }
    }

    fn binop(&self) -> Option<(BinOp, u8)> {
        Some(match self.peek()? {
            Tok::Ident("or") | Tok::Op("||") => (BinOp::Or, 1),
            Tok::Ident("and") | Tok::Op("&&") => (BinOp::And, 2),
            Tok::Op("==") => (BinOp::Eq, 3),
            Tok::Op("!=") => (BinOp::Ne, 3),
            Tok::Op("<") => (BinOp::Lt, 3),
            Tok::Op("<=") => (BinOp::Le, 3),
            Tok::Op(">") => (BinOp::Gt, 3),
            Tok::Op(">=") => (BinOp::Ge, 3),
            Tok::Op("+") => (BinOp::Add, 4),
            Tok::Op("-") => (BinOp::Sub, 4),
            Tok::Op("*") => (BinOp::Mul, 5),
            Tok::Op("/") => (BinOp::Div, 5),
            Tok::Op("%") => (BinOp::Rem, 5),
            _ => return None,
        })
    }

    fn enter(&mut self) -> Result<(), Diagnostic> {
        self.depth += 1;
        if self.depth > MAX_EXPR_DEPTH {
            let (st, ln) = self.here();
            return Err(too_deep_diag(st, ln));
        }
        Ok(())
    }

    fn expr(&mut self, min: u8) -> Result<Expr<'a>, Diagnostic> {
        self.enter()?;
        let r = self.expr_inner(min);
        self.depth -= 1;
        r
    }

    fn expr_inner(&mut self, min: u8) -> Result<Expr<'a>, Diagnostic> {
        let mut lhs = self.unary()?;
        // `1 + 1 + ...` builds one tree level per operator and never nests, so
        // `enter` cannot see it. Left to run, the tree is as deep as the source
        // is long, and the pass that walks or drops it overflows the stack. Cap
        // the chain where the tree is still being built, so the tree that has
        // to be dropped on this error path stays shallow.
        let mut chain = 0usize;
        while let Some((op, prec)) = self.binop() {
            if prec < min.max(1) {
                break;
            }
            chain += 1;
            if chain > MAX_EXPR_DEPTH {
                let (st, ln) = self.here();
                return Err(too_deep_diag(st, ln));
            }
            self.pos += 1;
            let rhs = self.expr(prec + 1)?;
            let span = join(lhs.span, rhs.span);
            lhs = Expr { kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), span };
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> Result<Expr<'a>, Diagnostic> {
        self.enter()?;
        let r = self.unary_inner();
        self.depth -= 1;
        r
    }

    fn unary_inner(&mut self) -> Result<Expr<'a>, Diagnostic> {
        let (st, ln) = self.here();
        if self.is_op("-") || self.is_kw("not") || self.is_op("!") {
            let op = if self.is_op("-") { UnOp::Neg } else { UnOp::Not };
            self.pos += 1;
            let inner = self.unary()?;
            let span = join(Span { start: st, len: ln }, inner.span);
            return Ok(Expr { kind: ExprKind::Unary(op, Box::new(inner)), span });
        }
        let mut e = self.primary()?;
        let mut chain = 0usize;
        while self.is_op("?") {
            let (pst, pln) = self.here();
            // Each `?` is another tree level, for the same reason as a binary
            // chain: it never nests, so the nesting counter never sees it.
            chain += 1;
            if chain > MAX_EXPR_DEPTH {
                return Err(too_deep_diag(pst, pln));
            }
            self.pos += 1;
            let span = join(e.span, Span { start: pst, len: pln });
            e = Expr { kind: ExprKind::Try(Box::new(e)), span };
        }
        Ok(e)
    }

    /// `"a {x} b"` becomes `"a " + str(x) + " b"`, and `"{p:.2f}"` becomes
    /// `float.fixed(p, 2)`. Adding strings and printing a value already work on
    /// every path, so interpolation needs no new node to lower; a type that
    /// `str` refuses is refused here by the same rule that refuses it there.
    fn interp(&self, parts: Vec<TokPart<'a>>, span: Span) -> Expr<'a> {
        let mut acc: Option<Expr<'a>> = None;
        for p in parts {
            let e = match p {
                TokPart::Lit(s) => Expr { kind: ExprKind::Str(s), span },
                TokPart::Hole(name, None) => Expr {
                    kind: ExprKind::Hole(Box::new(Expr { kind: ExprKind::Ident(name), span })),
                    span,
                },
                TokPart::Hole(name, Some(n)) => Expr {
                    kind: ExprKind::Call(
                        "float.fixed",
                        vec![
                            Expr { kind: ExprKind::Ident(name), span },
                            Expr { kind: ExprKind::Int(n as i64), span },
                        ],
                    ),
                    span,
                },
            };
            acc = Some(match acc {
                None => e,
                Some(a) => Expr {
                    kind: ExprKind::Binary(BinOp::Add, Box::new(a), Box::new(e)),
                    span,
                },
            });
        }
        match acc {
            Some(e) => e,
            None => Expr { kind: ExprKind::Str(String::new()), span },
        }
    }

    fn primary(&mut self) -> Result<Expr<'a>, Diagnostic> {
        let (st, ln) = self.here();
        let span = Span { start: st, len: ln };
        let tok = match self.toks.get(self.pos) {
            Some(l) => l.tok.clone(),
            None => return Err(bad(st, ln, "unexpected end of expression")),
        };
        self.pos += 1;
        match tok {
            Tok::Int(v) => Ok(Expr { kind: ExprKind::Int(v), span }),
            Tok::Float(v) => Ok(Expr { kind: ExprKind::Float(v), span }),
            Tok::Str(v) => Ok(Expr { kind: ExprKind::Str(v), span }),
            Tok::Interp(parts) => Ok(self.interp(parts, span)),
            Tok::Ident("true") => Ok(Expr { kind: ExprKind::Bool(true), span }),
            Tok::Ident("false") => Ok(Expr { kind: ExprKind::Bool(false), span }),
            // `null` is a deprecated alias for `None`, kept so older programs
            // still run; new code should write None
            Tok::Ident("null") => Ok(Expr { kind: ExprKind::Null, span }),
            Tok::Ident("None") => Ok(Expr { kind: ExprKind::OptNone, span }),
            Tok::Ident("and" | "or" | "not") => Err(bad(st, ln, "operator used where a value was expected")),
            Tok::Ident(name) => {
                if self.is_op("(") {
                    self.pos += 1;
                    let args = self.list_until(")")?;
                    let end = self.toks.get(self.pos - 1).map(|l| l.start + l.len).unwrap_or(st + ln);
                    Ok(Expr { kind: ExprKind::Call(name, args), span: Span { start: st, len: end - st } })
                } else {
                    Ok(Expr { kind: ExprKind::Ident(name), span })
                }
            }
            Tok::Op("(") => {
                let e = self.expr(0)?;
                self.expect_op(")")?;
                Ok(e)
            }
            Tok::Op("[") => {
                let items = self.list_until("]")?;
                let end = self.toks.get(self.pos - 1).map(|l| l.start + l.len).unwrap_or(st + ln);
                Ok(Expr { kind: ExprKind::List(items), span: Span { start: st, len: end - st } })
            }
            Tok::Op("{") => {
                let mut pairs = Vec::new();
                if self.is_op("}") {
                    self.pos += 1;
                } else {
                    loop {
                        let k = self.expr(0)?;
                        self.expect_op(":")?;
                        let v = self.expr(0)?;
                        pairs.push((k, v));
                        if self.is_op(",") {
                            self.pos += 1;
                            // a trailing comma is allowed, and it is the normal
                            // shape of a map written across lines
                            if self.is_op("}") {
                                self.pos += 1;
                                break;
                            }
                        } else {
                            self.expect_op("}")?;
                            break;
                        }
                    }
                }
                let end = self.toks.get(self.pos - 1).map(|l| l.start + l.len).unwrap_or(st + ln);
                Ok(Expr { kind: ExprKind::Map(pairs), span: Span { start: st, len: end - st } })
            }
            Tok::Op(_) => Err(bad(st, ln, "unexpected operator; expected a value")),
        }
    }

    fn list_until(&mut self, close: &str) -> Result<Vec<Expr<'a>>, Diagnostic> {
        let mut v = Vec::new();
        if self.is_op(close) {
            self.pos += 1;
            return Ok(v);
        }
        loop {
            v.push(self.expr(0)?);
            if self.is_op(",") {
                self.pos += 1;
                // a trailing comma is allowed: it is what a list or an argument
                // list written across lines ends with
                if self.is_op(close) {
                    self.pos += 1;
                    return Ok(v);
                }
            } else {
                self.expect_op(close)?;
                return Ok(v);
            }
        }
    }
}

fn join(a: Span, b: Span) -> Span {
    let end = (a.start + a.len).max(b.start + b.len);
    Span { start: a.start, len: end - a.start }
}
