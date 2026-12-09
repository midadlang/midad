//! The structure-aware program generator.
//!
//! The generator writes a Markdown program from the language's own grammar
//! instead of mutating bytes: frontmatter, fenced blocks, statements and
//! expressions are chosen and nested, so the parser, the checker and the
//! interpreter each see input that got past the stage before them. Byte-level
//! damage is one shape among many, because a truncated or half-edited file is
//! what a user actually sends.
//!
//! A case is a pure function of `(seed, index)`:
//!
//! ```text
//! midad-fuzz gen --seed 7 --index 1234
//! ```
//!
//! prints exactly the bytes the run generated, on any machine.

use crate::rng::{mix, Rng};

const IDENTS: &[&str] = &[
    "a",
    "b",
    "x",
    "xs",
    "m",
    "n",
    "s",
    "total",
    "item",
    "value",
    "result_1",
    "_tmp",
    "اسم",
    "عدد",
    "قيمة",
    "لائحة",
    "Ångström",
    "naïve",
    "名前",
    "x\u{200b}y",
    "very_long_identifier_name_that_goes_on_and_on_for_a_while",
    "A1",
    "_",
    // keywords: a program that uses them as names is a diagnostic, not a crash
    "if",
    "let",
    "fn",
    "self",
];

const TYPES: &[&str] = &[
    "number",
    "float",
    "string",
    "boolean",
    "list",
    "map",
    "any",
    "void",
    "Option<number>",
    "Result<string>",
    "number?",
    "string?",
    "list<number>",
    "map<string>",
    "nope",
    "عدد",
    "",
    "Number",
    "bool",
];

const BUILTIN_1: &[&str] = &[
    "len",
    "str",
    "int",
    "float",
    "trim",
    "upper",
    "lower",
    "abs",
    "is_some",
    "is_none",
    "is_ok",
    "is_err",
    "unwrap",
    "keys",
    "values",
    "sort",
    "type_of",
    "int.parse",
    "float.parse",
    "time.iso",
    "time.date",
    "is_null",
    "chars",
    "json.parse",
    "json.stringify",
    "unknown_builtin",
];

const BUILTIN_2: &[&str] = &[
    "split",
    "contains",
    "at",
    "get",
    "has",
    "push",
    "put",
    "del",
    "unwrap_or",
    "int_or",
    "float_or",
    "time.parse",
    "time.add_days",
    "json.at",
    "starts_with",
    "ends_with",
    "replace",
    "index_of",
    "idiv",
    "min",
    "max",
    "join",
];

const BUILTIN_3: &[&str] = &["set_at", "remove_at", "respond", "insert_at"];

const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "get", "TRACE", ""];

const PATHS: &[&str] = &[
    "/",
    "/x",
    "/x/:id",
    "/items/:id/parts/:part",
    "/static/*rest",
    "no-slash",
    "/%2e%2e/",
    "/ال",
    "",
];

const TAGS: &[&str] = &[
    "div",
    "span",
    "p",
    "li",
    "ul",
    "h1",
    "a",
    "img",
    "br",
    "input",
    "x-element",
];

const TEMPLATE_TEXT: &[&str] = &[
    "hello",
    "  spaced  ",
    "a < b & c",
    "نص عربي",
    "{{ name }}",
    "{{! raw }}",
    "{{ }}",
    "{{ unbalanced",
    "{{ a + b }}",
    "{{ x ? y : z }}",
    "🚀",
    "",
];

/// A markdown paragraph, table or comment: prose that the block splitter has to
/// walk past.
const PROSE: &[&str] = &[
    "# Heading\n\nA paragraph with `inline code` and a [link](https://example.com).\n\n",
    "| a | b |\n| --- | --- |\n| 1 | 2 |\n\n",
    "<!-- an html comment -->\n\n",
    "```json\n{\"a\": 1}\n```\n\n",
    "```bash\nmidad run prog.md\n```\n\n",
    "Text with a fence opener inline: ```\n\n",
    "~~~\nplain fence\n~~~\n\n",
    "> quote\n\n- list\n- list\n\n",
    "نص عربي مع **تنسيق**.\n\n",
];

/// The characters sprinkled into an otherwise well-formed program: combining
/// marks, a right-to-left mark, a zero-width joiner, an astral emoji, a lone
/// surrogate escape written as text, and the usual punctuation.
const NOISE: &[&str] = &[
    "\u{0301}", "\u{200f}", "\u{200d}", "\u{feff}", "🚀", "名", "ع", "\u{0}", "\t", "\r", "\"",
    "'", "`", "{", "}", "[", "]", "(", ")", "\\", "/", "*", ":", ";", ",", "=", "<", ">", "!", "&",
    "|", "~", "^", "%", "$", "#", "@", "\n", " ",
];

/// One generated case.
pub struct Case {
    /// The exact bytes of the program.
    pub source: String,
    /// What shape the generator picked, for the failure report.
    pub shape: &'static str,
}

