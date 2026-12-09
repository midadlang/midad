//! Multi-file programs: `imports:` in the frontmatter.
//!
//! One `.md` file is a program, and a file may name other files it imports.
//! Every file is copied into one buffer and parsed with the same parser, so
//! each span still points at the file it came from and the checker, the
//! interpreter and both native backends only ever see one merged program.
//! Nothing downstream of this module knows that imports exist.
//!
//! What an import contributes: declarations (functions, state, types, native
//! bridges, ai intents, html templates). What it never contributes: its
//! `exec`, its routes and its commands, so importing a library cannot run code
//! or serve a route on its own. Permissions do not flow either: the importing
//! program's frontmatter is the only grant, and an imported function that
//! reads a file is legal only where the program that imports it granted that
//! path. Without that rule a library could escalate the program that uses it,
//! which is the one property this language exists to keep.

use crate::ast::*;
use crate::diag::Diagnostic;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// One source file inside [`Sources::buf`].
pub struct FileEntry {
    /// The path as it was written or resolved, for messages.
    pub path: PathBuf,
    /// Byte range of this file in [`Sources::buf`].
    pub start: usize,
    pub end: usize,
    /// The module name from this file's frontmatter.
    pub module: String,
    /// What this file's declarations are prefixed with when it is imported:
    /// the module name, or the `as` name on the import line.
    pub alias: String,
}

/// A program's source files, concatenated. `files[entry]` is the file the user
/// named; every other file was reached through its `imports:`.
pub struct Sources {
    pub buf: String,
    pub files: Vec<FileEntry>,
    pub entry: usize,
    /// Every module alias in the program. A dotted name is resolved against
    /// this set, and a mangled name is shown to the user as `module.name`.
    pub aliases: BTreeSet<String>,
}

impl Sources {
    /// Wrap a single file that was already read (an embedded program, or a
    /// string in a test).
    pub fn from_single(path: &Path, text: &str) -> Sources {
        let mut buf = String::with_capacity(text.len() + 1);
        buf.push_str(text);
        if !buf.ends_with('\n') {
            buf.push('\n');
        }
        let end = buf.len();
        let module = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
        Sources {
            buf,
            files: vec![FileEntry { path: path.to_path_buf(), start: 0, end, module: module.clone(), alias: module }],
            entry: 0,
            aliases: BTreeSet::new(),
        }
    }

    /// The file that contains byte offset `off`.
    pub fn locate(&self, off: usize) -> usize {
        let mut found = self.entry.min(self.files.len().saturating_sub(1));
        for (i, f) in self.files.iter().enumerate() {
            if off >= f.start && off < f.end {
                return i;
            }
            if off >= f.end {
                found = i;
            }
        }
        found
    }

    pub fn text(&self, i: usize) -> &str {
        match self.files.get(i) {
            Some(f) => self.buf.get(f.start..f.end).unwrap_or(""),
            None => "",
        }
    }

    pub fn entry_path(&self) -> &Path {
        self.files.get(self.entry).map(|f| f.path.as_path()).unwrap_or(Path::new("<none>"))
    }

    /// Show a name the way the user wrote it: `store__add` is `store.add`.
    /// Every diagnostic goes through here, so an error never quotes a name
    /// that exists only inside the compiler.
    pub fn display(&self, s: &str) -> String {
        if self.aliases.is_empty() {
            return s.to_string();
        }
        let mut out = String::with_capacity(s.len());
        let mut cur = String::new();
        for ch in s.chars() {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
                cur.push(ch);
            } else {
                out.push_str(&self.unmunge(&cur));
                cur.clear();
                out.push(ch);
            }
        }
        out.push_str(&self.unmunge(&cur));
        out
    }

    fn unmunge(&self, token: &str) -> String {
        match token.split_once("__") {
            Some((module, rest)) if !rest.is_empty() && self.aliases.contains(module) => format!("{module}.{rest}"),
            _ => token.to_string(),
        }
    }

    /// Rewrite a diagnostic that carries an offset in the shared buffer into
    /// one that carries an offset in its own file, plus that file's index.
    pub fn localize(&self, d: &Diagnostic) -> (usize, Diagnostic) {
        let i = self.locate(d.start);
        let mut local = d.clone();
        if let Some(f) = self.files.get(i) {
            local.start = d.start.saturating_sub(f.start);
        }
        (i, local)
    }
}

