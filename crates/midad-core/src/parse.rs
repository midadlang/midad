//! Block splitting (pulldown-cmark, used only to find fenced code blocks and
//! ignore prose) and construction of the AST. Everything inside an
//! executable block is parsed by our own code.
//!
//! Surface syntax (v0.1) is TypeScript-like: `let`/`const`, `function`
//! declarations, braces for blocks, `;` statement terminators, `//` comments.
//! One statement per line; the formatter keeps it that way.
use crate::ast::*;
use crate::diag::Diagnostic;
use crate::expr::parse_expr;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag};

/// A parsed signature: name, parameters and return type.
type Sig<'a> = (&'a str, Vec<(&'a str, Type)>, Type);

type Line<'a> = (usize, &'a str); // (absolute byte offset of trimmed text, trimmed text)

fn lines_of(src: &str, start: usize, end: usize) -> Vec<Line<'_>> {
    let mut out = Vec::new();
    let mut off = start;
    for raw in src[start..end].split_inclusive('\n') {
        let t = raw.trim_end_matches(['\n', '\r']);
        let lead = t.len() - t.trim_start().len();
        let tt = t.trim();
        if !tt.is_empty() {
            out.push((off + lead, tt));
        }
        off += raw.len();
    }
    out
}

fn err(code: &'static str, msg: impl Into<String>, start: usize, len: usize) -> Diagnostic {
    Diagnostic::new(code, msg, start, len)
}

fn is_ident(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(ch) if ch.is_ascii_alphabetic() || ch == '_')
        && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// Strip a trailing `//` comment, respecting string literals.
fn strip_comment(l: &str) -> &str {
    let b = l.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    while i < b.len() {
        match b[i] {
            b'"' if !in_str => in_str = true,
            b'"' => in_str = false,
            b'\\' if in_str && i + 1 < b.len() => i += 1,
            b'/' if !in_str && i + 1 < b.len() && b[i + 1] == b'/' => return l[..i].trim_end(),
            _ => {}
        }
        i += 1;
    }
    l
}

/// Does this line open a statement block? `if (x) {`, `while (x) {`,
/// `for x in xs {`, `else {`, `} else {`, `function f(...) ... {`. The brace at
/// the end of one of these is structure, not a bracket: the block parser
/// tracks it, so bracket counting has to ignore it or every `if` would look
/// like an unclosed `{`.
pub fn block_opener(t: &str) -> bool {
    let t = t.trim_start();
    if t.starts_with('}') {
        return true;
    }
    ["if", "while", "for", "par", "else", "function"].iter().any(|kw| {
        t.strip_prefix(kw)
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'))
    })
}

/// Net change in open brackets across one line of code. Brackets inside string
/// literals and after `//` do not count, and neither does the brace that opens a
/// statement block (see [`block_opener`]).
pub fn bracket_delta(line: &str) -> i32 {
    let mut t = strip_comment(line).trim();
    if block_opener(t) {
        if let Some(rest) = t.strip_suffix('{') {
            t = rest.trim_end();
        }
    }
    let b = t.as_bytes();
    let mut d = 0;
    let mut in_str = false;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' if !in_str => in_str = true,
            b'"' => in_str = false,
            b'\\' if in_str && i + 1 < b.len() => i += 1,
            b'(' | b'[' | b'{' if !in_str => d += 1,
            b')' | b']' | b'}' if !in_str => d -= 1,
            _ => {}
        }
        i += 1;
    }
    d
}

/// Does the line end inside a string literal? A line like `print("abc)` must not
/// be joined with the line after it: the expression parser has to see the
/// unterminated string and say so, rather than reading the rest of the file as
/// string text.
fn open_string(line: &str) -> bool {
    let b = line.as_bytes();
    let mut in_str = false;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' if !in_str => in_str = true,
            b'"' => in_str = false,
            b'\\' if in_str && i + 1 < b.len() => i += 1,
            _ => {}
        }
        i += 1;
    }
    in_str
}