/// The program for `(seed, index)`.
pub fn program(seed: u64, index: u64) -> Case {
    let mut r = Rng::new(mix(seed, index));
    // A few shapes are not programs at all: junk bytes, an empty file, a file
    // that is nothing but a fence. Those are the cheapest parser cases and they
    // still have to answer with a diagnostic.
    if r.chance(4) {
        return Case {
            source: junk(&mut r),
            shape: "junk",
        };
    }
    if r.chance(3) {
        return Case {
            source: deep_template(&mut r),
            shape: "template-depth",
        };
    }
    if r.chance(6) {
        return Case {
            source: nasty_frontmatter(&mut r),
            shape: "frontmatter-yaml",
        };
    }
    if r.chance(4) {
        return Case {
            source: nasty_markdown(&mut r),
            shape: "markdown",
        };
    }
    if r.chance(10) {
        return Case {
            source: extern_program(&mut r),
            shape: "extern",
        };
    }
    // Most of the interpreter's surface is only reached by a program that type
    // checks, and a generator that only ever exercises the parser would look
    // busy and test nothing. So a share of the cases are well typed on purpose,
    // and a smaller share are a well-typed program with one thing knocked out,
    // which is the shape that gets furthest into the checker before it fails.
    if r.chance(45) {
        let src = valid_program(&mut r);
        if r.chance(25) {
            return Case {
                source: damage(&mut r, &src),
                shape: "near-valid",
            };
        }
        return Case {
            source: src,
            shape: "valid",
        };
    }
    let mut src = String::new();
    let mut shape = "program";
    if r.chance(12) {
        // frontmatter variants are a fifth of the interesting surface
        shape = "frontmatter";
    }
    src.push_str(&frontmatter(&mut r));
    let blocks = r.between(1, 5);
    for i in 0..blocks {
        if i > 0 && r.chance(35) {
            src.push_str(r.pick(PROSE));
        }
        src.push_str(&block(&mut r));
    }
    if r.chance(15) {
        src.push_str(r.pick(PROSE));
    }
    if r.chance(18) {
        src = truncate(&mut r, &src);
        shape = "truncated";
    }
    if r.chance(12) {
        src = sprinkle(&mut r, &src);
        shape = "noise";
    }
    if r.chance(6) {
        // one block of the program with a byte knocked out of it
        src = damage(&mut r, &src);
        shape = "damaged";
    }
    Case { source: src, shape }
}


/// A program that declares `extern "C"` functions and calls one.
///
/// The declaration needs the `ffi` grant keyed by the symbol, and a declaration
/// nothing calls links fine, so the call is what makes the C backend's build fail
/// at the link step, which is the refusal the harness asserts. A share of these
/// carry the shapes the checker must refuse: a string in either direction, and an
/// `as` without a quoted symbol.
fn extern_program(r: &mut Rng) -> String {
    let types = ["number", "float", "boolean"];
    let refused = r.chance(30);
    let decls = r.between(1, 3);
    let mut block = String::new();
    let mut grants: Vec<String> = Vec::new();
    let mut call = String::new();
    for i in 0..decls {
        let name = format!("mx_{}{}", ident(r), i);
        let symbol = if r.chance(30) { format!("{name}_c") } else { name.clone() };
        let mut params: Vec<String> = Vec::new();
        let mut ptypes: Vec<&'static str> = Vec::new();
        for k in 0..r.between(1, 3) {
            let t = if refused && i == 0 && k == 0 { "string" } else { r.pick(&types) };
            ptypes.push(t);
            params.push(format!("p{k}: {t}"));
        }
        let ret = if refused && i == 0 {
            "string"
        } else if r.chance(20) {
            ""
        } else {
            r.pick(&types)
        };
        let as_clause = if symbol == name {
            String::new()
        } else if refused && r.chance(50) {
            format!(" as {symbol}")
        } else {
            format!(" as \"{symbol}\"")
        };
        let ret_clause = if ret.is_empty() {
            String::new()
        } else {
            format!(": {ret}")
        };
        block.push_str(&format!(
            "extern \"C\" fn {name}({}){ret_clause}{as_clause};\n",
            params.join(", ")
        ));
        grants.push(format!("\"{symbol}\""));
        if i == 0 && !refused {
            let args: Vec<&str> = ptypes
                .iter()
                .map(|t| match *t {
                    "float" => "1.5",
                    "boolean" => "true",
                    _ => "1",
                })
                .collect();
            call = format!("print(str({name}({})));\n", args.join(", "));
        }
    }
    format!(
        "---\nmidad: \"0.1\"\nmodule: fuzz\npermissions:\n  ffi: [{}]\n---\n\n```fn\n{block}```\n\n```exec\n{call}```\n",
        grants.join(", ")
    )
}

/// A template nested deeper than any hand-written page: indentation is the
/// nesting, so the depth is a number the source can carry without the source
/// being long. The parser's expression and block caps do not apply here.
fn deep_template(r: &mut Rng) -> String {
    let depth = r.between(20, 2_500);
    let step = match r.below(3) {
        0 => "  ",
        1 => " ",
        _ => "\t",
    };
    let mut tpl = String::new();
    for level in 0..depth {
        tpl.push_str(&step.repeat(level));
        match r.below(6) {
            0 => tpl.push_str("div\n"),
            1 => tpl.push_str("span {{ x }}\n"),
            2 => tpl.push_str("p text\n"),
            3 => tpl.push_str("ul\n"),
            4 => tpl.push_str("if x\n"),
            _ => tpl.push_str("li.item\n"),
        }
    }
    format!(
        "---\nmidad: \"0.1\"\nmodule: t\n---\n\n```html:deep\n{tpl}```\n\n```exec\nlet x = \"1\";\nprint(len(html(\"deep\")));\n```\n"
    )
}

/// Frontmatter shapes that only YAML can produce: an alias that points at
/// itself, a merge key, anchors multiplying each other, a flow collection
/// nested thousands deep, duplicate keys, and a key that is not a string.
fn nasty_frontmatter(r: &mut Rng) -> String {
    let mut yaml = String::from("midad: \"0.1\"\nmodule: t\n");
    match r.below(8) {
        0 => {
            let n = r.between(100, 20_000);
            yaml.push_str(&format!("x: {}{}\n", "[".repeat(n), "]".repeat(n)));
        }
        1 => yaml.push_str("a: &a [*a]\nb: *a\n"),
        2 => {
            let n = r.between(100, 8_000);
            yaml.push_str(&format!("x: {}1{}\n", "{a: ".repeat(n), "}".repeat(n)));
        }
        3 => {
            let levels = r.between(2, 9);
            for i in 0..levels {
                let items = vec![
                    if i == 0 {
                        "1".to_string()
                    } else {
                        format!("*a{}", i - 1)
                    };
                    10
                ]
                .join(",");
                yaml.push_str(&format!("a{i}: &a{i} [{items}]\n"));
            }
        }
        4 => yaml.push_str("<<: {a: 1}\nb: 1\nb: 2\n"),
        5 => yaml.push_str("midad: [1, 2]\nmodule: {a: b}\n"),
        6 => yaml.push_str("permissions: &p {net: [\"*\"]}\nstatic: *p\n"),
        _ => {
            let n = r.between(1_000, 60_000);
            yaml.push_str(&format!("k: \"{}\"\n", "a".repeat(n)));
        }
    }
    format!("---\n{yaml}---\n\n```exec\nprint(\"hi\");\n```\n")
}