/// Read the frontmatter of one file without parsing its blocks. Used while
/// resolving the import graph, before the buffer exists.
pub fn frontmatter_of(src: &str) -> Option<FrontmatterConfig> {
    let mut lines = src.split_inclusive('\n');
    let first = lines.next()?;
    if first.trim_end() != "---" {
        return None;
    }
    let mut fm = String::new();
    for l in lines {
        if l.trim_end() == "---" {
            return match crate::yaml::read(&fm) {
                Ok(crate::yaml::Frontmatter::Config(front)) => Some(*front),
                _ => None,
            };
        }
        fm.push_str(l);
    }
    None
}

struct Loader {
    buf: String,
    files: Vec<FileEntry>,
    seen: BTreeMap<PathBuf, usize>,
    /// Module alias to the file that took it, so two files cannot share one.
    aliases: BTreeMap<String, usize>,
    stack: Vec<PathBuf>,
    diags: Vec<Diagnostic>,
    entry: usize,
}

impl Loader {
    /// Load `path` and, depth first, everything it imports. `importer` is the
    /// index of the file that named it, so an error points there; `alias` is
    /// the name the import line asked for, if any.
    fn visit(&mut self, path: &Path, importer: Option<usize>, alias: Option<String>) -> Option<usize> {
        let at = importer.map(|i| self.files[i].start).unwrap_or(0);
        let canon = match std::fs::canonicalize(path) {
            Ok(c) => c,
            Err(e) => {
                let msg = match importer {
                    Some(i) => format!("cannot import `{}` from `{}`: {e}", path.display(), self.files[i].path.display()),
                    None => format!("cannot read `{}`: {e}", path.display()),
                };
                self.diags.push(Diagnostic::new("E0311", msg, at, 1));
                return None;
            }
        };
        if let Some(pos) = self.stack.iter().position(|p| *p == canon) {
            let mut chain: Vec<String> = self.stack[pos..].iter().map(|p| short(p)).collect();
            chain.push(short(&canon));
            self.diags.push(
                Diagnostic::new("E0310", format!("import cycle: {}", chain.join(" -> ")), at, 1)
                    .help("a file cannot import itself, directly or through another file"),
            );
            return None;
        }
        if let Some(i) = self.seen.get(&canon) {
            return Some(*i);
        }
        let text = match std::fs::read_to_string(&canon) {
            Ok(t) => t,
            Err(e) => {
                self.diags.push(Diagnostic::new("E0311", format!("cannot read `{}`: {e}", path.display()), at, 1));
                return None;
            }
        };
        let front = frontmatter_of(&text);
        if front.is_none() && importer.is_some() {
            self.diags.push(
                Diagnostic::new(
                    "E0314",
                    format!("`{}` is imported but is not a midad program", path.display()),
                    at,
                    1,
                )
                .help("an imported file needs the same YAML frontmatter as any other program: `---`, `midad: \"0.1\"`, `module: name`, `---`"),
            );
        }
        let module = front.as_ref().map(|f| f.module.clone()).unwrap_or_default();
        let alias = match alias {
            Some(a) => a,
            None if !module.is_empty() => module.clone(),
            None => path.file_stem().and_then(|s| s.to_str()).unwrap_or("module").replace(['-', '.'], "_"),
        };
        if importer.is_some() {
            if !is_module_ident(&alias) {
                self.diags.push(
                    Diagnostic::new("E0318", format!("`{alias}` cannot be a module alias"), at, 1)
                        .help("an alias is letters, digits and `_`, and cannot start with a digit"),
                );
            } else if RESERVED_ALIASES.contains(&alias.as_str()) {
                self.diags.push(
                    Diagnostic::new("E0318", format!("`{alias}` already names a builtin module"), at, 1)
                        .help("`int.parse`, `time.now`, `json.get`, `fs.read` and `env.get` already use these prefixes; import this file `as another_name`"),
                );
            } else if let Some(other) = self.aliases.get(&alias).copied() {
                let other_path = self.files.get(other).map(|f| short(&f.path)).unwrap_or_default();
                self.diags.push(
                    Diagnostic::new("E0312", format!("two imported files are both module `{alias}`"), at, 1)
                        .help(format!("`{other_path}` and `{}`; import one of them `as another_name`", short(&canon))),
                );
            }
            self.aliases.insert(alias.clone(), self.files.len());
        }
        let start = self.buf.len();
        self.buf.push_str(&text);
        if !self.buf.ends_with('\n') {
            self.buf.push('\n');
        }
        let end = self.buf.len();
        self.files.push(FileEntry { path: path.to_path_buf(), start, end, module, alias });
        let idx = self.files.len() - 1;
        self.seen.insert(canon.clone(), idx);
        if importer.is_none() {
            self.entry = idx;
        }
        let imports = front.map(|f| f.imports).unwrap_or_default();
        self.stack.push(canon);
        for spec in &imports {
            let (imp, want) = split_import(spec);
            if !imp.ends_with(".md") {
                self.diags.push(Diagnostic::new("E0313", format!("import `{imp}` must name a `.md` file"), start, 1));
                continue;
            }
            let child = match path.parent() {
                Some(p) if !p.as_os_str().is_empty() => p.join(&imp),
                _ => PathBuf::from(&imp),
            };
            self.visit(&child, Some(idx), want);
        }
        self.stack.pop();
        Some(idx)
    }
}