/// Byte index of the `}` that closes the `{` at `open`, skipping string
/// literals. `None` when the line ends first, which is how a block written on
/// one line is told apart from one written across lines.
pub fn matching_brace(t: &str, open: usize) -> Option<usize> {
    let b = t.as_bytes();
    let mut d = 0i32;
    let mut in_str = false;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'"' if !in_str => in_str = true,
            b'"' => in_str = false,
            b'\\' if in_str && i + 1 < b.len() => i += 1,
            b'{' if !in_str => d += 1,
            b'}' if !in_str => {
                d -= 1;
                if d == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The first bracket left open in `text`, with its byte index and the character
/// that would close it. Used to say which bracket is unclosed instead of
/// "unexpected end of expression".
fn unclosed_bracket(text: &str) -> Option<(usize, char, char)> {
    let b = text.as_bytes();
    let mut stack: Vec<(usize, char, char)> = Vec::new();
    let mut in_str = false;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' if !in_str => in_str = true,
            b'"' => in_str = false,
            b'\\' if in_str && i + 1 < b.len() => i += 1,
            b'(' if !in_str => stack.push((i, '(', ')')),
            b'[' if !in_str => stack.push((i, '[', ']')),
            b'{' if !in_str => stack.push((i, '{', '}')),
            b')' | b']' | b'}' if !in_str => {
                stack.pop();
            }
            _ => {}
        }
        i += 1;
    }
    stack.first().copied()
}

/// Parse a type name. `Result<T, E>` and `Option<T>` keep their meaning as the
/// flat `result` and `option` types; the payload types are accepted and not
/// tracked, which is what "flat" means here. They used to become `any`, which
/// silently turned off the `?` check inside a function that declared one.
fn parse_ty(s: &str, o: usize, diags: &mut Vec<Diagnostic>) -> Option<Type> {
    let t = s.trim();
    if t.ends_with('>') {
        if t.starts_with("Result<") {
            return Some(Type::Res);
        }
        if t.starts_with("Option<") {
            return Some(Type::Opt);
        }
    }
    match Type::parse(t) {
        Some(ty) => Some(ty),
        None => {
            // Fields are set in place rather than through the builder chain:
            // this runs once per type in a recursive parse, and two extra
            // by-value frames per level is what the depth-cap test measures.
            let mut d = err("E0121", format!("unknown type `{t}`"), o, t.len().max(1))
                .help("types: number, float, string, boolean, list, map, any");
            d.set_sides("one of: number, float, string, boolean, list, map, any", t);
            diags.push(d);
            None
        }
    }
}

/// Returns Err only when the file is not a midad program at all, or the
/// frontmatter is invalid. Block-level problems are returned as diagnostics
/// next to a best-effort program.
pub fn parse(src: &str) -> Result<(Program<'_>, Vec<Diagnostic>), Diagnostic> {
    parse_at(src, 0, src.len())
}