/// Markdown the block splitter has to walk: a byte order mark, CRLF line ends,
/// fences inside fences, a fence that opens with four backticks, a paragraph
/// that never ends, and a single line tens of thousands of characters long.
fn nasty_markdown(r: &mut Rng) -> String {
    let mut src = String::new();
    if r.chance(30) {
        src.push('\u{feff}');
    }
    let nl = if r.chance(30) { "\r\n" } else { "\n" };
    src.push_str(&format!(
        "---{nl}midad: \"0.1\"{nl}module: t{nl}---{nl}{nl}"
    ));
    match r.below(6) {
        0 => src.push_str(&format!(
            "````exec{nl}print(\"a\");{nl}```{nl}print(\"b\");{nl}````{nl}"
        )),
        1 => src.push_str(&format!(
            "```exec{nl}print(\"{}\");{nl}```{nl}",
            "a".repeat(r.between(100, 40_000))
        )),
        2 => src.push_str(&format!(
            "```exec{nl}let x = {};{nl}print(str(x));{nl}```{nl}",
            vec!["1"; r.between(100, 20_000)].join(" + ")
        )),
        3 => src.push_str(&format!(
            "```fn{nl}function f() {{{nl}{}  return 1;{nl}}}{nl}```{nl}",
            "if (true) {\n".repeat(r.between(10, 500))
        )),
        4 => src.push_str(&format!(
            "{}{}",
            "> prose ".repeat(r.between(100, 5_000)),
            nl
        )),
        _ => src.push_str(&format!(
            "```exec{nl}{}{nl}```{nl}",
            "print(\"x\");\n".repeat(r.between(100, 20_000))
        )),
    }
    src
}

fn junk(r: &mut Rng) -> String {
    const ALPHABET: &[u8] = b"{}[]()\"'`:-+*/<>=!?.,\n\t #$%&|^~_0123456789abcxyzXYZ";
    let len = r.between(1, 300);
    let mut s = String::new();
    for _ in 0..len {
        let i = r.below(ALPHABET.len());
        let b = ALPHABET.get(i).copied().unwrap_or(b'x');
        s.push(char::from(b));
    }
    s
}

fn ident(r: &mut Rng) -> &'static str {
    // `pick` over a static table answers a `&'static str`, which is what the
    // AST borrows, so the generator never builds a name it has to keep alive.
    if r.chance(75) {
        let i = r.below(12);
        IDENTS.get(i).copied().unwrap_or("x")
    } else {
        let i = r.below(IDENTS.len());
        IDENTS.get(i).copied().unwrap_or("x")
    }
}

fn frontmatter(r: &mut Rng) -> String {
    if r.chance(12) {
        // no frontmatter at all
        return String::new();
    }
    let mut s = String::from("---\n");
    match r.below(10) {
        0 => s.push_str("midad: \"0.1\"\n"),
        1 => s.push_str("mdx: \"0.1\"\n"),
        2 => s.push_str("midad: \"0.2\"\n"),
        3 => s.push_str("midad: 0.1\n"),
        4 => s.push_str("version: \"0.1\"\n"),
        5 => s.push_str("midad: \"0.1\"\nmidad: \"0.2\"\n"),
        6 => s.push_str("midad: \"unterminated\n"),
        7 => s.push_str("\tmidad: \"0.1\"\n"),
        8 => {}
        _ => s.push_str("midad: \"0.1\"\n# comment\n"),
    }
    if r.chance(85) {
        s.push_str("module: ");
        s.push_str(if r.chance(15) { "اسم" } else { "fuzz" });
        s.push('\n');
    }
    if r.chance(20) {
        s.push_str("entry: ");
        s.push_str(ident(r));
        s.push('\n');
    }
    if r.chance(12) {
        s.push_str("persist: \"state.json\"\n");
    }
    if r.chance(10) {
        s.push_str("static: \"./public\"\n");
    }
    if r.chance(18) {
        s.push_str("imports:\n");
        for _ in 0..r.between(1, 3) {
            s.push_str("  - ");
            s.push_str(r.pick(&[
                "./lib.md",
                "lib.md",
                "../lib.md",
                "./missing.md",
                "/etc/passwd",
                "",
                "اسم.md",
            ]));
            s.push('\n');
        }
    }
    if r.chance(10) {
        s.push_str("dependencies:\n  lib: \"^1\"\n");
    }
    if r.chance(70) {
        s.push_str("permissions:\n");
        for grant in [
            "fs_read", "fs_write", "net", "env", "ffi", "db", "ai", "listen",
        ] {
            if r.chance(30) {
                s.push_str("  ");
                s.push_str(grant);
                s.push_str(": ");
                match r.below(6) {
                    0 => s.push_str("[]\n"),
                    1 => s.push_str("[\"*\"]\n"),
                    2 => s.push_str("[\"\"]\n"),
                    3 => s.push_str("[\"todos.json\", \"*.md\"]\n"),
                    4 => s.push_str("[\"127.0.0.1:0\"]\n"),
                    _ => s.push_str("\"not-a-list\"\n"),
                }
            }
        }
        if r.chance(8) {
            s.push_str("  nope: [\"x\"]\n");
        }
    }
    if r.chance(4) {
        // frontmatter that never closes
        return s;
    }
    s.push_str("---\n");
    s
}

