//! `html:NAME` templates: Pug-style indentation templating that renders to a
//! string.
//!
//! Everything about the template language lives in this module. The rest of the
//! compiler only registers it: the parser hands the block's raw lines here
//! (`compile`), the checker type-checks the interpolations (`holes`), and the
//! interpreter walks the compiled nodes (`render`). No existing syntax,
//! checking rule or runtime behaviour changes because this module exists.
//!
//! ```html:page
//! doctype html
//! html
//!   body
//!     h1#title.big Hello {{ name }}
//!     a(href="/item/{{ id }}") open
//!     | total: {{ total }}
//! ```
//!
//! Nesting comes from indentation. A line with text after the tag is a leaf.
//! `| text` is literal text at the current level, `// note` is dropped, and
//! `{{ expr }}` inserts an escaped value while `{{! expr }}` inserts it raw.

use crate::ast::Expr;
use crate::expr::parse_expr;
use crate::value::Value;

/// Elements that never take a closing tag.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
];

/// Escape a value for HTML text and attribute positions. Interpolated values
/// and literal template text both go through this; `{{! expr }}` is the only
/// way to insert something unescaped.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub enum Piece<'a> {
    Lit(&'a str),
    /// `{{ expr }}` when `raw` is false, `{{! expr }}` when it is true.
    Hole { expr: Expr<'a>, raw: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attr<'a> {
    pub name: &'a str,
    /// `None` for a bare boolean attribute such as `disabled`.
    pub value: Option<Vec<Piece<'a>>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node<'a> {
    Doctype,
    Text(Vec<Piece<'a>>),
    /// `if <cond>` with its children indented under it, and an optional
    /// sibling `else` at the same indentation.
    If {
        cond: Expr<'a>,
        then: Vec<Node<'a>>,
        els: Vec<Node<'a>>,
    },
    /// `for name in list` with its children indented under it. The expression
    /// must be a list, and `name` is bound to one element per iteration for the
    /// body only, so a hole inside the body reads the element, not a global.
    For {
        var: &'a str,
        iter: Expr<'a>,
        body: Vec<Node<'a>>,
    },
    Element {
        tag: &'a str,
        id: Option<&'a str>,
        classes: Vec<&'a str>,
        attrs: Vec<Attr<'a>>,
        children: Vec<Node<'a>>,
    },
}

/// One source line: text with its indentation removed, its indentation width,
/// and the byte offset of the text in the file (for diagnostics).
pub type Line<'a> = (&'a str, usize, usize);

/// Deepest template nesting allowed. Indentation is the nesting, so the depth is
/// a number the source carries without the source being long, and the compiler
/// recurses once per level: before this cap, a template nested about 1,644
/// levels deep overflowed an 8 MiB stack in the parse stage and aborted the
/// process (407 levels did it on 2 MiB). 64 is the same order as the parser's
/// block cap, and a page nested deeper than that is one a person cannot read.
pub const MAX_TEMPLATE_DEPTH: usize = 64;

/// Compile the raw lines of an `html:NAME` block into nodes. Every syntax
/// error is reported here, at parse time, not at render time.
pub fn compile<'a>(lines: &[Line<'a>]) -> Result<Vec<Node<'a>>, String> {
    let mut i = 0;
    let nodes = block(lines, &mut i, 0, 0)?;
    if i < lines.len() {
        let (text, _, _) = lines[i];
        return Err(format!("`{text}` is indented less than the line before it"));
    }
    Ok(nodes)
}