/// Parse one file that lives at `src[start..end]`. Offsets in the returned
/// program and diagnostics are absolute in `src`, so several files can share
/// one buffer (a project with imports) and every span still points at the file
/// it came from.
pub fn parse_at(src: &str, start: usize, end: usize) -> Result<(Program<'_>, Vec<Diagnostic>), Diagnostic> {
    // --- frontmatter -------------------------------------------------
    let not_exec = || {
        err("E0001", "not an executable midad file: missing YAML frontmatter with a `midad:` version key", start, 1)
            .help("plain Markdown is never executed; start the file with `---`, `midad: \"0.1\"`, `module: name`, `---`. A file written before the rename may say `mdx: \"0.1\"` instead; that still works")
    };
    let first_nl = src[start..end].find('\n').map(|p| start + p).ok_or_else(not_exec)?;
    if src[start..first_nl].trim_end() != "---" {
        return Err(not_exec());
    }
    let fm_start = first_nl + 1;
    let mut fm_end = None;
    let mut off = fm_start;
    for raw in src[fm_start..end].split_inclusive('\n') {
        if raw.trim_end() == "---" {
            fm_end = Some((off, off + raw.len()));
            break;
        }
        off += raw.len();
    }
    let (fm_text_end, body_start) = fm_end.ok_or_else(|| err("E0002", "frontmatter is never closed with `---`", start, 3))?;
    let fm_text = &src[fm_start..fm_text_end];
    let front = match crate::yaml::read(fm_text) {
        Ok(crate::yaml::Frontmatter::Config(front)) => *front,
        Ok(crate::yaml::Frontmatter::NotAProgram) => return Err(not_exec()),
        Ok(crate::yaml::Frontmatter::BothVersionKeys) => {
            return Err(err(
                "E0006",
                "frontmatter has both `midad:` and `mdx:` version keys",
                start,
                3,
            )
            .help("keep one: `midad: \"0.1\"`. `mdx:` is only for files written before the rename"));
        }
        Err(failure) => return Err(yaml_err(&failure, src, fm_start)),
    };
    let front_span = Span { start, len: body_start.saturating_sub(start) };

    let mut diags = Vec::new();
    if front.version != "0.1" {
        diags.push(err("E0003", format!("unsupported language version `{}` (this parser supports \"0.1\")", front.version), start, 3));
    }
    if !is_ident(&front.module) {
        diags.push(err("E0004", format!("invalid module name `{}`", front.module), start, 3).help("use letters, digits and underscores, starting with a letter"));
    }

    let mut prog = Program {
        dir: std::path::PathBuf::new(),
        front,
        front_span,
        states: vec![],
        type_decls: vec![],
        functions: vec![],
        natives: vec![],
        intents: vec![],
        exec: vec![],
        failed: vec![],
        exec_seen: false,
        before: vec![],
        routes: vec![],
        commands: vec![],
        html: vec![],
        tests: vec![],
    };

    // --- block splitting ---------------------------------------------
    let body = &src[body_start..end];
    let parser = Parser::new_ext(body, Options::empty()).into_offset_iter();
    let mut pending: Option<(String, usize)> = None; // (info, abs range start)
    for (ev, range) in parser {
        match ev {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                pending = Some((info.trim().to_string(), body_start + range.start));
            }
            Event::End(pulldown_cmark::TagEnd::CodeBlock) => {
                if let Some((info, abs_start)) = pending.take() {
                    let abs_end = body_start + range.end;
                    handle_block(src, &info, abs_start, abs_end, &mut prog, &mut diags);
                }
            }
            _ => {}
        }
    }
    Ok((prog, diags))
}

fn yaml_err(e: &crate::yaml::Failure, src: &str, fm_start: usize) -> Diagnostic {
    let line0 = if e.line == 0 { 0 } else { e.line - 1 };
    let mut off = fm_start;
    for (i, raw) in src[fm_start..].split_inclusive('\n').enumerate() {
        if i == line0 {
            return err("E0005", format!("invalid frontmatter: {}", e.message), off, raw.trim_end().len());
        }
        off += raw.len();
    }
    err("E0005", format!("invalid frontmatter: {}", e.message), fm_start, 1)
}

fn handle_block<'a>(src: &'a str, info: &str, start: usize, end: usize, prog: &mut Program<'a>, diags: &mut Vec<Diagnostic>) {
    let mut failed = Vec::new();
    handle_block_inner(src, info, start, end, prog, diags, &mut failed);
    prog.failed.extend(failed);
}