fn block(r: &mut Rng) -> String {
    let fence = if r.chance(12) { "~~~" } else { "```" };
    let (info, body) = match r.below(20) {
        0..=3 => ("exec".to_string(), statements(r, 0)),
        4..=6 => {
            let name = ident(r);
            let params = (0..r.between(0, 3))
                .map(|_| format!("{}: {}", ident(r), r.pick(TYPES)))
                .collect::<Vec<_>>()
                .join(", ");
            let ret = if r.chance(40) {
                format!(": {}", r.pick(TYPES))
            } else {
                String::new()
            };
            let body = format!(
                "function {name}({params}){ret} {{\n{}}}\n",
                statements(r, 1)
            );
            ("fn".to_string(), body)
        }
        7 | 8 => ("state".to_string(), state_block(r)),
        9 => ("before".to_string(), statements(r, 0)),
        10 | 11 => {
            let info = format!("route:{} {}", r.pick(METHODS), r.pick(PATHS));
            let mut body = statements(r, 0);
            if r.chance(60) {
                body.push_str("return respond(200, {\"ok\": true});\n");
            }
            (info, body)
        }
        12 => (format!("command:{}", ident(r)), statements(r, 0)),
        13 | 14 => (format!("html:{}", ident(r)), html_template(r)),
        15 => ("types".to_string(), type_block(r)),
        16 => ("ai:intent".to_string(), "answer: number = 1\n".to_string()),
        17 => (format!("native:{}", ident(r)), statements(r, 0)),
        18 => {
            // a mistyped tag, a doc language, or no tag at all
            let info = r.pick(&[
                "fnx", "exe", "stats", "python", "json", "route", "html", "types:", "Fn", "",
            ]);
            (info.to_string(), statements(r, 0))
        }
        _ => ("exec".to_string(), statements(r, 0)),
    };
    let mut s = format!("{fence}{info}\n{body}");
    if !body.is_empty() && !body.ends_with('\n') {
        s.push('\n');
    }
    if r.chance(6) {
        // a fence that never closes
        return s;
    }
    s.push_str(fence);
    if r.chance(20) {
        s.push_str(" trailing words");
    }
    s.push_str("\n\n");
    s
}

fn state_block(r: &mut Rng) -> String {
    let mut s = String::new();
    for _ in 0..r.between(1, 4) {
        let name = ident(r);
        let ty = r.pick(TYPES);
        let init = expr(r, 1);
        if r.chance(10) {
            s.push_str(&format!("{name}: {ty}\n"));
        } else {
            s.push_str(&format!("{name}: {ty} = {init};\n"));
        }
    }
    s
}

fn type_block(r: &mut Rng) -> String {
    let name = ident(r);
    if r.chance(50) {
        format!("type {name} = {{\n  field: number,\n  other: string,\n}}\n")
    } else {
        format!("type {name} = number | string;\n")
    }
}

fn statements(r: &mut Rng, depth: usize) -> String {
    let mut out = String::new();
    let n = r.between(1, if depth == 0 { 5 } else { 3 });
    for _ in 0..n {
        stmt(r, depth, &mut out);
    }
    out
}

fn stmt(r: &mut Rng, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth + 1);
    let nested = depth < 3;
    match r.below(18) {
        0..=2 => {
            let t = if r.chance(45) {
                format!(": {}", r.pick(TYPES))
            } else {
                String::new()
            };
            let kw = if r.chance(20) { "const" } else { "let" };
            out.push_str(&format!("{pad}{kw} {}{} = {};\n", ident(r), t, expr(r, 0)));
        }
        3 => out.push_str(&format!("{pad}{} = {};\n", ident(r), expr(r, 0))),
        4 => out.push_str(&format!("{pad}print({});\n", expr(r, 0))),
        5 if nested => {
            out.push_str(&format!("{pad}if ({}) {{\n", expr(r, 0)));
            for _ in 0..r.between(1, 2) {
                stmt(r, depth + 1, out);
            }
            if r.chance(50) {
                out.push_str(&format!("{pad}}} else {{\n"));
                for _ in 0..r.between(1, 2) {
                    stmt(r, depth + 1, out);
                }
            }
            out.push_str(&format!("{pad}}}\n"));
        }
        6 if nested => {
            out.push_str(&format!(
                "{pad}if let Some({}) = {} {{\n",
                ident(r),
                expr(r, 0)
            ));
            for _ in 0..r.between(1, 2) {
                stmt(r, depth + 1, out);
            }
            out.push_str(&format!("{pad}}}\n"));
        }
        7 if nested => {
            out.push_str(&format!("{pad}while ({}) {{\n", expr(r, 0)));
            for _ in 0..r.between(1, 2) {
                stmt(r, depth + 1, out);
            }
            out.push_str(&format!("{pad}}}\n"));
        }
        8 if nested => {
            out.push_str(&format!("{pad}for {} in {} {{\n", ident(r), expr(r, 0)));
            for _ in 0..r.between(1, 2) {
                stmt(r, depth + 1, out);
            }
            out.push_str(&format!("{pad}}}\n"));
        }
        9 if nested => {
            out.push_str(&format!(
                "{pad}par {} in 0..{} with total {{\n",
                ident(r),
                r.between(0, 8)
            ));
            stmt(r, depth + 1, out);
            out.push_str(&format!("{pad}}}\n"));
        }
        10 => out.push_str(&format!("{pad}return {};\n", expr(r, 0))),
        11 => out.push_str(&format!("{pad}{}\n", r.pick(&["break;", "continue;"]))),
        12 => {
            let call = format!(
                "{}({});",
                r.pick(&["push", "sort", "set_at", "remove_at"]),
                expr(r, 0)
            );
            out.push_str(&format!("{pad}{call}\n"));
        }
        13 => out.push_str(&format!(
            "{pad}{} = put({}, \"k\", {});\n",
            ident(r),
            ident(r),
            expr(r, 0)
        )),
        14 => out.push_str(&format!("{pad}{}({});\n", ident(r), expr(r, 0))),
        15 => out.push_str(&format!("{pad}// a comment with unicode: مداد\n")),
        16 => out.push_str(&format!("{pad}{}\n", expr(r, 0))),
        _ => {
            let t = if r.chance(50) {
                format!(": {}", r.pick(TYPES))
            } else {
                String::new()
            };
            out.push_str(&format!("{pad}let {}{} = {};\n", ident(r), t, expr(r, 0)));
        }
    }
}