fn short(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// Resolve the import graph of `entry`. Returns the sources and any import
/// errors; when errors are present the program is not run.
pub fn load(entry: &Path) -> (Sources, Vec<Diagnostic>) {
    let mut l = Loader {
        buf: String::new(),
        files: Vec::new(),
        seen: BTreeMap::new(),
        aliases: BTreeMap::new(),
        stack: Vec::new(),
        diags: Vec::new(),
        entry: 0,
    };
    l.visit(entry, None, None);
    let aliases: BTreeSet<String> =
        l.files.iter().enumerate().filter(|(i, _)| *i != l.entry).map(|(_, f)| f.alias.clone()).collect();
    (Sources { buf: l.buf, files: l.files, entry: l.entry, aliases }, l.diags)
}

/// Parse every file, merge the declarations into the entry program, and check
/// the result. Spans stay absolute in the shared buffer.
pub fn analyze(sources: &Sources) -> (Option<Program<'_>>, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let mut entry_prog: Option<Program<'_>> = None;
    let mut imported: Vec<(usize, Program<'_>)> = Vec::new();
    for (i, f) in sources.files.iter().enumerate() {
        match crate::parse::parse_at(&sources.buf, f.start, f.end) {
            Err(d) => diags.push(d),
            Ok((prog, ds)) => {
                diags.extend(ds);
                if i == sources.entry {
                    entry_prog = Some(prog);
                } else {
                    imported.push((i, prog));
                }
            }
        }
    }
    let Some(mut prog) = entry_prog else {
        return (None, diags);
    };
    // A relative grant and a relative file path in the program both mean the
    // directory of the entry `.md` file, not whichever directory the process was
    // started in, so the same program means the same files wherever it runs.
    prog.dir = match sources.files.get(sources.entry) {
        Some(f) => match std::fs::canonicalize(&f.path) {
            Ok(p) => p.parent().map(|d| d.to_path_buf()).unwrap_or_default(),
            Err(_) => f.path.parent().map(|d| d.to_path_buf()).unwrap_or_default(),
        },
        None => std::path::PathBuf::new(),
    };
    // Namespacing happens here and nowhere else. The entry file keeps its own
    // names and only gains the qualified references to other modules; every
    // imported file has its declarations and their references renamed to
    // `module__name`, and then merges as if it had always been written that way.
    rename_program(&mut prog, None, &sources.aliases);
    for (i, mut p) in imported {
        let alias = sources.files.get(i).map(|f| f.alias.clone()).unwrap_or_default();
        rename_program(&mut p, Some(&alias), &sources.aliases);
        merge_into(&mut prog, p, &mut diags);
    }
    crate::hof::specialize(&mut prog, &mut diags);
    diags.extend(crate::check::check(&prog));
    (Some(prog), diags)
}

/// Add the declarations of an imported file to the entry program. Everything
/// that runs or serves is skipped on purpose.
fn merge_into<'a>(into: &mut Program<'a>, from: Program<'a>, diags: &mut Vec<Diagnostic>) {
    fn dup<T>(
        name: &str,
        kind: &str,
        span: crate::ast::Span,
        existing: &[T],
        key: impl Fn(&T) -> &str,
        diags: &mut Vec<Diagnostic>,
    ) {
        if existing.iter().any(|e| key(e) == name) {
            diags.push(
                Diagnostic::new("E0200", format!("duplicate {kind} `{name}`: it is declared twice in one file"), span.start, span.len)
                    .help("two files may declare the same name; each name is declared once per file"),
            );
        }
    }
    for s in from.states {
        dup(s.name, "state", s.span, &into.states, |x| x.name, diags);
        into.states.push(s);
    }
    for t in from.type_decls {
        dup(t.name, "type", t.span, &into.type_decls, |x| x.name, diags);
        into.type_decls.push(t);
    }
    for f in from.functions {
        dup(f.name, "function", f.span, &into.functions, |x| x.name, diags);
        into.functions.push(f);
    }
    for n in from.natives {
        dup(n.name, "native bridge", n.span, &into.natives, |x| x.name, diags);
        into.natives.push(n);
    }
    for it in from.intents {
        dup(it.name, "ai intent", it.span, &into.intents, |x| x.name, diags);
        into.intents.push(it);
    }
    for h in from.html {
        dup(h.name, "html template", h.span, &into.html, |x| x.name, diags);
        into.html.push(h);
    }
    // A test is the one block an import keeps: the point of shipping a library's
    // tests with its code is that importing the library brings them. The names
    // are not checked for duplicates across files, because the report says which
    // file each test came from, and two modules may each test their own `add`.
    into.tests.extend(from.tests);
    // `from.exec`, `from.routes` and `from.commands` are dropped: importing a
    // library must not run code or serve a route. Dropping them silently would
    // be the worst outcome, a file that looks like it runs and does not, so
    // each one is reported.
    if !from.exec.is_empty() {
        diags.push(
            Diagnostic::new("E0315", "this file is imported, so its `exec` block will not run", from.front_span.start, from.front_span.len)
                .help("an import adds declarations only: move the `exec` block to the program that runs, or make this file the entry point"),
        );
    }
    if let Some(b) = from.before.first() {
        diags.push(
            Diagnostic::new("E0319", "this file is imported, so its `before` block will not run", b.span.start, b.span.len)
                .help("middleware belongs to the program that serves the routes: move the `before` block into the entry file"),
        );
    }
    if let Some(r) = from.routes.first() {
        diags.push(
            Diagnostic::new("E0316", "this file is imported, so its routes will not be served", r.span.start, r.span.len)
                .help("an import adds declarations only: move the route to the program that serves it"),
        );
    }
    if let Some(c) = from.commands.first() {
        diags.push(
            Diagnostic::new("E0317", "this file is imported, so its commands will not exist", c.span.start, c.span.len)
                .help("an import adds declarations only: move the command to the program that runs"),
        );
    }
}

/// The project directory a file belongs to.
///
/// `midad run tests/t.md` names one file, but the project it lives in is the
/// nearest directory at or above it that holds `midad.toml`. Taking the file's
/// own directory as the root instead made an import of `../lib/f.md` look like
/// a dependency that leaves the project, when it never left (#40).
pub fn root_of(entry: &Path) -> PathBuf {
    let start = match entry.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let start = std::fs::canonicalize(start).unwrap_or_else(|_| start.to_path_buf());
    let mut dir = start.clone();
    loop {
        if dir.join("midad.toml").is_file() {
            return dir;
        }
        match dir.parent() {
            Some(up) => dir = up.to_path_buf(),
            None => return start,
        }
    }
}

/// Structural advice, printed and never fatal. These are the things a reader
/// would call a mistake in a project's shape rather than a bug in a program:
/// a module whose name does not match its file, and an import that reaches
/// outside the project directory.
pub fn lint(sources: &Sources, root: &Path) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    // Every handler a route names, from every file: `route:GET / health.check`
    // names `health.check`. A file under `routes/` that mounts nothing is the
    // canonical shape (handlers live there, the entry mounts them), so it is
    // only an error when nothing names one of its functions.
    let mut named_handlers: BTreeSet<&str> = BTreeSet::new();
    for (i, _) in sources.files.iter().enumerate() {
        for line in sources.text(i).lines() {
            let t = line.trim_start();
            let Some(rest) = t.strip_prefix("```route:") else { continue };
            let rest = rest.trim_end_matches('`').trim();
            if let Some(name) = rest.split_whitespace().last() {
                named_handlers.insert(name);
            }
        }
    }
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    // Two files claiming one module name make every import of it a guess, and
    // the guess is invisible until the wrong one runs.
    let mut modules: BTreeMap<String, PathBuf> = BTreeMap::new();
    for (i, f) in sources.files.iter().enumerate() {
        let text = sources.text(i);
        let Some(front) = frontmatter_of(text) else { continue };
        if let Some(first) = modules.get(&front.module) {
            let first = first.display().to_string();
            out.push(
                Diagnostic::new("E0404", format!("two files declare the module `{}`", front.module), f.start, 1)
                    .help(format!("rename this one's `module:` to something else and update the imports that name it; `{first}` already uses that name")),
            );
        } else {
            modules.insert(front.module.clone(), f.path.clone());
        }
        // Only imported files: the entry file's module name is the program's
        // name and may legitimately differ from its file name (`main.md` for
        // module `ledger`). For a library, the module name is how a reader
        // finds the file, so it has to match.
        if i != sources.entry {
            if let Some(stem) = f.path.file_stem().and_then(|s| s.to_str()) {
                let want = stem.replace(['-', '.'], "_");
                if front.module != want {
                out.push(
                    Diagnostic::warn("W004", format!("module `{}` does not match the file name `{stem}`", front.module), f.start, 1)
                        .help(format!("name the module `{want}` so a reader can find a file by its module name")),
                    );
                }
            }
        }
        // Conventional layout. Advice, never a refusal: a four-file project
        // does not need folders, and a rule that refuses is a rule people route
        // around instead of following. An imported module belongs in `lib/`
        // (your code), `routes/` (handlers the entry mounts) or `vendor/`
        // (copies of someone else's library); a module at the project root is
        // the shape this is nudging away from.
        if i != sources.entry {
            let here = std::fs::canonicalize(&f.path).unwrap_or_else(|_| f.path.clone());
            if let Ok(rel) = here.strip_prefix(&root) {
                let first = rel.components().next().and_then(|c| c.as_os_str().to_str()).unwrap_or("");
                let inside = matches!(first, "lib" | "routes" | "vendor" | "tests");
                let at_root = rel.components().count() == 1;
                if at_root || !inside {
                    let shown = rel.display().to_string();
                    out.push(
                        Diagnostic::warn(
                            "W007",
                            format!("imported module `{shown}` is outside the conventional layout"),
                            f.start,
                            1,
                        )
                        .help("put your own modules in `lib/`, handlers in `routes/`, and copies of other people's libraries in `vendor/`"),
                    );
                }
                // Refused, not advised: a handler outside `routes/` is a route
                // nobody can find, and a file under `routes/` that answers
                // nothing sends a reader looking for a handler that is not
                // there. Both are structure mistakes whose symptom (a 404, or a
                // route that runs from a surprising file) is far from the cause.
                let mounts = text.contains("```route:");
                if mounts && first != "routes" {
                    let shown = rel.display().to_string();
                    let name = f.path.file_stem().and_then(|s| s.to_str()).unwrap_or("handler");
                    out.push(
                        Diagnostic::new("E0402", format!("`{shown}` mounts a route but is not under `routes/`"), f.start, 1)
                            .help(format!("move it to `routes/{name}.md`, or move its `route:` blocks into the entry file if it is meant to be the entry's own handler")),
                    );
                }
                if !mounts && first == "routes" {
                    // The canonical project puts handlers in `routes/` and mounts
                    // them from the entry, so "mounts no route" alone is not the
                    // mistake. The mistake is a handler file nothing names.
                    let declared: Vec<&str> = text
                        .lines()
                        .filter_map(|l| l.trim_start().strip_prefix("function "))
                        .filter_map(|rest| rest.split(['(', ' ']).next())
                        .collect();
                    let used = declared.iter().any(|name| {
                        let qualified = format!("{}.{}", front.module, name);
                        named_handlers.contains(qualified.as_str()) || named_handlers.contains(*name)
                    });
                    if !used {
                        let shown = rel.display().to_string();
                        out.push(
                            Diagnostic::new("E0403", format!("`{shown}` is under `routes/` but mounts no route and no route names one of its handlers"), f.start, 1)
                                .help("move it to `lib/` if it is code the handlers call, or add a `route:METHOD /path name` block in the entry file if it is a handler"),
                        );
                    }
                }
            }
        }
        for imp in &front.imports {
            let (imp_path, _) = split_import(imp);
            let joined = match f.path.parent() {
                Some(dir) if !dir.as_os_str().is_empty() => dir.join(&imp_path),
                _ => PathBuf::from(&imp_path),
            };
            let resolved = std::fs::canonicalize(&joined).unwrap_or(joined);
            if !resolved.starts_with(&root) {
                out.push(
                    Diagnostic::warn("W002", format!("import `{imp}` reaches outside the project directory"), f.start, 1)
                        .help("keep a project's files inside its own directory; an import that climbs out is a dependency that will not travel with the project"),
                );
            }
        }
    }
    out
}