/// A fence tag that is a typo of a block tag rather than a documentation
/// language, and the tag it was probably meant to be. `fnx` is one character
/// from `fn`, `cmd` is the start of `command`, and `fn:x` put the colon in the
/// wrong place. A fence tagged with a real documentation language (`sh`, `json`,
/// `html`, `text`, ...) is not a typo, so the languages a program's prose is
/// likely to use are named here and win over the near-miss rules.
fn misspelled_block_kind(kind: &str) -> Option<&'static str> {
    const DOC_LANGS: [&str; 24] = [
        "text", "output", "sh", "shell", "bash", "json", "midad", "midad-run", "requests", "python", "sql", "yaml",
        "toml", "html", "css", "js", "ts", "rust", "go", "diff", "console", "plaintext", "http", "ini",
    ];
    const BARE: [&str; 5] = ["state", "exec", "fn", "types", "before"];
    const PREFIXED: [&str; 5] = ["route", "command", "native", "html", "test"];
    if DOC_LANGS.contains(&kind) {
        return None;
    }
    let head = kind.split(':').next().unwrap_or(kind);
    if head.is_empty() {
        return None;
    }
    // The right name with the wrong punctuation: `fn:name`, `state:name`.
    if kind.contains(':') {
        for k in BARE {
            if k == head {
                return Some(k);
            }
        }
    }
    // A prefixed tag written without its colon (`route`, `command`, `native`),
    // and the old short spelling the FAQ used for a command block. `cmd` is an
    // abbreviation rather than a prefix of `command`, so it needs naming.
    if head == "cmd" {
        return Some("command");
    }
    for k in PREFIXED {
        if k == head && !kind.contains(':') {
            return Some(k);
        }
        if head.len() >= 3 && k.len() > head.len() && k.starts_with(head) {
            return Some(k);
        }
    }
    // One character away from a bare tag: `fnx`, `exe`, `stats`.
    BARE.iter().copied().find(|k| one_edit_apart(head, k))
}

/// True when two short tags differ by at most one insertion, deletion or
/// substitution. Only used to spot a mistyped fence tag, so the shapes it
/// misses are not a problem; a false positive would be.
fn one_edit_apart(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    if a.len() == b.len() {
        return a.iter().zip(&b).filter(|(x, y)| x != y).count() <= 1;
    }
    let (short, long) = if a.len() < b.len() { (&a, &b) } else { (&b, &a) };
    let mut i = 0;
    let mut skipped = false;
    for c in long {
        if i < short.len() && short[i] == *c {
            i += 1;
        } else if skipped {
            return false;
        } else {
            skipped = true;
        }
    }
    true
}