fn block<'a>(lines: &[Line<'a>], i: &mut usize, min_indent: usize, depth: usize) -> Result<Vec<Node<'a>>, String> {
    if *i >= lines.len() {
        return Ok(Vec::new());
    }
    if depth >= MAX_TEMPLATE_DEPTH {
        let line = lines.get(*i).map(|l| l.0.trim()).unwrap_or("this line");
        return Err(format!(
            "a template nests at most {MAX_TEMPLATE_DEPTH} levels, and `{line}` is deeper: indentation is the nesting, \
             so render the inner part from the program with a second `html:NAME` block"
        ));
    }
    let mut out: Vec<Node<'a>> = Vec::new();
    // Every line in one block sits at the same indentation; anything else is a
    // mistake worth reporting, not something to guess at.
    let mut level: Option<usize> = None;
    while *i < lines.len() {
        let (text, indent, off) = lines[*i];
        if indent < min_indent {
            break;
        }
        match level {
            None => level = Some(indent),
            Some(l) if l != indent => {
                return Err(format!("`{}` is indented {indent}, but the lines around it are indented {l}", text.trim()));
            }
            Some(_) => {}
        }
        *i += 1;
        let line = text.trim();
        if line.starts_with("//") {
            continue;
        }
        if line == "doctype html" || line == "doctype" {
            out.push(Node::Doctype);
            continue;
        }
        if let Some(rest) = line.strip_prefix("| ") {
            out.push(Node::Text(pieces(rest, off)?));
            continue;
        }
        if let Some(rest) = line.strip_prefix("if ") {
            let cond_text = rest.trim();
            if cond_text.is_empty() {
                return Err("`if` in a template needs a condition: `if cond`".to_string());
            }
            let skip = 3 + (rest.len() - rest.trim_start().len());
            let cond = parse_expr(cond_text, off + skip)
                .map_err(|d| format!("in `if {cond_text}`: {}", d.message))?;
            let then = block(lines, i, indent + 1, depth + 1)?;
            let mut els = Vec::new();
            if let Some((t2, ind2, _)) = lines.get(*i) {
                if *ind2 == indent && t2.trim() == "else" {
                    *i += 1;
                    els = block(lines, i, indent + 1, depth + 1)?;
                }
            }
            out.push(Node::If { cond, then, els });
            continue;
        }
        if let Some(after_for) = line.strip_prefix("for ") {
            let Some(p) = after_for.find(" in ") else {
                return Err(format!("`{line}` needs `for name in list`"));
            };
            let var = after_for[..p].trim();
            if var.is_empty()
                || var.as_bytes().iter().any(|&b| !is_name_byte(b))
                || var.as_bytes()[0].is_ascii_digit()
            {
                return Err(format!("`{var}` is not a name a template `for` can bind"));
            }
            let after_in = &after_for[p + 4..];
            let lead = after_in.len() - after_in.trim_start().len();
            let iter_text = after_in.trim();
            if iter_text.is_empty() {
                return Err("`for name in list` needs a list after `in`".to_string());
            }
            let iter_off = off + 4 + p + 4 + lead;
            let iter = parse_expr(iter_text, iter_off)
                .map_err(|d| format!("in `for {var} in {iter_text}`: {}", d.message))?;
            let body = block(lines, i, indent + 1, depth + 1)?;
            if body.is_empty() {
                return Err(format!("`for {var} in {iter_text}` has no body: indent its children under it"));
            }
            out.push(Node::For { var, iter, body });
            continue;
        }
        let el = parse_element(line, off)?;
        let children = block(lines, i, indent + 1, depth + 1)?;
        if !children.is_empty() && VOID.contains(&el.tag) {
            return Err(format!("`{}` cannot have children", el.tag));
        }
        let mut kids = Vec::new();
        if let Some(t) = el.text {
            kids.push(Node::Text(t));
        }
        kids.extend(children);
        out.push(Node::Element { tag: el.tag, id: el.id, classes: el.classes, attrs: el.attrs, children: kids });
    }
    Ok(out)
}

struct El<'a> {
    tag: &'a str,
    id: Option<&'a str>,
    classes: Vec<&'a str>,
    attrs: Vec<Attr<'a>>,
    text: Option<Vec<Piece<'a>>>,
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