/// Prefixes that dotted builtins already use: `int.parse`, `float.parse`,
/// `time.now`, `json.get`, `fs.read`, `env.get`. A module alias may not take
/// one of these names, or `int.parse` would mean two different things.
/// Kept in step with the dotted names in `check::builtin`.
pub const RESERVED_ALIASES: &[&str] = &["int", "float", "time", "json", "fs", "env"];

fn is_module_ident(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(ch) if ch.is_ascii_alphabetic() || ch == '_')
        && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// Split `lib/store.md as store` into the path and the alias it asked for.
fn split_import(spec: &str) -> (String, Option<String>) {
    let s = spec.trim();
    match s.rsplit_once(" as ") {
        Some((p, a)) if !p.trim().is_empty() && !a.trim().is_empty() => {
            (p.trim().to_string(), Some(a.trim().to_string()))
        }
        _ => (s.to_string(), None),
    }
}

/// A name that exists only after the merge, so it cannot borrow from the
/// source buffer. One short string per declaration, leaked once for the life
/// of the process: `midad run` renames a few dozen names and exits, so this is
/// bounded by the size of the program, not by anything a user does repeatedly.
/// It is the only leak in the compiler and it is deliberate.
fn mangle<'a>(alias: &str, name: &str) -> &'a str {
    Box::leak(format!("{alias}__{name}").into_boxed_str())
}