fn expr(r: &mut Rng, depth: usize) -> String {
    if depth >= 3 {
        return atom(r);
    }
    match r.below(18) {
        0..=4 => atom(r),
        5 => {
            let n = r.between(0, 4);
            let items: Vec<String> = (0..n).map(|_| expr(r, depth + 1)).collect();
            format!("[{}]", items.join(", "))
        }
        6 => {
            let n = r.between(0, 3);
            let items: Vec<String> = (0..n)
                .map(|i| format!("\"k{i}\": {}", expr(r, depth + 1)))
                .collect();
            format!("{{{}}}", items.join(", "))
        }
        7 => {
            const OPS: &[&str] = &[
                "+", "-", "*", "/", "%", "==", "!=", "<", "<=", ">", ">=", "&&", "||",
            ];
            format!(
                "({} {} {})",
                expr(r, depth + 1),
                r.pick(OPS),
                expr(r, depth + 1)
            )
        }
        8 => format!("-{}", expr(r, depth + 1)),
        9 => {
            let op = r.pick(&["not ", "!"]);
            format!("{op}{}", expr(r, depth + 1))
        }
        10 => format!("({})", expr(r, depth + 1)),
        11 => format!("{}({})", r.pick(BUILTIN_1), expr(r, depth + 1)),
        12 => format!(
            "{}({}, {})",
            r.pick(BUILTIN_2),
            expr(r, depth + 1),
            expr(r, depth + 1)
        ),
        13 => format!(
            "{}({}, {}, {})",
            r.pick(BUILTIN_3),
            expr(r, depth + 1),
            expr(r, depth + 1),
            expr(r, depth + 1)
        ),
        14 => format!(
            "\"a {{{}}} b {{{}}} c\"",
            expr(r, depth + 1),
            expr(r, depth + 1)
        ),
        15 => format!("{}({})", ident(r), expr(r, depth + 1)),
        16 => format!("at({}, {})", expr(r, depth + 1), r.between(0, 6)),
        _ => huge_literal(r),
    }
}

fn atom(r: &mut Rng) -> String {
    match r.below(12) {
        0 => r.between(0, 1000).to_string(),
        1 => format!("{}.{}", r.below(100), r.below(100)),
        2 => "\"text\"".to_string(),
        3 => "\"\"".to_string(),
        4 => "true".to_string(),
        5 => "false".to_string(),
        6 => "None".to_string(),
        7 => "null".to_string(),
        8 => format!("Some({})", r.between(0, 10)),
        9 => format!("Ok({})", r.between(0, 10)),
        10 => format!("Err(\"{}\")", r.pick(&["bad", "", "خطأ"])),
        _ => ident(r).to_string(),
    }
}

/// The shapes that are cheap to write and expensive to read: a megabyte of
/// string, a list of thousands of items, an integer far past `i64`, a chain of
/// operators, and nesting past the depth cap.
fn huge_literal(r: &mut Rng) -> String {
    match r.below(6) {
        0 => {
            let n = r.between(1_000, 200_000);
            format!("\"{}\"", "a".repeat(n))
        }
        1 => {
            let n = r.between(100, 5_000);
            let items: Vec<String> = (0..n).map(|i| i.to_string()).collect();
            format!("[{}]", items.join(", "))
        }
        2 => {
            let n = r.between(20, 400);
            format!("\"{}\"", "9".repeat(n))
        }
        3 => {
            let n = r.between(300, 900);
            let mut s = String::from("1");
            for _ in 0..n {
                s.push_str(" + 1");
            }
            s
        }
        4 => {
            let n = r.between(300, 2_000);
            format!("{}1{}", "(".repeat(n), ")".repeat(n))
        }
        _ => {
            let n = r.between(50, 600);
            format!("{}{}", "[".repeat(n), "]".repeat(n))
        }
    }
}

fn html_template(r: &mut Rng) -> String {
    let mut out = String::new();
    let depth = r.between(1, 5);
    template_lines(r, 0, depth, &mut out);
    if out.is_empty() {
        out.push_str("div\n");
    }
    out
}

fn template_lines(r: &mut Rng, level: usize, max: usize, out: &mut String) {
    let step = match r.below(4) {
        0 => "  ",
        1 => "    ",
        2 => "\t",
        _ => " ",
    };
    let pad = step.repeat(level);
    let n = r.between(1, 3);
    for _ in 0..n {
        match r.below(10) {
            0..=4 => {
                let tag = r.pick(TAGS);
                let class = r.pick(&[
                    ".item",
                    ".title",
                    "#top",
                    ".a.b",
                    "",
                    "#",
                    ".",
                    "[href=\"x\"]",
                ]);
                let text = if r.chance(60) {
                    format!(" {}", r.pick(TEMPLATE_TEXT))
                } else {
                    String::new()
                };
                out.push_str(&format!("{pad}{tag}{class}{text}\n"));
                if level + 1 < max {
                    template_lines(r, level + 1, max, out);
                }
            }
            5 => out.push_str(&format!("{pad}| {}\n", r.pick(TEMPLATE_TEXT))),
            6 => out.push_str(&format!("{pad}{{{{ {} }}}}\n", expr(r, 2))),
            7 => {
                out.push_str(&format!("{pad}if {}\n", expr(r, 2)));
                if level + 1 < max {
                    template_lines(r, level + 1, max, out);
                }
                if r.chance(50) {
                    out.push_str(&format!("{pad}else\n"));
                    if level + 1 < max {
                        template_lines(r, level + 1, max, out);
                    }
                }
            }
            8 => {
                out.push_str(&format!("{pad}for {} in {}\n", ident(r), expr(r, 2)));
                if level + 1 < max {
                    template_lines(r, level + 1, max, out);
                }
            }
            _ => out.push_str(&format!("{pad}{}\n", r.pick(TEMPLATE_TEXT))),
        }
    }
}

fn truncate(r: &mut Rng, src: &str) -> String {
    if src.is_empty() {
        return String::new();
    }
    let mut at = r.below(src.len());
    while at > 0 && !src.is_char_boundary(at) {
        at -= 1;
    }
    src.get(..at).unwrap_or("").to_string()
}