fn parse_element<'a>(line: &'a str, off: usize) -> Result<El<'a>, String> {
    let b = line.as_bytes();
    if b.is_empty() || !b[0].is_ascii_alphabetic() {
        return Err(format!("`{line}` does not start with an element name (use `| text` for bare text)"));
    }
    let mut i = 0;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-') {
        i += 1;
    }
    let tag = &line[..i];
    let mut id = None;
    let mut classes = Vec::new();
    while matches!(b.get(i).copied(), Some(b'.') | Some(b'#')) {
        let dot = b[i] == b'.';
        let start = i + 1;
        let mut j = start;
        while j < b.len() && is_name_byte(b[j]) {
            j += 1;
        }
        if j == start {
            return Err(format!("empty {} name in `{line}`", if dot { "class" } else { "id" }));
        }
        if dot {
            classes.push(&line[start..j]);
        } else if id.is_some() {
            return Err(format!("two ids on one element in `{line}`"));
        } else {
            id = Some(&line[start..j]);
        }
        i = j;
    }
    let (attrs, rest) = parse_attrs(&line[i..], off + i)?;
    let text = if rest.trim().is_empty() {
        None
    } else {
        let lead = rest.len() - rest.trim_start().len();
        Some(pieces(rest.trim_start(), off + i + lead)?)
    };
    Ok(El { tag, id, classes, attrs, text })
}

/// Read an optional `(key="value" flag)` list; returns the attributes and what
/// follows the closing paren.
fn parse_attrs<'a>(rest: &'a str, off: usize) -> Result<(Vec<Attr<'a>>, &'a str), String> {
    if !rest.starts_with('(') {
        return Ok((Vec::new(), rest));
    }
    let b = rest.as_bytes();
    let mut quote: Option<u8> = None;
    // A `{{ ... }}` hole may hold a string literal, and its quote is not the
    // quote that ends the attribute value (#36).
    let mut hole = false;
    let mut close = None;
    for (i, &c) in b.iter().enumerate().skip(1) {
        if !hole && c == b'{' && b.get(i + 1) == Some(&b'{') {
            hole = true;
            continue;
        }
        if hole {
            if c == b'}' && b.get(i + 1) == Some(&b'}') {
                hole = false;
            }
            continue;
        }
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == b'"' || c == b'\'' => quote = Some(c),
            None if c == b')' => {
                close = Some(i);
                break;
            }
            None => {}
        }
    }
    let Some(end) = close else {
        return Err("unclosed `(` in an attribute list".to_string());
    };
    let inner = &rest[1..end];
    let mut attrs = Vec::new();
    let ib = inner.as_bytes();
    let mut i = 0;
    while i < ib.len() {
        // commas are optional separators, as in Pug: `a(href="/x", id="y")`
        while i < ib.len() && (ib[i].is_ascii_whitespace() || ib[i] == b',') {
            i += 1;
        }
        if i >= ib.len() {
            break;
        }
        let ks = i;
        while i < ib.len() && ib[i] != b'=' && !ib[i].is_ascii_whitespace() {
            i += 1;
        }
        let name = &inner[ks..i];
        if name.is_empty() {
            return Err("empty attribute name".to_string());
        }
        if i < ib.len() && ib[i] == b'=' {
            i += 1;
            if i < ib.len() && (ib[i] == b'"' || ib[i] == b'\'') {
                let q = ib[i];
                i += 1;
                let vs = i;
                let mut hole = false;
                while i < ib.len() {
                    if !hole && ib[i] == b'{' && ib.get(i + 1) == Some(&b'{') {
                        hole = true;
                        i += 2;
                        continue;
                    }
                    if hole && ib[i] == b'}' && ib.get(i + 1) == Some(&b'}') {
                        hole = false;
                        i += 2;
                        continue;
                    }
                    // Inside a hole the value ends at `}}`, not at a quote:
                    // `data-id="{{ get(p, "id") }}"` is one value (#36).
                    if !hole && ib[i] == q {
                        break;
                    }
                    i += 1;
                }
                if i >= ib.len() {
                    return Err(format!("unclosed quote in the value of `{name}`"));
                }
                let value = &inner[vs..i];
                i += 1;
                attrs.push(Attr { name, value: Some(pieces(value, off + 1 + vs)?) });
            } else {
                let vs = i;
                while i < ib.len() && !ib[i].is_ascii_whitespace() {
                    i += 1;
                }
                let value = &inner[vs..i];
                attrs.push(Attr { name, value: Some(pieces(value, off + 1 + vs)?) });
            }
        } else {
            attrs.push(Attr { name, value: None });
        }
    }
    Ok((attrs, &rest[end + 1..]))
}