fn handle_block_inner<'a>(src: &'a str, info: &str, start: usize, end: usize, prog: &mut Program<'a>, diags: &mut Vec<Diagnostic>, failed: &mut Vec<&'a str>) {
    let _ = info;
    let fence_line = src[start..end].lines().next().unwrap_or("");
    let kind: &'a str = fence_line.trim_start().trim_start_matches(['`', '~']).split_whitespace().next().unwrap_or("");
    let known = kind == "state" || kind == "exec" || kind == "fn" || kind == "types" || kind == "ai:intent" || kind == "before" || kind.starts_with("native:") || kind.starts_with("route:") || kind.starts_with("command:") || kind.starts_with("html:") || kind.starts_with("test:");
    if !known {
        // Ordinary code block: documentation only. But a tag one character away
        // from a block kind is a typo, and a typo turns code into prose while
        // the program keeps running with a piece of itself missing, so it is
        // named.
        if let Some(want) = misspelled_block_kind(kind) {
            let span = Span { start, len: fence_line.trim_end().len().max(1) };
            diags.push(
                Diagnostic::warn(
                    "W010",
                    format!("unknown block tag `{kind}`: this block is prose, so its code does not run"),
                    span.start,
                    span.len,
                )
                .help(format!("did you mean `{want}`? the block tags are `state`, `exec`, `fn`, `types`, `before`, `ai:intent`, `route:METHOD PATH`, `command:NAME`, `native:NAME`, `html:NAME` and `test:NAME`")),
            );
        }
        return;
    }
    // content = after the fence line, before the closing fence line
    let block = &src[start..end];
    let first_nl = match block.find('\n') {
        Some(p) => p + 1,
        None => return,
    };
    let mut content_end = end;
    let last_line_start = block.trim_end_matches(['\n', '\r']).rfind('\n').map(|p| p + 1).unwrap_or(0);
    let last = block[last_line_start..].trim();
    if last_line_start >= first_nl && (last.starts_with("```") || last.starts_with("~~~")) {
        content_end = start + last_line_start;
    }
    let content_start = start + first_nl;
    if content_start > content_end {
        return;
    }
    let lines = lines_of(src, content_start, content_end);
    let span = Span { start, len: first_nl.saturating_sub(1).max(1) };

    if kind == "state" {
        for (o, l) in &lines {
            let l = strip_comment(l);
            if l.is_empty() {
                continue;
            }
            match parse_state(l, *o) {
                Ok(s) => prog.states.push(s),
                Err(d) => diags.push(d),
            }
        }
    } else if kind == "types" {
        let mut bp = BP { lines: &lines, src, cur: 0, diags, for_seq: 0, failed };
        bp.type_decls(prog);
    } else if kind == "fn" {
        let mut bp = BP { lines: &lines, src, cur: 0, diags, for_seq: 0, failed };
        bp.functions(prog);
    } else if kind == "exec" {
        prog.exec_seen = true;
        let mut bp = BP { lines: &lines, src, cur: 0, diags, for_seq: 0, failed };
        prog.exec.extend(bp.stmts());
    } else if kind == "before" {
        let mut bp = BP { lines: &lines, src, cur: 0, diags, for_seq: 0, failed };
        let body = bp.stmts();
        prog.before.push(BeforeBlock { body, span });
    } else if let Some(method) = kind.strip_prefix("route:") {
        let path: &'a str = fence_line.trim_start().trim_start_matches(['`', '~']).split_whitespace().nth(1).unwrap_or("");
        if !["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&method) {
            diags.push(err("E0170", format!("unknown HTTP method `{method}`"), start, first_nl));
            return;
        }
        if !path.starts_with('/') {
            diags.push(err("E0171", "route path must start with `/`, e.g. ```route:GET /items/:id", start, first_nl));
            return;
        }
        // An optional third token names the function that answers this route,
        // so a library's handler can be mounted from the file that serves it.
        let words: Vec<&str> = fence_line.trim_start().trim_start_matches(['`', '~']).split_whitespace().collect();
        let handler = match words.len() {
            2 => None,
            3 => {
                let h = words[2];
                if !h.split('.').all(is_ident) {
                    diags.push(err("E0172", format!("invalid route handler `{h}`"), start, first_nl));
                    return;
                }
                Some(h)
            }
            _ => {
                diags.push(err("E0172", "a route takes a method, a path, and at most a handler name", start, first_nl));
                return;
            }
        };
        let mut bp = BP { lines: &lines, src, cur: 0, diags, for_seq: 0, failed };
        let body = bp.stmts();
        prog.routes.push(RouteBlock { method, path, handler, body, span });
    } else if let Some(name) = kind.strip_prefix("command:") {
        if !is_ident(name) {
            diags.push(err("E0110", format!("invalid command name `{name}`"), start, first_nl));
            return;
        }
        let mut bp = BP { lines: &lines, src, cur: 0, diags, for_seq: 0, failed };
        let body = bp.stmts();
        prog.commands.push(CommandBlock { name, body, span });
    } else if let Some(name) = kind.strip_prefix("html:") {
        // Indentation is the nesting, so the trimmed `lines_of` list is not
        // usable here: keep the leading whitespace and the byte offset.
        if !is_ident(name) {
            diags.push(err("E0110", format!("invalid html template name `{name}`"), start, first_nl));
            return;
        }
        if prog.html.iter().any(|t| t.name == name) {
            diags.push(err("E0252", format!("`html:{name}` is defined twice"), start, first_nl));
            return;
        }
        let mut tlines: Vec<crate::html::Line<'a>> = Vec::new();
        let mut off = content_start;
        for raw in src[content_start..content_end].split_inclusive('\n') {
            let body = raw.trim_end_matches(['\n', '\r']).trim_end();
            if !body.trim().is_empty() {
                let indent = body.len() - body.trim_start().len();
                tlines.push((&src[off + indent..off + body.len()], indent, off + indent));
            }
            off += raw.len();
        }
        if tlines.is_empty() {
            diags.push(err("E0251", format!("`html:{name}` block is empty"), start, first_nl));
            return;
        }
        match crate::html::compile(&tlines) {
            Ok(nodes) => prog.html.push(HtmlTemplate { name, nodes, span }),
            Err(m) => diags.push(err("E0253", format!("`html:{name}`: {m}"), start, first_nl)),
        }
    } else if let Some(name) = kind.strip_prefix("test:") {
        // A test's name is one word, like a command's: the report prints it, and
        // a name with a space in it would need a second rule for where it ends.
        if !is_ident(name) {
            diags.push(
                err("E0174", format!("invalid test name `{name}`"), start, first_nl)
                    .help("name a test with letters, digits and underscores, starting with a letter: ```test:adds_two_numbers"),
            );
            return;
        }
        if prog.tests.iter().any(|t| t.name == name) {
            diags.push(
                err("E0176", format!("`test:{name}` is defined twice"), start, first_nl)
                    .help("two tests in one file cannot carry the same name: rename one, or move it to another file"),
            );
            return;
        }
        if lines.is_empty() {
            diags.push(
                err("E0175", format!("`test:{name}` block is empty"), start, first_nl)
                    .help("a test needs at least one statement, or it proves nothing"),
            );
            return;
        }
        let mut bp = BP { lines: &lines, src, cur: 0, diags, for_seq: 0, failed };
        let body = bp.stmts();
        prog.tests.push(TestBlock { name, body, span });
    } else if let Some(name) = kind.strip_prefix("native:") {
        if !is_ident(name) {
            diags.push(err("E0110", format!("invalid native name `{name}`"), start, first_nl));
            return;
        }
        parse_native(name, &lines, span, prog, diags);
    } else {
        parse_intent(&lines, span, prog, diags);
    }
}