fn sprinkle(r: &mut Rng, src: &str) -> String {
    let mut s = src.to_string();
    for _ in 0..r.between(1, 6) {
        if s.is_empty() {
            break;
        }
        let mut at = r.below(s.len());
        while at > 0 && !s.is_char_boundary(at) {
            at -= 1;
        }
        let noise = r.pick(NOISE);
        s.insert_str(at, noise);
    }
    s
}

fn damage(r: &mut Rng, src: &str) -> String {
    let mut s = src.to_string();
    if s.is_empty() {
        return s;
    }
    let mut at = r.below(s.len());
    while at > 0 && !s.is_char_boundary(at) {
        at -= 1;
    }
    let end = {
        let mut e = (at + r.between(1, 12)).min(s.len());
        while e > at && !s.is_char_boundary(e) {
            e -= 1;
        }
        e
    };
    if end > at {
        s.replace_range(at..end, "");
    }
    s
}

/// Expressions that are type-correct and land on a boundary: division and
/// remainder by zero, an integer past `i64`, a float too big for `int`, a
/// string sliced in the middle of a multi-byte character, a JSON document
/// nested past any sensible depth, a timestamp years away. Each one is a place
/// where a runtime that assumes the easy case panics instead of refusing.
/// Written as raw strings so each entry reads exactly as the midad source it
/// becomes.
const EDGE: &[&str] = &[
    "idiv(1, 0)",
    "idiv(-7, 0)",
    "7 % 0",
    "9223372036854775807 + 1",
    "9223372036854775807 * 9223372036854775807",
    "int(99999999999999999999.0)",
    "int(-99999999999999999999.0)",
    "float(9223372036854775807)",
    "at([], 0)",
    "at([1, 2], -1)",
    "at([1, 2], 999999)",
    r#"substr("🚀🚀", 1, 1)"#,
    r#"substr("abc", 5, 10)"#,
    r#"substr("abc", 0, 999999)"#,
    r#"substr("aé", 1, 1)"#,
    r#"upper("ß")"#,
    r#"lower("İ")"#,
    r#"split("", "")"#,
    r#"split("a,b", "")"#,
    r#"replace("aaa", "", "b")"#,
    r#"join([1, 2], ",")"#,
    r#"chars("🚀a")"#,
    r#"len("🚀")"#,
    r#"json.parse("[]")"#,
    r#"json.parse("1,")"#,
    r#"json.parse("null")"#,
    r#"json.parse("[[[[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]]]]")"#,
    r#"json.stringify([1, "a", true, None])"#,
    r#"time.parse("not a time")"#,
    r#"time.add_days(time.now(), 999999999)"#,
    r#"time.iso(time.now())"#,
    r#"time.date(time.now())"#,
    r#"random.hex(100000)"#,
    r#"hex.decode("abc")"#,
    r#"hex.encode("x")"#,
    r#"int.parse("999999999999999999999999999")"#,
    r#"float.parse("1e999")"#,
    r#"starts_with("a", "")"#,
    "type_of(None)",
    r#"keys({"a": 1})"#,
    r#"get({"a": 1}, "missing")"#,
];

/// A JSON document nested far past the source's own expression cap: the parser
/// never sees a deep tree, the JSON reader does.
fn deep_json(r: &mut Rng) -> String {
    let n = r.between(500, 20_000);
    format!("json.parse(\"{}{}\")", "[".repeat(n), "]".repeat(n))
}

/// The types the valid generator keeps track of. A variable's type is fixed at
/// declaration in midad, so the generator has to remember what it declared.
#[derive(Clone, Copy, PartialEq)]
enum Ty {
    Num,
    Float,
    Str,
    Bool,
    List,
    Map,
    Opt,
    Res,
}

impl Ty {
    fn name(self) -> &'static str {
        match self {
            Ty::Num => "number",
            Ty::Float => "float",
            Ty::Str => "string",
            Ty::Bool => "boolean",
            Ty::List => "list",
            Ty::Map => "map",
            Ty::Opt => "option",
            Ty::Res => "result",
        }
    }
}

const VALID_TYPES: &[Ty] = &[
    Ty::Num,
    Ty::Float,
    Ty::Str,
    Ty::Bool,
    Ty::List,
    Ty::Map,
    Ty::Opt,
    Ty::Res,
];

/// A program the checker should accept: well-typed declarations, statements
/// that use what they declared, and no identifier it has not bound. The shapes
/// are still random, so the interpreter sees loops, templates, functions,
/// `par` and string holes rather than one canned program.
fn valid_program(r: &mut Rng) -> String {
    let mut v = Valid {
        r,
        scope: Vec::new(),
        next: 0,
        fors: 0,
    };
    let mut src = String::from(
        "---\nmidad: \"0.1\"\nmodule: fuzz\npermissions:\n  listen: [\"127.0.0.1:1\"]\n---\n\n",
    );
    let blocks = v.r.between(1, 3);
    let mut routed = false;
    for i in 0..blocks {
        if i > 0 && v.r.chance(30) {
            src.push_str(v.r.pick(PROSE));
        }
        // each block has its own scope
        v.scope.clear();
        match v.r.below(10) {
            0..=3 => {
                let body = v.statements(0);
                src.push_str(&format!("```exec\n{body}```\n\n"));
            }
            4 | 5 => {
                let name = v.fresh("f");
                let returns = v.r.chance(50);
                let sig = if returns {
                    format!("function {name}(): number {{")
                } else {
                    format!("function {name}() {{")
                };
                let body = if returns {
                    "  return len(\"ab\") + 1;\n"
                } else {
                    "  print(\"called\");\n"
                };
                src.push_str(&format!("```fn\n{sig}\n{body}}}\n```\n\n"));
                src.push_str(&format!("```exec\nprint(str({name}()));\n```\n\n"));
            }
            6 => {
                let name = v.fresh("n");
                let ty = v.r.pick(&["number", "string", "list", "boolean"]);
                let init = match ty {
                    "number" => "0",
                    "string" => "\"\"",
                    "list" => "[]",
                    _ => "false",
                };
                src.push_str(&format!("```state\n{name}: {ty} = {init};\n```\n\n"));
                src.push_str("```exec\nprint(\"state read\");\n```\n\n");
            }
            7 | 8 => {
                let tname = v.fresh("t");
                let rows = v.fresh("rows");
                let title = v.fresh("title");
                let show = v.fresh("show");
                let items = v.fresh("items");
                let mut tpl = String::new();
                tpl.push_str("div.page\n");
                if v.r.chance(50) {
                    tpl.push_str(&format!("  h1.title {{{{ {title} }}}}\n"));
                }
                if v.r.chance(50) {
                    tpl.push_str(&format!("  if {show}\n    p yes\n  else\n    p no\n"));
                }
                if v.r.chance(40) {
                    tpl.push_str(&format!(
                        "  ul\n    for row in {items}\n      li {{{{ row }}}}\n"
                    ));
                }
                src.push_str(&format!("```html:{tname}\n{tpl}```\n\n"));
                src.push_str(&format!(
                    "```exec\nlet {title} = \"t\";\nlet {show} = true;\nlet {items} = [\"a\", \"b\"];\nlet {rows} = html(\"{tname}\");\nprint({rows});\n```\n\n"
                ));
            }
            _ if !routed => {
                routed = true;
                let body = v.statements(0);
                src.push_str(&format!("```before\n{body}```\n\n"));
                src.push_str("```route:GET /x/:id\nreturn respond(200, {\"ok\": true});\n```\n\n");
            }
            _ => {
                let body = v.statements(0);
                src.push_str(&format!("```exec\n{body}```\n\n"));
            }
        }
    }
    src
}