/// Split literal text into pieces at `{{ ... }}` / `{{! ... }}`.
fn pieces<'a>(text: &'a str, off: usize) -> Result<Vec<Piece<'a>>, String> {
    let mut out = Vec::new();
    let mut rest = text;
    let mut base = off;
    while let Some(p) = rest.find("{{") {
        if p > 0 {
            out.push(Piece::Lit(&rest[..p]));
        }
        let after = &rest[p + 2..];
        let Some(q) = after.find("}}") else {
            return Err("unclosed `{{` in a template: write `{{ expr }}` or `{{! expr }}`".to_string());
        };
        let mut inner = &after[..q];
        let mut raw = false;
        if let Some(r) = inner.strip_prefix('!') {
            raw = true;
            inner = r;
        }
        let skipped = after[..q].len() - inner.len() + (inner.len() - inner.trim_start().len());
        let inner = inner.trim();
        if inner.is_empty() {
            return Err("empty `{{ }}` interpolation".to_string());
        }
        let expr = parse_expr(inner, base + p + 2 + skipped)
            .map_err(|d| format!("in `{{{{ {inner} }}}}`: {}", d.message))?;
        out.push(Piece::Hole { expr, raw });
        rest = &after[q + 2..];
        base += p + 2 + q + 2;
    }
    if !rest.is_empty() {
        out.push(Piece::Lit(rest));
    }
    Ok(out)
}

/// One piece of a compiled template, in output order: literal text that is
/// already escaped, or a place where a value goes (`raw` for `{{! expr }}`).
///
/// Backends that do not run the interpreter (the Cranelift and C backends)
/// render a template by concatenating these, so the same template produces the
/// same bytes on every path.
#[derive(Debug, Clone, PartialEq)]
pub enum Seg {
    Lit(String),
    Hole { raw: bool },
}

/// One expression a template evaluates, with the names an enclosing template
/// `for` binds for it, outermost first.
#[derive(Debug, Clone, PartialEq)]
pub struct Site<'a, 'b> {
    pub expr: &'b Expr<'a>,
    pub raw: bool,
    pub binds: Vec<&'a str>,
}

/// One instruction of a template's plan.
///
/// A flat list, not a tree: a backend walks it once, and a jump target is an
/// index into the same list. `render` interprets these, so the interpreter and
/// the native backends read the same instructions.
#[derive(Debug, Clone, PartialEq)]
pub enum Op<'a> {
    /// Text that is already escaped.
    Lit(String),
    /// Append the value of `sites()[site]`, escaped or raw as that site says.
    Hole { site: usize },
    /// Evaluate `sites()[site]` as a condition: fall through when it is true,
    /// jump to `target` when it is false.
    JumpIfFalse { site: usize, target: usize },
    Jump(usize),
    /// Start a loop over the list at `sites()[site]`, binding `var`. Jumps to
    /// `end` when the list is empty.
    Iter { site: usize, var: &'a str, end: usize },
    /// Advance the innermost loop named `var`: jump back to `start` while items
    /// remain, otherwise fall through and drop the loop's binding.
    Next { var: &'a str, start: usize },
}

/// Compile a template to instructions and the expressions they evaluate.
///
/// This is the one traversal. `render` runs the instructions, the checker reads
/// `sites`, and the native backends emit them, so the three cannot drift apart
/// in hole order, escaping or nesting.
pub fn program<'a, 'b>(nodes: &'b [Node<'a>]) -> (Vec<Op<'a>>, Vec<Site<'a, 'b>>) {
    let mut em = Emitter { ops: Vec::new(), sites: Vec::new(), binds: Vec::new() };
    em.nodes(nodes);
    (em.ops, em.sites)
}

/// Every expression a template evaluates, in the order `render` reaches them,
/// with whether it inserts its value unescaped and which `for` names are bound
/// for it. The checker type-checks these in the scope where `html("...")` is
/// called; the backends render them.
pub fn sites<'a, 'b>(nodes: &'b [Node<'a>]) -> Vec<Site<'a, 'b>> {
    program(nodes).1
}