/// Rewrites one file's names. A name is rewritten in two cases: a qualified
/// name (`store.add`) resolves to the merged name of that declaration, and an
/// imported file's own declaration or reference to it gains that file's
/// prefix. Nothing else changes, so every span still points at the bytes the
/// user wrote.
struct Renamer<'x, 'a> {
    /// `None` for the entry file: its own declarations keep their names.
    alias: Option<&'x str>,
    aliases: &'x BTreeSet<String>,
    /// What this file declares. A reference to one of these is this module's
    /// own declaration, unless a local of the same name is in scope.
    own: &'x BTreeSet<&'a str>,
    templates: &'x BTreeSet<&'a str>,
    locals: BTreeSet<&'a str>,
}

impl<'x, 'a> Renamer<'x, 'a> {
    fn nested(&self, locals: BTreeSet<&'a str>) -> Renamer<'x, 'a> {
        Renamer { alias: self.alias, aliases: self.aliases, own: self.own, templates: self.templates, locals }
    }

    /// The name a reference should resolve to, or `None` to leave it alone.
    fn name(&self, n: &str) -> Option<&'a str> {
        if let Some((module, rest)) = n.split_once('.') {
            if !rest.is_empty() && !rest.contains('.') && self.aliases.contains(module) {
                return Some(mangle(module, rest));
            }
            return None;
        }
        if self.locals.contains(n) {
            return None;
        }
        match self.alias {
            Some(a) if self.own.contains(n) => Some(mangle(a, n)),
            _ => None,
        }
    }

    /// `html("NAME")` names a template in a string, so the string is renamed.
    fn template(&self, t: &str) -> Option<String> {
        if let Some((module, rest)) = t.split_once('.') {
            if !rest.is_empty() && self.aliases.contains(module) {
                return Some(format!("{module}__{rest}"));
            }
            return None;
        }
        match self.alias {
            Some(a) if self.templates.contains(t) => Some(format!("{a}__{t}")),
            _ => None,
        }
    }

    fn expr(&self, e: &mut Expr<'a>) {
        match &mut e.kind {
            ExprKind::Ident(n) => {
                if let Some(new) = self.name(n) {
                    *n = new;
                }
            }
            ExprKind::Hole(inner) => self.expr(inner),
            ExprKind::Call(name, args) => {
                let is_html = *name == "html";
                if let Some(new) = self.name(name) {
                    *name = new;
                }
                if is_html {
                    if let Some(Expr { kind: ExprKind::Str(t), .. }) = args.first_mut() {
                        if let Some(new) = self.template(t) {
                            *t = new;
                        }
                    }
                }
                for a in args.iter_mut() {
                    self.expr(a);
                }
            }
            ExprKind::List(items) => {
                for i in items.iter_mut() {
                    self.expr(i);
                }
            }
            ExprKind::Map(pairs) => {
                for (k, v) in pairs.iter_mut() {
                    self.expr(k);
                    self.expr(v);
                }
            }
            ExprKind::Unary(_, inner) | ExprKind::Try(inner) => self.expr(inner),
            ExprKind::Binary(_, l, r) => {
                self.expr(l);
                self.expr(r);
            }
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) | ExprKind::Bool(_) | ExprKind::OptNone | ExprKind::Null => {}
        }
    }

    fn stmts(&self, v: &mut [Stmt<'a>]) {
        for s in v.iter_mut() {
            self.stmt(s);
        }
    }

    fn stmt(&self, s: &mut Stmt<'a>) {
        match s {
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
            Stmt::Let { expr, .. } => self.expr(expr),
            // `count = count + 1` names its target in a field, not in an
            // expression, so a module that assigns its own state has to be
            // renamed here too. A local of the same name wins, as everywhere.
            Stmt::Set { name, expr, .. } => {
                if let Some(new) = self.name(name) {
                    *name = new;
                }
                self.expr(expr);
            }
            Stmt::Return { expr, .. } => {
                if let Some(e) = expr {
                    self.expr(e)
                }
            }
            Stmt::If { cond, then, els, .. } => {
                self.expr(cond);
                self.stmts(then);
                self.stmts(els);
            }
            Stmt::IfLet { expr, then, els, .. } => {
                self.expr(expr);
                self.stmts(then);
                self.stmts(els);
            }
            Stmt::While { cond, body, .. } => {
                self.expr(cond);
                self.stmts(body);
            }
            Stmt::Par { lo, hi, body, .. } => {
                self.expr(lo);
                self.expr(hi);
                self.stmts(body);
            }
            Stmt::Call { expr, .. } => self.expr(expr),
        }
    }

    fn nodes(&self, ns: &mut [crate::html::Node<'a>]) {
        for n in ns.iter_mut() {
            match n {
                crate::html::Node::Text(pieces) => self.pieces(pieces),
                crate::html::Node::Element { attrs, children, .. } => {
                    for a in attrs.iter_mut() {
                        if let Some(v) = &mut a.value {
                            self.pieces(v);
                        }
                    }
                    self.nodes(children);
                }
                crate::html::Node::If { cond, then, els } => {
                    self.expr(cond);
                    self.nodes(then);
                    self.nodes(els);
                }
                crate::html::Node::For { iter, body, .. } => {
                    self.expr(iter);
                    self.nodes(body);
                }
                crate::html::Node::Doctype => {}
            }
        }
    }

    fn pieces(&self, pieces: &mut [crate::html::Piece<'a>]) {
        for p in pieces.iter_mut() {
            if let crate::html::Piece::Hole { expr, .. } = p {
                self.expr(expr);
            }
        }
    }
}

/// Every name a local binding introduces, so a local that shadows a
/// module-level name is not renamed.
fn collect_locals<'a>(v: &[Stmt<'a>], out: &mut BTreeSet<&'a str>) {
    for s in v {
        match s {
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
            Stmt::Let { name, .. } => {
                out.insert(name);
            }
            Stmt::IfLet { name, then, els, .. } => {
                out.insert(name);
                collect_locals(then, out);
                collect_locals(els, out);
            }
            Stmt::If { then, els, .. } => {
                collect_locals(then, out);
                collect_locals(els, out);
            }
            Stmt::While { body, .. } => collect_locals(body, out),
            Stmt::Par { var, acc, body, .. } => {
                out.insert(var);
                out.insert(acc);
                collect_locals(body, out);
            }
            Stmt::Set { .. } | Stmt::Return { .. } | Stmt::Call { .. } => {}
        }
    }
}