fn split_kv(l: &str) -> Option<(&str, &str, usize)> {
    let p = l.find(':')?;
    let key = l[..p].trim();
    let rest = &l[p + 1..];
    let lead = rest.len() - rest.trim_start().len();
    Some((key, rest.trim(), p + 1 + lead))
}

fn parse_state<'a>(l: &'a str, o: usize) -> Result<StateDeclaration<'a>, Diagnostic> {
    let l = l.strip_suffix(';').unwrap_or(l).trim_end();
    let (name, rest, rest_off) = split_kv(l).ok_or_else(|| err("E0120", "expected `name: type = value;`", o, l.len()))?;
    if !is_ident(name) {
        return Err(err("E0120", format!("invalid state name `{name}`"), o, name.len().max(1)));
    }
    let eq = rest.find('=').ok_or_else(|| err("E0120", "state declaration needs an initial value: `name: type = value;`", o, l.len()))?;
    let ty_s = rest[..eq].trim();
    let ty = Type::parse(ty_s).filter(|t| *t != Type::Void).ok_or_else(|| {
        err("E0121", format!("unknown type `{ty_s}`"), o + rest_off, ty_s.len().max(1)).help("types: number, float, string, boolean, list")
    })?;
    let val = &rest[eq + 1..];
    let lead = val.len() - val.trim_start().len();
    let init = parse_expr(val.trim(), o + rest_off + eq + 1 + lead)?;
    Ok(StateDeclaration { name, ty, init, span: Span { start: o, len: l.len() } })
}

mod block;
use block::BP;