/// The same list without the bindings: what the native backends need, since a
/// template with a `for` is refused there until the plan can loop.
pub fn holes<'a, 'b>(nodes: &'b [Node<'a>]) -> Vec<(&'b Expr<'a>, bool)> {
    sites(nodes).into_iter().map(|s| (s.expr, s.raw)).collect()
}

struct Emitter<'a, 'b> {
    ops: Vec<Op<'a>>,
    sites: Vec<Site<'a, 'b>>,
    binds: Vec<&'a str>,
}

impl<'a, 'b> Emitter<'a, 'b> {
    fn site(&mut self, expr: &'b Expr<'a>, raw: bool) -> usize {
        self.sites.push(Site { expr, raw, binds: self.binds.clone() });
        self.sites.len() - 1
    }

    /// One instruction per literal chunk, never merged with the one before it:
    /// a jump target is an op index, and merging would move the boundary the
    /// target was patched against (a closing tag swallowed into the `then`
    /// branch is exactly how that showed up).
    fn lit(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        self.ops.push(Op::Lit(text));
    }

    fn nodes(&mut self, nodes: &'b [Node<'a>]) {
        for n in nodes {
            self.node(n);
        }
    }

    fn node(&mut self, n: &'b Node<'a>) {
        match n {
            Node::Doctype => self.lit("<!doctype html>".to_string()),
            Node::Text(ps) => self.pieces(ps),
            Node::If { cond, then, els } => {
                let site = self.site(cond, false);
                let at = self.ops.len();
                self.ops.push(Op::JumpIfFalse { site, target: 0 });
                self.nodes(then);
                if els.is_empty() {
                    let here = self.ops.len();
                    self.ops[at] = Op::JumpIfFalse { site, target: here };
                } else {
                    let skip = self.ops.len();
                    self.ops.push(Op::Jump(0));
                    let els_at = self.ops.len();
                    self.nodes(els);
                    let end = self.ops.len();
                    self.ops[at] = Op::JumpIfFalse { site, target: els_at };
                    self.ops[skip] = Op::Jump(end);
                }
            }
            Node::For { var, iter, body } => {
                let site = self.site(iter, false);
                let at = self.ops.len();
                self.ops.push(Op::Iter { site, var, end: 0 });
                self.binds.push(var);
                let start = self.ops.len();
                self.nodes(body);
                self.ops.push(Op::Next { var, start });
                self.binds.pop();
                let end = self.ops.len();
                self.ops[at] = Op::Iter { site, var, end };
            }
            Node::Element { tag, id, classes, attrs, children } => {
                self.lit(format!("<{tag}"));
                if let Some(id) = id {
                    self.lit(format!(" id=\"{}\"", escape(id)));
                }
                if !classes.is_empty() {
                    self.lit(" class=\"".to_string());
                    for (k, c) in classes.iter().enumerate() {
                        if k > 0 {
                            self.lit(" ".to_string());
                        }
                        self.lit(escape(c));
                    }
                    self.lit("\"".to_string());
                }
                for a in attrs {
                    self.lit(format!(" {}", a.name));
                    if let Some(v) = &a.value {
                        self.lit("=\"".to_string());
                        self.pieces(v);
                        self.lit("\"".to_string());
                    }
                }
                self.lit(">".to_string());
                if !VOID.contains(tag) {
                    self.nodes(children);
                    self.lit(format!("</{tag}>"));
                }
            }
        }
    }

    fn pieces(&mut self, ps: &'b [Piece<'a>]) {
        for p in ps {
            match p {
                Piece::Lit(s) => self.lit(escape(s)),
                Piece::Hole { expr, raw } => {
                    let site = self.site(expr, *raw);
                    self.ops.push(Op::Hole { site });
                }
            }
        }
    }
}