/// Rename one file. `alias` is `None` for the entry file.
fn rename_program<'a>(p: &mut Program<'a>, alias: Option<&str>, aliases: &BTreeSet<String>) {
    let own: BTreeSet<&'a str> = p
        .functions
        .iter()
        .map(|f| f.name)
        .chain(p.states.iter().map(|s| s.name))
        .chain(p.intents.iter().map(|i| i.name))
        .chain(p.natives.iter().map(|n| n.name))
        .chain(p.type_decls.iter().map(|t| t.name))
        .collect();
    let templates: BTreeSet<&'a str> = p.html.iter().map(|h| h.name).collect();
    if let Some(a) = alias {
        for s in &mut p.states {
            s.name = mangle(a, s.name);
        }
        for t in &mut p.type_decls {
            t.name = mangle(a, t.name);
        }
        for f in &mut p.functions {
            f.name = mangle(a, f.name);
        }
        for n in &mut p.natives {
            n.name = mangle(a, n.name);
        }
        for i in &mut p.intents {
            i.name = mangle(a, i.name);
        }
        for h in &mut p.html {
            h.name = mangle(a, h.name);
        }
    }
    let r = Renamer { alias, aliases, own: &own, templates: &templates, locals: BTreeSet::new() };
    for f in &mut p.functions {
        let mut locals: BTreeSet<&'a str> = f.params.iter().map(|(n, _)| *n).collect();
        collect_locals(&f.body, &mut locals);
        r.nested(locals).stmts(&mut f.body);
    }
    for i in &mut p.intents {
        if let Some(fb) = &mut i.fallback {
            let locals: BTreeSet<&'a str> = i.params.iter().map(|(n, _)| *n).collect();
            r.nested(locals).expr(fb);
        }
    }
    r.stmts(&mut p.exec);
    // A `before` body runs in the same scope a route body does, so a call to an
    // imported module function has to resolve there too. Without this the same
    // call was E0242 in `before` and fine in a route or a function (#50).
    for b in &mut p.before {
        let mut locals: BTreeSet<&'a str> = BTreeSet::from(["req"]);
        collect_locals(&b.body, &mut locals);
        r.nested(locals).stmts(&mut b.body);
    }
    for rt in &mut p.routes {
        // A route's handler is a name in the fence line, not an expression, so
        // the renamer has to resolve it here: `api.list` becomes the merged
        // name of that function, and a bare name is the entry file's own.
        if let Some(h) = rt.handler {
            rt.handler = Some(match h.split_once('.') {
                Some((alias, rest)) if aliases.contains(alias) => mangle(alias, rest),
                _ => h,
            });
        }
        r.stmts(&mut rt.body);
    }
    for c in &mut p.commands {
        r.stmts(&mut c.body);
    }
    for t in &mut p.tests {
        let mut locals: BTreeSet<&'a str> = BTreeSet::new();
        collect_locals(&t.body, &mut locals);
        r.nested(locals).stmts(&mut t.body);
    }
    for h in &mut p.html {
        r.nodes(&mut h.nodes);
    }
}