struct Valid<'a> {
    r: &'a mut Rng,
    scope: Vec<(String, Ty)>,
    next: usize,
    /// The parser desugars `for` into `__for_i1`/`__for_l1` and numbers them per
    /// block, so a second `for` in another block of the same file is refused as
    /// a redeclaration (found by this generator; reported as a checker defect).
    /// A well-typed case keeps to one loop until that is fixed.
    fors: usize,
}

impl<'a> Valid<'a> {
    fn fresh(&mut self, base: &str) -> String {
        self.next += 1;
        format!("{base}{}", self.next)
    }

    fn of(&mut self, ty: Ty) -> Option<String> {
        let names: Vec<String> = self
            .scope
            .iter()
            .filter(|(_, t)| *t == ty)
            .map(|(n, _)| n.clone())
            .collect();
        Some(match ty {
            Ty::Num => match self.r.below(6) {
                0 => self.r.between(0, 1000).to_string(),
                1 => format!("{} + {}", self.r.between(0, 9), self.r.between(0, 9)),
                2 => "len(\"abcd\")".to_string(),
                3 => "idiv(7, 2)".to_string(),
                4 => "idiv(9, 2)".to_string(),
                _ => names.first().cloned().unwrap_or_else(|| "1".to_string()),
            },
            Ty::Float => match self.r.below(3) {
                0 => format!("{}.{}", self.r.below(9), self.r.below(99)),
                1 => "float(2)".to_string(),
                _ => names.first().cloned().unwrap_or_else(|| "1.5".to_string()),
            },
            Ty::Str => match self.r.below(5) {
                0 => "\"text\"".to_string(),
                1 => "trim(\"  x  \")".to_string(),
                2 => "str(1)".to_string(),
                3 => format!("\"a\" + \"{}\"", self.r.pick(&["b", "مداد", ""])),
                _ => names
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "\"s\"".to_string()),
            },
            Ty::Bool => match self.r.below(4) {
                0 => "true".to_string(),
                1 => "false".to_string(),
                2 => "1 > 2".to_string(),
                _ => "len(\"ab\") == 2".to_string(),
            },
            Ty::List => match self.r.below(3) {
                0 => "[]".to_string(),
                1 => "[1, 2, 3]".to_string(),
                _ => "[\"a\", \"b\"]".to_string(),
            },
            Ty::Map => match self.r.below(2) {
                0 => "{}".to_string(),
                _ => "{\"a\": 1}".to_string(),
            },
            Ty::Opt => match self.r.below(2) {
                0 => "None".to_string(),
                _ => "Some(1)".to_string(),
            },
            Ty::Res => match self.r.below(2) {
                0 => "Ok(1)".to_string(),
                _ => "Err(\"bad\")".to_string(),
            },
        })
    }

    fn statements(&mut self, depth: usize) -> String {
        let mut out = String::new();
        let pad = "  ".repeat(depth + 1);
        let n = self.r.between(1, if depth == 0 { 4 } else { 2 });
        for _ in 0..n {
            let nested = depth < 2;
            match self.r.below(12) {
                0..=3 => {
                    let Some(ty) = self.r.pick_copy(VALID_TYPES) else {
                        continue;
                    };
                    let name = self.fresh("v");
                    let Some(init) = self.of(ty) else { continue };
                    out.push_str(&format!("{pad}let {name}: {} = {init};\n", ty.name()));
                    self.scope.push((name, ty));
                }
                4 => {
                    let nums: Vec<String> = self
                        .scope
                        .iter()
                        .filter(|(_, t)| *t == Ty::Num)
                        .map(|(n, _)| n.clone())
                        .collect();
                    if let Some(name) = nums.first() {
                        out.push_str(&format!("{pad}{name} = {name} + 1;\n"));
                    } else {
                        out.push_str(&format!("{pad}print(str(len(\"ab\")));\n"));
                    }
                }
                5 => {
                    let Some(ty) = self.r.pick_copy(&[Ty::Num, Ty::Str, Ty::Bool, Ty::List]) else {
                        continue;
                    };
                    let Some(e) = self.of(ty) else { continue };
                    out.push_str(&format!("{pad}print(str({e}));\n"));
                }
                6 if nested => {
                    // A block has its own scope: what it declares is gone after
                    // it, so the scope is cut back to where it started.
                    let saved = self.scope.len();
                    out.push_str(&format!("{pad}if (true) {{\n"));
                    let inner = self.statements(depth + 1);
                    out.push_str(&inner);
                    self.scope.truncate(saved);
                    if self.r.chance(40) {
                        out.push_str(&format!("{pad}}} else {{\n"));
                        let other = self.statements(depth + 1);
                        out.push_str(&other);
                        self.scope.truncate(saved);
                    }
                    out.push_str(&format!("{pad}}}\n"));
                }
                7 if nested => {
                    let saved = self.scope.len();
                    let i = self.fresh("i");
                    out.push_str(&format!("{pad}let {i}: number = 0;\n"));
                    self.scope.push((i.clone(), Ty::Num));
                    out.push_str(&format!("{pad}while ({i} < {}) {{\n", self.r.between(1, 4)));
                    out.push_str(&format!("{pad}  {i} = {i} + 1;\n"));
                    out.push_str(&format!("{pad}  print(str({i}));\n"));
                    out.push_str(&format!("{pad}}}\n"));
                    self.scope.truncate(saved);
                    self.scope.push((i, Ty::Num));
                }
                8 if nested && self.fors == 0 => {
                    self.fors += 1;
                    // the loop variable and the list it walks get names of
                    // their own: the checker's own names for a loop are derived
                    // from them, and two loops over `[1, 2, 3]` in one scope
                    // would collide on those names
                    let saved = self.scope.len();
                    let list = self.fresh("list");
                    let x = self.fresh("x");
                    out.push_str(&format!("{pad}let {list}: list = [1, 2, 3];\n"));
                    self.scope.push((list.clone(), Ty::List));
                    out.push_str(&format!("{pad}for {x} in {list} {{\n"));
                    out.push_str(&format!("{pad}  print(str({x}));\n"));
                    out.push_str(&format!("{pad}}}\n"));
                    self.scope.truncate(saved);
                }
                9 if self.r.chance(60) => {
                    let e = self.r.pick(EDGE);
                    out.push_str(&format!("{pad}print(str({e}));\n"));
                }
                9 => {
                    let lists: Vec<String> = self
                        .scope
                        .iter()
                        .filter(|(_, t)| *t == Ty::List)
                        .map(|(n, _)| n.clone())
                        .collect();
                    match lists.first() {
                        Some(name) if self.r.chance(50) => {
                            out.push_str(&format!("{pad}push({name}, 4);\n"))
                        }
                        Some(name) => out.push_str(&format!("{pad}sort({name});\n")),
                        None => out.push_str(&format!("{pad}print(str(len([])));\n")),
                    }
                }
                10 => {
                    let name = self.fresh("s");
                    let hole = self
                        .scope
                        .iter()
                        .find(|(_, t)| *t == Ty::Num)
                        .map(|(n, _)| n.clone());
                    let text = match hole {
                        Some(n) => format!("\"value {{{n}}} end\""),
                        None => "\"value end\"".to_string(),
                    };
                    out.push_str(&format!("{pad}let {name}: string = {text};\n"));
                    self.scope.push((name, Ty::Str));
                }
                _ if nested => {
                    let saved = self.scope.len();
                    let total = self.fresh("total");
                    out.push_str(&format!("{pad}let {total}: number = 0;\n"));
                    out.push_str(&format!(
                        "{pad}par i in 0..{} with {total} {{\n",
                        self.r.between(1, 6)
                    ));
                    out.push_str(&format!("{pad}  {total} = {total} + 1;\n"));
                    out.push_str(&format!("{pad}}}\n"));
                    out.push_str(&format!("{pad}print(str({total}));\n"));
                    self.scope.truncate(saved);
                    self.scope.push((total, Ty::Num));
                }
                _ if self.r.chance(45) => {
                    // grow something until the budget stops it: a string, a
                    // list, a map, or a JSON document nested past the cap the
                    // source parser applies to its own expressions
                    let saved = self.scope.len();
                    let i = self.fresh("i");
                    let acc = self.fresh("acc");
                    let n = self.r.between(1, 5_000);
                    match self.r.below(4) {
                        0 => {
                            out.push_str(&format!("{pad}let {acc}: string = \"\";\n"));
                            out.push_str(&format!("{pad}let {i}: number = 0;\n"));
                            out.push_str(&format!("{pad}while ({i} < {n}) {{\n"));
                            out.push_str(&format!(
                                "{pad}  {acc} = {acc} + \"xxxxxxxxxxxxxxxx\";\n"
                            ));
                            out.push_str(&format!("{pad}  {i} = {i} + 1;\n"));
                            out.push_str(&format!("{pad}}}\n"));
                            out.push_str(&format!("{pad}print(str(len({acc})));\n"));
                        }
                        1 => {
                            out.push_str(&format!("{pad}let {acc}: list = [];\n"));
                            out.push_str(&format!("{pad}let {i}: number = 0;\n"));
                            out.push_str(&format!("{pad}while ({i} < {n}) {{\n"));
                            out.push_str(&format!("{pad}  push({acc}, {i});\n"));
                            out.push_str(&format!("{pad}  {i} = {i} + 1;\n"));
                            out.push_str(&format!("{pad}}}\n"));
                            out.push_str(&format!("{pad}print(str(len({acc})));\n"));
                        }
                        2 => out.push_str(&format!("{pad}print(str({}));\n", deep_json(self.r))),
                        _ => {
                            out.push_str(&format!("{pad}let {acc}: map = {{}};\n"));
                            out.push_str(&format!("{pad}let {i}: number = 0;\n"));
                            out.push_str(&format!("{pad}while ({i} < {n}) {{\n"));
                            out.push_str(&format!("{pad}  {acc} = put({acc}, str({i}), {i});\n"));
                            out.push_str(&format!("{pad}  {i} = {i} + 1;\n"));
                            out.push_str(&format!("{pad}}}\n"));
                            out.push_str(&format!("{pad}print(str(len(keys({acc}))));\n"));
                        }
                    }
                    self.scope.truncate(saved);
                }
                _ => {
                    let Some(ty) = self.r.pick_copy(&[Ty::Num, Ty::Str]) else {
                        continue;
                    };
                    let Some(e) = self.of(ty) else { continue };
                    out.push_str(&format!("{pad}print(str({e}));\n"));
                }
            }
        }
        out
    }
}