/// Render a template with a closure that supplies hole values.
///
/// The closure returns the value itself, not its text: a condition needs a value
/// to branch on, and formatting it first would throw the type away. It also gets
/// the hole's `raw` flag and the names an enclosing template `for` binds, which
/// the caller evaluates in its own scope, so the template language never needs a
/// second evaluator.
pub fn render<'a, 'b, F>(nodes: &'b [Node<'a>], eval: &mut F) -> Result<String, String>
where
    F: FnMut(&'b Expr<'a>, bool, &[(&'a str, Value)]) -> Result<Value, String>,
{
    let (ops, sites) = program(nodes);
    run(&ops, &sites, eval)
}

/// One running loop: the name it binds, the list, and how far it has got.
struct Loop<'a> {
    var: &'a str,
    items: std::sync::Arc<Vec<Value>>,
    at: usize,
}

/// Run a compiled template. This is the definition of what a template renders:
/// the native backends emit these same instructions.
pub fn run<'a, 'b, F>(ops: &[Op<'a>], sites: &[Site<'a, 'b>], eval: &mut F) -> Result<String, String>
where
    F: FnMut(&'b Expr<'a>, bool, &[(&'a str, Value)]) -> Result<Value, String>,
{
    let mut out = String::new();
    let mut loops: Vec<Loop<'a>> = Vec::new();
    let mut pc = 0usize;
    while pc < ops.len() {
        match &ops[pc] {
            Op::Lit(text) => {
                out.push_str(text);
                pc += 1;
            }
            Op::Hole { site } => {
                let s = sites.get(*site).ok_or("template plan: hole site out of range")?;
                let v = eval(s.expr, s.raw, &bound(&loops))?;
                let text = v.display();
                if s.raw {
                    out.push_str(&text);
                } else {
                    out.push_str(&escape(&text));
                }
                pc += 1;
            }
            Op::JumpIfFalse { site, target } => {
                let s = sites.get(*site).ok_or("template plan: condition site out of range")?;
                let v = eval(s.expr, false, &bound(&loops))?;
                let Value::Bool(b) = v else {
                    return Err(
                        "a template `if` condition must be a boolean: `if x > 1`, not `if x`".to_string(),
                    );
                };
                pc = if b { pc + 1 } else { *target };
            }
            Op::Jump(target) => pc = *target,
            Op::Iter { site, var, end } => {
                let s = sites.get(*site).ok_or("template plan: loop site out of range")?;
                let v = eval(s.expr, false, &bound(&loops))?;
                let Value::List(items) = v else {
                    return Err(format!(
                        "a template `for` needs a list: `for {var} in items`, got {}",
                        v.type_name()
                    ));
                };
                if items.is_empty() {
                    pc = *end;
                } else {
                    loops.push(Loop { var, items, at: 0 });
                    pc += 1;
                }
            }
            Op::Next { var, start } => {
                let done = {
                    let Some(l) = loops.iter_mut().rev().find(|l| l.var == *var) else {
                        return Err("template plan: `for` ended without starting".to_string());
                    };
                    l.at += 1;
                    l.at >= l.items.len()
                };
                if done {
                    loops.pop();
                    pc += 1;
                } else {
                    pc = *start;
                }
            }
        }
    }
    Ok(out)
}

/// The names the running loops bind, outermost first, one value per name.
fn bound<'a>(loops: &[Loop<'a>]) -> Vec<(&'a str, Value)> {
    loops.iter().map(|l| (l.var, l.items[l.at].clone())).collect()
}

/// A template as a flat sequence of literal text and hole positions, for the
/// native backends. It is the op list without its control flow: a template that
/// branches or loops has no flat form, so it is refused by name rather than
/// rendered differently.
pub fn plan<'a, 'b>(nodes: &'b [Node<'a>]) -> Result<Vec<Seg>, String> {
    let (ops, sites) = program(nodes);
    let mut out = Vec::with_capacity(ops.len());
    for op in &ops {
        match op {
            Op::Lit(text) => out.push(Seg::Lit(text.clone())),
            Op::Hole { site } => {
                let s = sites.get(*site).ok_or("template plan: hole site out of range")?;
                out.push(Seg::Hole { raw: s.raw });
            }
            Op::JumpIfFalse { .. } | Op::Jump(_) | Op::Iter { .. } | Op::Next { .. } => {
                return Err(
                    "a template with `if` or `for` is rendered by the interpreter only for now: the native \n         backends cannot emit the branch or the loop yet".to_string(),
                )
            }
        }
    }
    Ok(out)
}