fn parse_native<'a>(name: &'a str, lines: &[Line<'a>], span: Span, prog: &mut Program<'a>, diags: &mut Vec<Diagnostic>) {
    let (mut lib, mut symbol, mut params, mut ret) = (None, None, Vec::new(), Type::Void);
    for (o, l) in lines {
        let l = strip_comment(l);
        if l.is_empty() {
            continue;
        }
        match split_kv(l) {
            Some(("lib", v, _)) => lib = Some(v),
            Some(("symbol", v, _)) => symbol = Some(v),
            Some(("sig", v, ro)) => {
                // (number, float) -> float
                let parsed = (|| {
                    let (a, r) = v.split_once("->")?;
                    let a = a.trim().strip_prefix('(')?.strip_suffix(')')?;
                    let mut ps = Vec::new();
                    for p in a.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                        ps.push(Type::parse(p).filter(|t| *t != Type::Void)?);
                    }
                    Some((ps, Type::parse(r.trim())?))
                })();
                match parsed {
                    Some((p, r)) => {
                        params = p;
                        ret = r;
                    }
                    None => diags.push(err("E0140", "signature must look like `(number, float) -> float`", o + ro, v.len().max(1))),
                }
            }
            _ => diags.push(err("E0141", "unknown native field; expected lib, symbol or sig", *o, l.len())),
        }
    }
    match (lib, symbol) {
        (Some(lib), Some(symbol)) => prog.natives.push(NativeBridge { name, lib, symbol, params, ret, span }),
        _ => diags.push(err("E0142", "native block needs both `lib:` and `symbol:`", span.start, span.len)),
    }
}

fn parse_intent<'a>(lines: &[Line<'a>], span: Span, prog: &mut Program<'a>, diags: &mut Vec<Diagnostic>) {
    let (mut name, mut params, mut output, mut prompt, mut fallback) = (None, Vec::new(), None, None, None);
    for (o, l) in lines {
        let l = strip_comment(l);
        if l.is_empty() {
            continue;
        }
        match split_kv(l) {
            Some(("name", v, _)) if is_ident(v) => name = Some(v),
            Some(("name", v, ro)) => diags.push(err("E0110", format!("invalid intent name `{v}`"), o + ro, v.len().max(1))),
            Some(("input", v, ro)) => match parse_params(v, o + ro) {
                Ok(p) => params = p,
                Err(d) => diags.push(d),
            },
            Some(("output", v, ro)) => match Type::parse(v).filter(|t| !matches!(t, Type::Void | Type::List | Type::Map | Type::Any)) {
                Some(t) => output = Some(t),
                None => diags.push(err("E0121", "intent output must be number, float, string or boolean", o + ro, v.len().max(1))),
            },
            Some(("prompt", v, _)) => prompt = Some(v),
            Some(("fallback", v, ro)) => match parse_expr(v, o + ro) {
                Ok(e) => fallback = Some(e),
                Err(d) => diags.push(d),
            },
            _ => diags.push(err("E0150", "unknown ai:intent field; expected name, input, output, prompt or fallback", *o, l.len())),
        }
    }
    match (name, output, prompt) {
        (Some(name), Some(output), Some(prompt)) => prog.intents.push(AiIntent { name, params, output, prompt, fallback, span }),
        _ => diags.push(err("E0151", "ai:intent needs `name:`, `output:` and `prompt:`", span.start, span.len)),
    }
}

fn parse_params(s: &str, off: usize) -> Result<Vec<(&str, Type)>, Diagnostic> {
    let mut v = Vec::new();
    if s.trim().is_empty() {
        return Ok(v);
    }
    let mut pos = 0;
    for part in s.split(',') {
        let lead = part.len() - part.trim_start().len();
        let t = part.trim();
        let at = off + pos + lead;
        let (n, ty) = t.split_once(':').ok_or_else(|| err("E0130", "parameter must look like `name: type`", at, t.len().max(1)))?;
        let (n, ty) = (n.trim(), ty.trim());
        if !is_ident(n) {
            return Err(err("E0130", format!("invalid parameter name `{n}`"), at, t.len().max(1)));
        }
        let ty = Type::parse(ty).filter(|t| *t != Type::Void).ok_or_else(|| err("E0121", format!("unknown type `{ty}`"), at, t.len().max(1)))?;
        v.push((n, ty));
        pos += part.len() + 1;
    }
    Ok(v)
}

