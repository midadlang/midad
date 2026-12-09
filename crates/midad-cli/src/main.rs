mod lockfile;
mod new;
#[cfg(feature = "native-handlers")]
mod progress;
#[cfg(all(feature = "native-handlers", unix))]
mod native_routes;
mod native_ffi;

/// A build without `native-handlers` has no long native compile to draw a line
/// for, so the progress line is not compiled in at all. The call sites stay as
/// they are and reach these no-ops instead: there is never anything on screen,
/// so there is nothing to take down and nothing to draw.
#[cfg(not(feature = "native-handlers"))]
#[allow(dead_code)]
mod progress {
    /// Nothing is on screen, so there is nothing to clear.
    pub fn clear_now() {}

    /// A line that is never drawn.
    pub struct Progress;

    impl Progress {
        pub fn start(_phase: &'static str) -> Progress {
            Progress
        }

        pub fn finish(self) {}
    }
}
mod serve;
mod vendor;

use midad_core::project::{self, Sources};
use midad_core::runtime::Runtime;
use midad_core::Diagnostic;
use miette::{Diagnostic as MDiag, LabeledSpan, NamedSource, Report, SourceCode};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Write to stdout, and treat a closed stdout as the end of the output.
///
/// `midad --help | head` hands the process a reader that stops reading, and
/// `println!` answers that with a panic: "failed printing to stdout: Broken
/// pipe" and a backtrace over the answer. A reader that has gone away is not a
/// failure, so the output stops there and the command finishes with the exit
/// code it would have had; a long-running command keeps running and simply
/// stops writing. A write that fails for any other reason is still an error,
/// and it is reported.
fn out_write(args: std::fmt::Arguments<'_>, newline: bool) {
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    static CLOSED: AtomicBool = AtomicBool::new(false);
    if CLOSED.load(Ordering::Relaxed) {
        return;
    }
    let mut out = std::io::stdout().lock();
    let r = if newline { writeln!(out, "{args}") } else { write!(out, "{args}") };
    match r {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => CLOSED.store(true, Ordering::Relaxed),
        Err(e) => {
            eprintln!("cannot write to stdout: {e}");
            std::process::exit(1);
        }
    }
}

/// `println!` for this binary: stdout, with a closed pipe meaning "no more".
macro_rules! outln {
    () => {
        out_write(format_args!(""), true)
    };
    ($($t:tt)*) => {
        out_write(format_args!($($t)*), true)
    };
}

/// `print!` for this binary, by the same rule.
macro_rules! out {
    () => {
        out_write(format_args!(""), false)
    };
    ($($t:tt)*) => {
        out_write(format_args!($($t)*), false)
    };
}

const MAGIC: &[u8; 8] = b"MDXPACK2";
/// Bundles written before modules had names recorded every file as `start,end`
/// and are still readable: their alias is the file's module name.
const MAGIC_V1: &[u8; 8] = b"MDXPACK1";

#[derive(Debug, thiserror::Error)]
#[error("{code}: {message}")]
struct Rendered {
    code: &'static str,
    message: String,
    label: String,
    help: Option<String>,
    span: miette::SourceSpan,
    src: NamedSource<String>,
}

impl MDiag for Rendered {
    fn source_code(&self) -> Option<&dyn SourceCode> {
        Some(&self.src)
    }
    fn labels(&self) -> Option<Box<dyn Iterator<Item = LabeledSpan> + '_>> {
        Some(Box::new(std::iter::once(LabeledSpan::new_with_span(Some(self.label.clone()), self.span))))
    }
    fn help<'a>(&'a self) -> Option<Box<dyn std::fmt::Display + 'a>> {
        self.help.as_ref().map(|h| Box::new(h) as Box<dyn std::fmt::Display>)
    }
}

fn report(path: &str, src: &str, d: &Diagnostic) {
    let (line, col) = d.line_col(src);
    eprintln!("{path}:{line}:{col}");
    let start = d.start.min(src.len());
    let r = Rendered {
        code: d.code,
        message: d.message.clone(),
        label: d.label.clone(),
        help: d.help.clone(),
        span: (start, d.len.min(src.len() - start)).into(),
        src: NamedSource::new(path, src.to_string()),
    };
    eprintln!("{:?}", Report::new(r));
}

/// Render a diagnostic against the file it actually points at.
fn report_diag(sources: &Sources, d: &Diagnostic) {
    progress::clear_now();
    let (i, mut local) = sources.localize(d);
    // A module's names exist only inside the compiler; the message has to show
    // the name the user wrote, or it points at code that is nowhere on screen.
    local.message = sources.display(&local.message);
    local.label = sources.display(&local.label);
    local.help = local.help.map(|h| sources.display(&h));
    let path = sources.files.get(i).map(|f| f.path.display().to_string()).unwrap_or_else(|| "<unknown>".to_string());
    if d.is_warning() {
        eprintln!("warning: {}: {}", local.code, local.message);
        if let Some(h) = &local.help {
            eprintln!("  help: {h}");
        }
        return;
    }
    report(&path, sources.text(i), &local);
}

/// `midad check --json`: the same diagnostics the text report prints, in one
/// object with stable field names, so an editor, a linter or a model reads
/// exactly what a person reads. Every diagnostic carries `code`, `severity`,
/// `message`, `file`, `line`, `column`, `end_line`, `end_column`, `expected`,
/// `actual` and `fix`; a field that does not apply is `null`, never absent, so a
/// consumer can rely on the shape instead of guessing.
fn diag_json(sources: &Sources, d: &Diagnostic) -> serde_json::Value {
    let (i, mut local) = sources.localize(d);
    local.message = sources.display(&local.message);
    local.label = sources.display(&local.label);
    local.help = local.help.map(|h| sources.display(&h));
    let file = sources.files.get(i).map(|f| f.path.display().to_string());
    let text = sources.text(i);
    let (line, column) = local.line_col(text);
    let end = Diagnostic { start: local.start + local.len, len: 1, ..local.clone() };
    let (end_line, end_column) = end.line_col(text);
    serde_json::json!({
        "code": local.code,
        "severity": if d.is_warning() { "warning" } else { "error" },
        "message": local.message,
        "file": file,
        "line": line,
        "column": column,
        "end_line": end_line,
        "end_column": end_column,
        "expected": local.expected(),
        "actual": local.actual(),
        "fix": local.help,
    })
}

/// The value of `--flag value` in `args`.
fn flag_value(args: &[String], flag: &str) -> Option<String> {
    let i = args.iter().position(|a| a == flag)?;
    args.get(i + 1).cloned()
}

/// The first argument that is neither a flag nor the value of one. `midad vendor`
/// takes a library there and `--update` takes the dependency to refresh there,
/// so the two forms share the reader.
fn positional(args: &[String], value_flags: &[&str]) -> Option<String> {
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
            continue;
        }
        if value_flags.contains(&a.as_str()) {
            skip = true;
            continue;
        }
        if a.starts_with('-') {
            continue;
        }
        return Some(a.clone());
    }
    None
}

/// What `midad vendor` did goes to stdout; what it wants to warn about goes to
/// stderr, where a script that reads the answer does not have to parse it.
fn report_vendor(report: vendor::Report) {
    outln!("{}", report.message);
    for w in report.warnings {
        eprintln!("warning: {w}");
    }
}

fn print_check_json(sources: &Sources, diags: &[Diagnostic], lock: &[vendor::Problem], drift: &[String]) {
    let mut items: Vec<serde_json::Value> = diags.iter().map(|d| diag_json(sources, d)).collect();
    // A vendored copy that disagrees with `midad.lock` is `E0405`, a
    // project-level error with no place in a program: the code says what class
    // of problem it is, and the file it names and the command in `fix` are what
    // a reader acts on.
    for p in lock {
        items.push(serde_json::json!({
            "code": "E0405",
            "severity": "error",
            "message": p.message.clone(),
            "file": p.file.clone(),
            "line": serde_json::Value::Null,
            "column": serde_json::Value::Null,
            "end_line": serde_json::Value::Null,
            "end_column": serde_json::Value::Null,
            "expected": serde_json::Value::Null,
            "actual": serde_json::Value::Null,
            "fix": p.help.clone(),
        }));
    }
    for msg in drift {
        items.push(serde_json::json!({
            "code": "W003",
            "severity": "warning",
            "message": msg,
            "file": serde_json::Value::Null,
            "line": serde_json::Value::Null,
            "column": serde_json::Value::Null,
            "end_line": serde_json::Value::Null,
            "end_column": serde_json::Value::Null,
            "expected": serde_json::Value::Null,
            "actual": serde_json::Value::Null,
            "fix": "run `midad vendor` to copy the current files, or change the program to match the vendored ones",
        }));
    }
    let errors = items.iter().filter(|d| d["severity"] == "error").count();
    let warnings = items.len() - errors;
    let out = serde_json::json!({
        "ok": errors == 0,
        "command": "check",
        "files": sources.files.len(),
        "diagnostics": items,
        "summary": { "errors": errors, "warnings": warnings },
    });
    match serde_json::to_string_pretty(&out) {
        Ok(text) => outln!("{text}"),
        Err(_) => outln!("{{\"ok\":false,\"diagnostics\":[],\"summary\":{{\"errors\":1,\"warnings\":0}}}}"),
    }
}

/// `build --json` and `run --json` answer with the same object `check --json`
/// does, so a caller reads one shape from every command. Text mode is
/// untouched: without `--json` a command prints exactly what it always printed,
/// so nothing that parses the old output breaks.
struct CmdReport {
    command: &'static str,
    phase: &'static str,
    files: usize,
    items: Vec<serde_json::Value>,
    fields: Vec<(&'static str, serde_json::Value)>,
    errors: usize,
    warnings: usize,
}

impl CmdReport {
    fn new(command: &'static str, files: usize) -> Self {
        Self { command, phase: "load", files, items: Vec::new(), fields: Vec::new(), errors: 0, warnings: 0 }
    }

    /// A diagnostic that points at source: the object `check --json` emits.
    fn diag(&mut self, sources: &Sources, d: &Diagnostic) {
        if d.is_warning() {
            self.warnings += 1;
        } else {
            self.errors += 1;
        }
        self.items.push(diag_json(sources, d));
    }

    /// A failure with no span in the source: a flag, the toolchain, the OS.
    fn fail(&mut self, code: Option<&str>, message: String, fix: Option<&str>) {
        self.errors += 1;
        self.items.push(plain(code, "error", message, fix));
    }

    /// Advice that is not a failure, such as a backend falling back.
    fn note(&mut self, message: String) {
        self.warnings += 1;
        self.items.push(plain(None, "warning", message, None));
    }

    fn at(&mut self, phase: &'static str) {
        self.phase = phase;
    }

    fn set(&mut self, key: &'static str, value: serde_json::Value) {
        self.fields.push((key, value));
    }

    /// One object on stdout, then the exit code text mode would have returned.
    fn finish(&mut self, exit: u8) -> ExitCode {
        self.emit(exit == 0);
        ExitCode::from(exit)
    }

    /// For a server the object goes out when the server starts, so a caller
    /// knows it is up. A later fatal error can only reach stderr, because a
    /// second object would break "stdout is one object".
    fn emit(&mut self, ok: bool) {
        let mut out = serde_json::Map::new();
        out.insert("ok".into(), serde_json::Value::Bool(ok && self.errors == 0));
        out.insert("command".into(), self.command.into());
        out.insert("phase".into(), self.phase.into());
        out.insert("files".into(), self.files.into());
        for (k, v) in std::mem::take(&mut self.fields) {
            out.insert(k.into(), v);
        }
        out.insert("diagnostics".into(), serde_json::Value::Array(std::mem::take(&mut self.items)));
        out.insert("summary".into(), serde_json::json!({ "errors": self.errors, "warnings": self.warnings }));
        match serde_json::to_string_pretty(&serde_json::Value::Object(out)) {
            Ok(text) => outln!("{text}"),
            Err(_) => outln!(
                "{{\"ok\":false,\"command\":\"{}\",\"phase\":\"{}\",\"diagnostics\":[],\"summary\":{{\"errors\":1,\"warnings\":0}}}}",
                self.command, self.phase
            ),
        }
    }
}

/// A diagnostic with no source span, in the shape `diag_json` emits.
fn plain(code: Option<&str>, severity: &str, message: String, fix: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "code": code,
        "severity": severity,
        "message": message,
        "file": serde_json::Value::Null,
        "line": serde_json::Value::Null,
        "column": serde_json::Value::Null,
        "end_line": serde_json::Value::Null,
        "end_column": serde_json::Value::Null,
        "expected": serde_json::Value::Null,
        "actual": serde_json::Value::Null,
        "fix": fix,
    })
}

/// End a command on a failure that has no span: text mode prints the line it
/// always printed, json mode adds it to the object and prints that instead.
fn bail(rep: Option<CmdReport>, message: String, fix: Option<&str>, exit: u8) -> ExitCode {
    progress::clear_now();
    match rep {
        Some(mut r) => {
            r.fail(None, message, fix);
            r.finish(exit)
        }
        None => {
            eprintln!("{message}");
            ExitCode::from(exit)
        }
    }
}

/// The success that ends a command, in whichever form the caller asked for.
fn done(
    mut rep: Option<CmdReport>,
    phase: &'static str,
    fields: Vec<(&'static str, serde_json::Value)>,
    text: Option<String>,
    exit: u8,
) -> ExitCode {
    progress::clear_now();
    match rep.as_mut() {
        Some(r) => {
            r.at(phase);
            for (k, v) in fields {
                r.set(k, v);
            }
            r.finish(exit)
        }
        None => {
            if let Some(t) = text {
                outln!("{t}");
            }
            ExitCode::from(exit)
        }
    }
}

/// A runtime failure: it has a span, so json mode carries the full diagnostic.
fn rt_fail(rep: &mut Option<CmdReport>, sources: &Sources, rt: &mut Option<&mut Runtime>, e: midad_core::runtime::RuntimeError) -> ExitCode {
    let d = Diagnostic::new("R0001", e.message, e.span.start, e.span.len);
    match rep.as_mut() {
        Some(r) => {
            r.at("execute");
            if let Some(o) = rt.as_mut().and_then(|rt| rt.capture.take()).filter(|o| !o.is_empty()) {
                r.set("output", serde_json::json!(o));
            }
            r.diag(sources, &d);
            r.finish(1)
        }
        None => {
            report_diag(sources, &d);
            ExitCode::FAILURE
        }
    }
}

/// The program's own output, for a json caller: `print` filled the buffer
/// instead of writing to stdout, so it travels inside the object.
fn output_field(rt: &mut Runtime) -> Option<(&'static str, serde_json::Value)> {
    rt.capture.take().filter(|o| !o.is_empty()).map(|o| ("output", serde_json::json!(o)))
}

/// The diagnostic table, embedded in the binary.
///
/// `midad explain CODE` reads the same rows `docs/DIAGNOSTICS.md` shows, so the
/// answer a model gets and the answer a person reads cannot drift. The document
/// is the source: `src/diagnostics.md` is a byte-identical copy of it, because a
/// published crate can only embed files inside its own package, and
/// `tests/diagnostics_sync.rs` fails if the copy and the document differ. The
/// table is also what `tests/codes.rs` compares against the codes the compiler
/// emits, in both directions.
const DIAGNOSTIC_TABLE: &str = include_str!("diagnostics.md");

/// One row of the table: code, severity, message template, and the fix the
/// checker attaches.
struct CodeRow<'a> {
    code: &'a str,
    severity: &'a str,
    message: &'a str,
    fix: &'a str,
}

fn code_rows() -> Vec<CodeRow<'static>> {
    let mut out = Vec::new();
    for line in DIAGNOSTIC_TABLE.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("| `") else { continue };
        let Some((code, rest)) = rest.split_once("` | ") else { continue };
        let cells: Vec<&str> = rest.trim_end().trim_end_matches('|').split(" | ").map(str::trim).collect();
        if cells.len() != 3 {
            continue;
        }
        out.push(CodeRow { code, severity: cells[0], message: cells[1], fix: cells[2] });
    }
    out
}

/// Write to stdout without panicking when the reader has gone away: `midad
/// explain | head` is a normal thing to type, and a broken pipe is not an error
/// in the program.
fn print_lossy(text: &str) {
    use std::io::Write;
    let _ = std::io::stdout().write_all(text.as_bytes());
}

/// `midad spec [--json]`: the language in one object, built from the tables the
/// checker itself uses.
///
/// The point is that a model can read one object instead of 583 lines of prose:
/// which types exist, every builtin with the types it accepts and the one it
/// returns, the handful of operators that differ from other languages (the `/`
/// that is a float and the `idiv` that is not is the trap that broke two eval
/// references), the layout the tool enforces, and how many codes there are.
fn spec(args: &[String]) -> ExitCode {
    let json = args.iter().any(|a| a == "--json");
    let mut builtins = Vec::new();
    let mut text = String::new();
    for name in midad_core::check::BUILTIN_NAMES {
        let Some((params, ret)) = midad_core::check::builtin(name) else { continue };
        let sets: Vec<Vec<&'static str>> = params.iter().map(|set| set.iter().map(|t| t.name()).collect()).collect();
        text.push_str(&format!(
            "  {name}({}) -> {}{}\n",
            sets.iter().map(|s| s.join("|")).collect::<Vec<_>>().join(", "),
            ret.name(),
            if midad_core::check::mutates(name) { "  (changes its first argument in place)" } else { "" }
        ));
        builtins.push(serde_json::json!({
            "name": name,
            "params": sets,
            "returns": ret.name(),
            "mutates": midad_core::check::mutates(name),
        }));
    }
    // The names a type annotation accepts, filtered through the parser so the
    // list cannot name a type the language does not have.
    let types: Vec<&'static str> = ["number", "float", "string", "boolean", "list", "map", "option", "result", "any"]
        .into_iter()
        .filter(|t| midad_core::ast::Type::parse(t).is_some())
        .collect();
    let operators = serde_json::json!([
        { "op": "/", "result": "float", "note": "always a float; write idiv(a, b) for integer division" },
        { "op": "idiv(a, b)", "result": "number", "note": "integer division, floors: idiv(-7, 2) is -4" },
        { "op": "%", "result": "number", "note": "integer remainder" },
        { "op": "//", "result": "comment", "note": "`//` starts a comment; it is not integer division" },
        { "op": "==", "result": "boolean", "note": "1 == 1.0 is a compile error: numbers and floats never mix implicitly" },
        { "op": "+", "result": "string", "note": "\"a\" + 1 is a compile error (E0230); write str(1)" },
    ]);
    let layout = serde_json::json!({
        "manifest": "midad.toml",
        "entry": "main.md",
        "code": "lib/",
        "handlers": "routes/",
        "third_party": "vendor/",
        "rules": [
            "a file that mounts a `route:` block lives in routes/ or is the entry (E0402)",
            "a file under routes/ mounts a route, or a route in the entry names one of its handlers (E0403)",
            "one `module:` per file, unique across the project (E0404)",
        ],
    });
    let codes = code_rows().len();
    if json {
        let out = serde_json::json!({
            "language": "midad",
            // Two numbers, named: `version` is this binary, `language_version` is
            // the `midad:` key a program's frontmatter carries. Printing one
            // where a reader expects the other is how `midad spec` came to say
            // 0.1 while `midad --version` said 0.2.0.
            "version": env!("CARGO_PKG_VERSION"),
            "language_version": "0.1",
            "types": types,
            "builtins": builtins,
            "operators": operators,
            "layout": layout,
            "diagnostics": codes,
        });
        let rendered = serde_json::to_string_pretty(&out).unwrap_or_else(|_| "{}".to_string());
        print_lossy(&rendered);
    } else {
        let head = format!(
            "midad {}\nlanguage version: 0.1 (the `midad:` key in a program's frontmatter)\n\ntypes: {}\n\nbuiltins ({}):\n",
            env!("CARGO_PKG_VERSION"),
            types.join(" "),
            builtins.len()
        );
        print_lossy(&head);
        print_lossy(&text);
        print_lossy("\noperators:\n  / is a float; idiv(a, b) is integer division and floors\n  `//` starts a comment\n  1 == 1.0 is a compile error; numbers and floats never mix\n  \"a\" + 1 is a compile error (E0230); write str(1)\n\nlayout: midad.toml + main.md at the root, code in lib/, handlers in routes/, copies in vendor/\n");
        print_lossy(&format!("\ndiagnostics: {codes} codes; `midad explain CODE` for one, `midad explain` for all\n"));
    }
    ExitCode::SUCCESS
}

/// `midad explain [CODE] [--json]`: what one refusal means and what to do
/// instead, or the whole table. A model that got `E0402` should not have to read
/// a document to learn which file to move.
fn explain(args: &[String]) -> ExitCode {
    let json = args.iter().any(|a| a == "--json");
    let want = args.iter().find(|a| !a.starts_with('-')).map(|s| s.to_ascii_uppercase());
    let rows = code_rows();
    let row_json = |r: &CodeRow| {
        serde_json::json!({ "code": r.code, "severity": r.severity, "message": r.message, "fix": r.fix })
    };
    let mut text = String::new();
    let Some(code) = want else {
        if json {
            let all: Vec<serde_json::Value> = rows.iter().map(row_json).collect();
            text.push_str(&serde_json::json!({ "count": rows.len(), "codes": all }).to_string());
        } else {
            for r in &rows {
                text.push_str(&format!("{}  {}  {}\n", r.code, r.severity, r.message));
            }
        }
        print_lossy(&text);
        return ExitCode::SUCCESS;
    };
    let Some(row) = rows.iter().find(|r| r.code == code) else {
        eprintln!("no diagnostic code `{code}`; `midad explain` with no code lists all {} of them", rows.len());
        return ExitCode::from(2);
    };
    if json {
        text.push_str(&row_json(row).to_string());
    } else {
        text.push_str(&format!("{} ({})\n  {}\n  fix: {}\n", row.code, row.severity, row.message, row.fix));
    }
    print_lossy(&text);
    ExitCode::SUCCESS
}

/// `midad run .` reads `midad.toml`; a file path is used as given.
///
/// A directory with exactly one `.md` file and no manifest is accepted with a
/// warning rather than refused: the file is unambiguous, and refusing it would
/// punish the very first thing a new user tries.
fn resolve_entry(path: &str) -> Result<(PathBuf, Option<String>), String> {
    let p = Path::new(path);
    if !p.is_dir() {
        return Ok((p.to_path_buf(), None));
    }
    let manifest = p.join("midad.toml");
    if let Ok(text) = std::fs::read_to_string(&manifest) {
        let entry = manifest_entry(&text).ok_or_else(|| format!("{}: no `entry` under `[project]`", manifest.display()))?;
        return Ok((p.join(entry), None));
    }
    let mut mds: Vec<PathBuf> = std::fs::read_dir(p)
        .map_err(|e| format!("{}: {e}", p.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|q| q.extension().is_some_and(|x| x == "md"))
        .collect();
    mds.sort();
    match mds.len() {
        1 => {
            let only = mds.remove(0);
            let note = format!(
                "W001: {} has no midad.toml; using `{}` as the entry",
                p.display(),
                only.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            );
            Ok((only, Some(note)))
        }
        n => Err(format!(
            "{} has no midad.toml and {n} .md files; add one with `[project]` and `entry = \"main.md\"`",
            p.display()
        )),
    }
}

/// Re-run the program whenever a file in the project changes.
///
/// The program runs as a child process, not in this one: a program that calls
/// `exit()` or serves HTTP would otherwise take the watcher with it, and a
/// restart is then a kill and a spawn rather than a second copy of the whole
/// program in memory. A program that fails keeps the watcher alive, so the next
/// edit is the fix and the re-run is automatic.
///
/// What counts as a change: any `.md` file next to the entry (recursively, the
/// same set `midad fmt .` walks) and `midad.toml`. That covers the entry file,
/// its imports and a vendored library, and it does not need the program to
/// parse before it can be watched: a half-written file is exactly when the
/// watcher has to notice.
fn watch(entry: &Path) -> ExitCode {
    use std::process::{Child, Command};
    use std::time::Duration;

    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("cannot find this executable: {e}");
            return ExitCode::from(2);
        }
    };
    let args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--watch").collect();
    let mut last = watch_snapshot(entry);
    loop {
        let mut child: Child = match Command::new(&exe).args(&args).spawn() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("cannot run {}: {e}", exe.display());
                return ExitCode::from(2);
            }
        };
        loop {
            std::thread::sleep(Duration::from_millis(250));
            // A program that has already finished stays finished until a file
            // changes; its exit code is not the watcher's.
            let _ = child.try_wait();
            let now = watch_snapshot(entry);
            if now != last {
                last = now;
                let _ = child.kill();
                let _ = child.wait();
                outln!();
                break;
            }
        }
    }
}

/// Modification times and sizes of every file a run depends on. A file that
/// appears or disappears changes the map, so a new import is noticed too.
fn watch_snapshot(entry: &Path) -> Vec<(PathBuf, u64, u64)> {
    let mut files = Vec::new();
    let dir = entry.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    markdown_under(dir, &mut files);
    files.push(dir.join("midad.toml"));
    let mut out = Vec::new();
    for f in files {
        let Ok(meta) = std::fs::metadata(&f) else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let stamp = modified
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        out.push((f, stamp, meta.len()));
    }
    out.sort();
    out
}

/// Every `.md` file under `dir`, recursively. Build output and the two places
/// a project keeps files that are not its own are skipped: `.git`, `target` and
/// `node_modules`. Symlinked directories are not followed, so a link back up the
/// tree cannot loop.
fn markdown_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == ".git" || name == "target" || name == "node_modules" {
                continue;
            }
            markdown_under(&path, out);
        } else if kind.is_file() && path.extension().is_some_and(|x| x == "md") {
            out.push(path);
        }
    }
}

/// The one key a manifest needs. Written by hand rather than pulling a TOML
/// parser in for it: `[project]` followed by `entry = "main.md"`.
/// `request_budget_ms` under `[serve]` in a project's `midad.toml`: how long one
/// request may hold the runtime, in milliseconds. Absent means the default.
fn manifest_request_budget(root: &Path) -> Option<u64> {
    let text = std::fs::read_to_string(root.join("midad.toml")).ok()?;
    let mut in_serve = false;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_serve = l == "[serve]";
            continue;
        }
        if !in_serve {
            continue;
        }
        if let Some(v) = l.strip_prefix("request_budget_ms") {
            let v = v.trim_start().strip_prefix('=')?.trim();
            return v.parse().ok();
        }
    }
    None
}

/// Where a build writes when `-o` is not given. A file path loses its `.md`
/// extension, which is what every caller passed before projects were built by
/// directory. A directory has no name of its own, so `midad build . --native-all`
/// used to hand the directory to the linker as the output and failed with
/// `cannot open output file .: Is a directory`; the name now comes from
/// `[project] name` in `midad.toml`, or from the entry file's stem when the
/// manifest names no project, and the binary lands inside the directory.
fn default_output(path: &str) -> String {
    let p = Path::new(path);
    if !p.is_dir() {
        return path.trim_end_matches(".md").to_string();
    }
    let manifest = std::fs::read_to_string(p.join("midad.toml")).ok();
    let name = manifest
        .as_deref()
        .and_then(manifest_name)
        .or_else(|| {
            manifest
                .as_deref()
                .and_then(manifest_entry)
                .map(|e| Path::new(&e).file_stem().and_then(|s| s.to_str()).unwrap_or("main").to_string())
        })
        .or_else(|| p.file_name().and_then(|s| s.to_str()).map(str::to_string))
        .unwrap_or_else(|| "program".to_string());
    p.join(name).to_string_lossy().to_string()
}

/// `name` under `[project]`, the same hand-written reading as `entry`.
fn manifest_name(text: &str) -> Option<String> {
    let mut in_project = false;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_project = l == "[project]";
            continue;
        }
        if !in_project {
            continue;
        }
        if let Some(v) = l.strip_prefix("name") {
            let v = v.trim_start().strip_prefix('=')?.trim();
            let v = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))?;
            return Some(v.to_string());
        }
    }
    None
}

fn manifest_entry(text: &str) -> Option<String> {
    let mut in_project = false;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_project = l == "[project]";
            continue;
        }
        if !in_project {
            continue;
        }
        if let Some(v) = l.strip_prefix("entry") {
            let v = v.trim_start().strip_prefix('=')?.trim();
            let v = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))?;
            return Some(v.to_string());
        }
    }
    None
}

/// The terminal mark: two characters of the terminal's own font, so the
/// semicolon is a real semicolon at every width and every font size. Block art
/// cannot hold this mark at seven rows: the stem and the dot merge and it reads
/// as an exclamation mark, which is the one thing it must never be.
///
/// Only the progress line draws it. `--help` starts at `usage:`: a bare `M;`
/// line above the usage block reads as stray output to someone meeting the CLI
/// for the first time, and it was the first thing a downloaded binary printed.
/// `--version` stays one plain line, so a script can parse it.
pub(crate) const MARK: &str = "M;";

const USAGE: &str = "usage:
  midad check <file.md> [--json]        type-check, lint and audit permissions
  midad run   <file.md> [--listen ADDR] [--watch] [--json] [command args...]
                                        --watch re-runs the program when a
                                        .md file next to it changes; --json
                                        prints one object, program output in it
  midad test  <file.md|dir> [--json]    run the `test` blocks: one line per test
                                        and a count, exit 1 if any failed
  midad build <file.md|dir> [-o OUT] [--json]
                                        bundle interpreter + source into one executable
  midad build <file.md|dir> --native FN [-o OUT]
                                        AOT-compile function FN to a native executable
  midad build <file.md|dir> --native-all [-o OUT] [--backend auto|c|cranelift]
                                      AOT-compile the whole program (exec + functions);
                                      auto uses C when available, else Cranelift
  midad fmt   <path> [--check|--stdout]  a file, or a directory (every .md under it)
  midad explain [CODE] [--json]         what a diagnostic code means and the fix,
                                        or every code when none is named
  midad spec [--json]                   the language: types, every builtin with
                                        its types, the operators, the layout
  midad ast   <file.md>                 dump the AST
  midad vendor <src> [--into DIR] [--version V]
                                        copy a library's .md files in, and record
                                        it in midad.lock (default lib/<name>)
  midad vendor --update [DIR] [--version V]
                                        refresh what midad.lock records, from the
                                        source each dependency came from
  midad new   <dir>                     write a project that runs, into a new directory";

/// Returns the embedded program if this executable carries one.
///
/// The payload is the file table, one line of `start,end` ranges, then the
/// concatenated sources, so a bundled project keeps its file boundaries and
/// diagnostics still point at the right file.
fn embedded_source() -> Option<Sources> {
    let exe = std::env::current_exe().ok()?;
    let bytes = std::fs::read(exe).ok()?;
    let n = bytes.len();
    if n < 16 || (&bytes[n - 8..] != MAGIC && &bytes[n - 8..] != MAGIC_V1) {
        return None;
    }
    let len = u64::from_le_bytes(bytes[n - 16..n - 8].try_into().ok()?) as usize;
    let start = n.checked_sub(16 + len)?;
    let payload = String::from_utf8(bytes[start..n - 16].to_vec()).ok()?;
    decode_embedded(&payload)
}

fn encode_embedded(sources: &Sources) -> String {
    let mut out = String::new();
    out.push_str(&sources.files.len().to_string());
    out.push('\n');
    for (i, f) in sources.files.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        // `start,end,alias,module`: a bundle is re-analyzed when it runs, so it
        // has to carry the names the sources were written with.
        out.push_str(&format!("{},{},{},{}", f.start, f.end, f.alias, f.module));
    }
    out.push('\n');
    out.push_str(&sources.buf);
    out
}

fn decode_embedded(payload: &str) -> Option<Sources> {
    let mut it = payload.splitn(3, '\n');
    let n: usize = it.next()?.trim().parse().ok()?;
    let ranges = it.next()?;
    let buf = it.next()?.to_string();
    let mut files = Vec::with_capacity(n);
    for r in ranges.split(' ').filter(|s| !s.is_empty()) {
        let mut parts = r.split(',');
        let start = parts.next()?.parse().ok()?;
        let end = parts.next()?.parse().ok()?;
        let alias = parts.next().unwrap_or("").to_string();
        let module = parts.next().unwrap_or("").to_string();
        files.push(midad_core::project::FileEntry { path: PathBuf::from("<embedded>"), start, end, module, alias });
    }
    if files.len() != n {
        return None;
    }
    // A version 1 bundle carries no alias: fall back to each file's module.
    for f in files.iter_mut() {
        if f.alias.is_empty() {
            let text = buf.get(f.start..f.end).unwrap_or("");
            let module = midad_core::project::frontmatter_of(text).map(|m| m.module).unwrap_or_default();
            f.module = module.clone();
            f.alias = module;
        }
    }
    let aliases = files.iter().skip(1).map(|f| f.alias.clone()).collect();
    Some(Sources { buf, files, entry: 0, aliases })
}

/// Bytes of stack one interpreter frame may use, over the debug build's
/// measured cost so the depth limit fires before the stack runs out.
const STACK_PER_FRAME: usize = 64 * 1024;

/// Frames a run may nest. `MIDAD_MAX_DEPTH` changes it, and the stack the
/// interpreter runs on is sized from the same number, so raising the limit
/// raises the stack with it instead of moving the abort further out.
const DEFAULT_MAX_DEPTH: u32 = 4_096;

fn max_depth() -> u32 {
    std::env::var("MIDAD_MAX_DEPTH")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|d| *d >= 8)
        .unwrap_or(DEFAULT_MAX_DEPTH)
}

fn interpreter_stack(depth: u32) -> usize {
    depth as usize * STACK_PER_FRAME + 4 * 1024 * 1024
}

fn depth_hint() -> String {
    format!("this run allows {} nested calls; MIDAD_MAX_DEPTH raises it and the stack grows with it", max_depth())
}

/// The interpreter recurses on the thread's stack, so the whole run happens on
/// a thread whose stack holds the depth limit. Without this the limit is a
/// number the stack never reaches, and a recursive program aborts the process
/// with a stack overflow instead of stopping with a diagnostic.
fn main() -> ExitCode {
    let stack = interpreter_stack(max_depth());
    match std::thread::Builder::new().name("midad".to_string()).stack_size(stack).spawn(real_main) {
        Ok(handle) => match handle.join() {
            Ok(code) => code,
            Err(_) => ExitCode::from(101),
        },
        // No thread to spare: run here. The limit still applies; the stack
        // under it is just smaller than the limit assumes.
        Err(_) => real_main(),
    }
}

fn real_main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--version` and `--help` before anything else: an install script checks
    // the version to prove the binary it copied runs.
    match args.first().map(String::as_str) {
        Some("--version" | "-V" | "version") => {
            outln!("midad {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--help" | "-h" | "help") => {
            outln!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    if let Some(sources) = embedded_source() {
        let sources: &'static Sources = Box::leak(Box::new(sources));
        let rep = if args.iter().any(|f| f == "--json") { Some(CmdReport::new("run", sources.files.len())) } else { None };
        return run(sources, &args, rep);
    }
    let (cmd, rest) = match args.split_first() {
        Some((c, r)) => (c.as_str(), r),
        None => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    // `new` takes a directory that does not exist yet, so it runs before the
    // entry file is resolved: there is no program to resolve.
    if cmd == "new" {
        let Some(dir) = rest.first().map(String::as_str) else {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        };
        return match new::create(dir) {
            Ok(msg) => {
                outln!("{msg}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    // `spec` describes the language, not a program.
    if cmd == "spec" {
        return spec(rest);
    }
    // `explain` reads the diagnostic table, not a program: it runs before the
    // entry file is resolved.
    if cmd == "explain" {
        return explain(rest);
    }
    // `vendor` takes a library directory, not a program, so it runs before the
    // entry file is resolved: there is no entry file to resolve.
    if cmd == "vendor" {
        let update = rest.iter().any(|a| a == "--update");
        let version = flag_value(rest, "--version");
        if update {
            let target = positional(rest, &["--version"]);
            return match vendor::update(target.as_deref(), version.as_deref()) {
                Ok(report) => {
                    report_vendor(report);
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::FAILURE
                }
            };
        }
        let Some(src) = positional(rest, &["--into", "--version"]) else {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        };
        let into = flag_value(rest, "--into");
        return match vendor::vendor(&src, into.as_deref(), version.as_deref()) {
            Ok(report) => {
                report_vendor(report);
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    let path_idx = rest.iter().enumerate().position(|(i, a)| !a.starts_with('-') && (i == 0 || (rest[i - 1] != "-o" && rest[i - 1] != "--listen" && rest[i - 1] != "--backend")));
    let Some(path) = path_idx.and_then(|i| rest.get(i)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let (entry, entry_warning) = match resolve_entry(path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if let Some(w) = &entry_warning {
        eprintln!("{w}");
    }
    let flags_owned: Vec<String> = rest.iter().enumerate().filter(|(i, _)| Some(*i) != path_idx).map(|(_, a)| a.clone()).collect();
    let flags = &flags_owned[..];
    match cmd {
        "check" | "ast" => {
            let as_json = cmd == "check" && flags.iter().any(|f| f == "--json");
            let (sources, import_diags) = project::load(&entry);
            if !import_diags.is_empty() {
                if as_json {
                    print_check_json(&sources, &import_diags, &[], &[]);
                } else {
                    for d in &import_diags {
                        report_diag(&sources, d);
                    }
                    eprintln!("{} error(s)", import_diags.len());
                }
                return ExitCode::FAILURE;
            }
            let (prog, diags) = project::analyze(&sources);
            let root = project::root_of(&entry);
            let mut all = diags;
            all.extend(project::lint(&sources, &root));
            let diag_errors = all.iter().filter(|d| !d.is_warning()).count();
            // A vendored copy that no longer matches what was vendored is the
            // one thing a project with no package manager cannot see for
            // itself, so `check` says it: a warning for a copy nothing records,
            // and a refusal for a copy `midad.lock` records and disagrees with.
            let (lock_problems, drift) = vendor::audit(&root);
            let errors = diag_errors + lock_problems.len();
            let warnings = all.len() - diag_errors + drift.len();
            if as_json {
                print_check_json(&sources, &all, &lock_problems, &drift);
            } else {
                for d in &all {
                    report_diag(&sources, d);
                }
                for p in &lock_problems {
                    eprintln!("error: E0405: {}", p.message);
                    eprintln!("  help: {}", p.help);
                }
                for msg in &drift {
                    eprintln!("W003: {msg}");
                }
            }
            if errors > 0 {
                if !as_json {
                    eprintln!("{errors} error(s), {warnings} warning(s)");
                }
                return ExitCode::FAILURE;
            }
            if as_json {
                return ExitCode::SUCCESS;
            }
            if warnings > 0 {
                eprintln!("{warnings} warning(s)");
            }
            if cmd == "ast" {
                // The debug dump of a large program is megabytes, so it is the
                // one output here that reliably meets a closed pipe (`| head`).
                // print_lossy ignores the write error instead of panicking.
                print_lossy(&format!("{prog:#?}\n"));
            } else if sources.files.len() > 1 {
                outln!("{path}: ok ({} files)", sources.files.len());
            } else {
                outln!("{path}: ok");
            }
            ExitCode::SUCCESS
        }
        "fmt" => {
            let check = flags.iter().any(|f| f == "--check");
            let stdout = flags.iter().any(|f| f == "--stdout");
            if Path::new(path).is_dir() {
                // A project is a directory: format every `.md` under it, so one
                // command covers the entry file, its imports and the libraries
                // it vendored, instead of the user listing them.
                if stdout {
                    eprintln!("`--stdout` formats one file; give a file, not a directory");
                    return ExitCode::from(2);
                }
                let mut files = Vec::new();
                markdown_under(Path::new(path), &mut files);
                files.sort();
                if files.is_empty() {
                    eprintln!("no .md files under {path}");
                    return ExitCode::FAILURE;
                }
                let mut changed = 0usize;
                for file in &files {
                    let shown = file.display();
                    let src = match std::fs::read_to_string(file) {
                        Ok(s) => s,
                        Err(e) => {
                            eprintln!("cannot read {shown}: {e}");
                            return ExitCode::from(2);
                        }
                    };
                    let out = midad_core::fmt::format_source(&src);
                    if out == src {
                        continue;
                    }
                    changed += 1;
                    if check {
                        eprintln!("{shown}: would reformat");
                        continue;
                    }
                    if let Err(e) = std::fs::write(file, out) {
                        eprintln!("cannot write {shown}: {e}");
                        return ExitCode::from(2);
                    }
                    outln!("{shown}: formatted");
                }
                if check && changed > 0 {
                    eprintln!("{changed} of {} file(s) would change", files.len());
                    return ExitCode::FAILURE;
                }
                if !check {
                    outln!("{changed} of {} file(s) formatted", files.len());
                }
                return ExitCode::SUCCESS;
            }
            let src = match std::fs::read_to_string(path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("cannot read {path}: {e}");
                    return ExitCode::from(2);
                }
            };
            let out = midad_core::fmt::format_source(&src);
            if stdout {
                out!("{out}");
            } else if check {
                if out != src {
                    eprintln!("{path}: would reformat");
                    return ExitCode::FAILURE;
                }
            } else if out != src {
                if let Err(e) = std::fs::write(path, out) {
                    eprintln!("cannot write {path}: {e}");
                    return ExitCode::from(2);
                }
                outln!("{path}: formatted");
            }
            ExitCode::SUCCESS
        }
        "run" => {
            let json = flags.iter().any(|f| f == "--json");
            if flags.iter().any(|f| f == "--watch") {
                if json {
                    return bail(
                        None,
                        "--json does not apply to --watch: watch streams a running program".to_string(),
                        Some("drop --json, or run without --watch for one object"),
                        2,
                    );
                }
                return watch(&entry);
            }
            let (sources, import_diags) = project::load(&entry);
            let mut rep = if json { Some(CmdReport::new("run", sources.files.len())) } else { None };
            if !import_diags.is_empty() {
                for d in &import_diags {
                    match rep.as_mut() {
                        Some(r) => r.diag(&sources, d),
                        None => report_diag(&sources, d),
                    }
                }
                return match rep {
                    Some(mut r) => r.finish(1),
                    None => {
                        eprintln!("{} error(s); not running", import_diags.len());
                        ExitCode::FAILURE
                    }
                };
            }
            // The program lives for the whole process; leaking gives it a
            // 'static lifetime so the HTTP server can share it across threads.
            let sources: &'static Sources = Box::leak(Box::new(sources));
            run(sources, flags, rep)
        }
        "test" => {
            let json = flags.iter().any(|f| f == "--json");
            let (sources, import_diags) = project::load(&entry);
            let mut rep = if json { Some(CmdReport::new("test", sources.files.len())) } else { None };
            if !import_diags.is_empty() {
                for d in &import_diags {
                    match rep.as_mut() {
                        Some(r) => r.diag(&sources, d),
                        None => report_diag(&sources, d),
                    }
                }
                return match rep {
                    Some(mut r) => r.finish(1),
                    None => {
                        eprintln!("{} error(s); not running any test", import_diags.len());
                        ExitCode::FAILURE
                    }
                };
            }
            let sources: &'static Sources = Box::leak(Box::new(sources));
            test(sources, rep)
        }
        "build" => {
            let json = flags.iter().any(|f| f == "--json");
            let (sources, import_diags) = project::load(&entry);
            let mut rep = if json { Some(CmdReport::new("build", sources.files.len())) } else { None };
            if !import_diags.is_empty() {
                for d in &import_diags {
                    match rep.as_mut() {
                        Some(r) => r.diag(&sources, d),
                        None => report_diag(&sources, d),
                    }
                }
                return match rep {
                    Some(mut r) => r.finish(1),
                    None => {
                        eprintln!("{} error(s)", import_diags.len());
                        ExitCode::FAILURE
                    }
                };
            }
            build(&sources, path, flags, rep)
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn test(sources: &'static Sources, mut rep: Option<CmdReport>) -> ExitCode {
    let (prog, diags) = project::analyze(sources);
    // The same lints `run` applies: a program that cannot run cannot be tested,
    // and a warning that would be printed by `run` is printed here too.
    let root = sources.files.get(sources.entry).map(|f| project::root_of(&f.path)).unwrap_or_else(|| PathBuf::from("."));
    let mut diags = diags;
    diags.extend(project::lint(sources, &root));
    // `midad test` does not run the program, so the rule that asks a program for
    // something to run does not apply to it: a file whose only content is tests
    // is a library, and running its tests is the whole point. Every other
    // diagnostic stands, including whatever the checker learns to say about a
    // test's body.
    diags.retain(|d| d.code != "E0222");
    for d in &diags {
        match rep.as_mut() {
            Some(r) => r.diag(sources, d),
            None => report_diag(sources, d),
        }
    }
    if let Some(r) = rep.as_mut() {
        r.at("check");
    }
    let errors = diags.iter().filter(|d| !d.is_warning()).count();
    let prog = match (prog, errors) {
        (Some(p), 0) => p,
        _ => {
            return match rep {
                Some(mut r) => r.finish(1),
                None => {
                    eprintln!("{errors} error(s); not running any test");
                    ExitCode::FAILURE
                }
            };
        }
    };
    let shown = sources.files.get(sources.entry).map(|f| f.path.display().to_string()).unwrap_or_default();
    if prog.tests.is_empty() {
        // Not an error: a project with no tests is a project, and a runner that
        // failed on it would make `midad test` unusable before the first test is
        // written. It says so instead of printing nothing.
        return done(
            rep,
            "test",
            vec![("tests", serde_json::json!([])), ("passed", serde_json::json!(0)), ("failed", serde_json::json!(0))],
            Some(format!("{shown}: no test blocks")),
            0,
        );
    }
    let prog: &'static midad_core::ast::Program<'static> = Box::leak(Box::new(prog));
    let outcomes = midad_core::testrun::run(prog, sources, RUN_FUEL, run_budget());
    let passed = outcomes.iter().filter(|o| o.ok).count();
    let failed = outcomes.len() - passed;
    if rep.is_none() {
        for o in &outcomes {
            outln!("{}  {}  {}:{}", if o.ok { "ok  " } else { "FAIL" }, o.name, o.file, o.line);
            if let Some(f) = &o.failure {
                outln!("      {}", f.message);
                if f.file != o.file || f.line != o.line {
                    outln!("      at {}:{}", f.file, f.line);
                }
            }
            if !o.ok {
                for line in o.output.lines() {
                    outln!("      | {line}");
                }
            }
        }
        if failed == 0 {
            outln!("{passed} passed");
        } else {
            outln!("{passed} passed, {failed} failed");
        }
    }
    let tests: Vec<serde_json::Value> = outcomes
        .iter()
        .map(|o| {
            serde_json::json!({
                "name": o.name,
                "file": o.file,
                "line": o.line,
                "ok": o.ok,
                "message": o.failure.as_ref().map(|f| f.message.clone()),
                "failure_file": o.failure.as_ref().map(|f| f.file.clone()),
                "failure_line": o.failure.as_ref().map(|f| f.line),
                "output": o.output,
            })
        })
        .collect();
    done(
        rep,
        "test",
        vec![("tests", serde_json::json!(tests)), ("passed", serde_json::json!(passed)), ("failed", serde_json::json!(failed))],
        None,
        if failed == 0 { 0 } else { 1 },
    )
}

fn build(sources: &Sources, path: &str, flags: &[String], mut rep: Option<CmdReport>) -> ExitCode {
    let (prog, diags) = project::analyze(sources);
    for d in &diags {
        match rep.as_mut() {
            Some(r) => r.diag(sources, d),
            None => report_diag(sources, d),
        }
    }
    if let Some(r) = rep.as_mut() {
        r.at("check");
    }
    // Warnings do not stop a build; they are advice, and a program that runs
    // with a lint in it still runs.
    if diags.iter().any(|d| !d.is_warning()) {
        return match rep {
            Some(mut r) => r.finish(1),
            None => ExitCode::FAILURE,
        };
    }
    let out = flags
        .iter()
        .position(|f| f == "-o")
        .and_then(|i| flags.get(i + 1))
        .cloned()
        .unwrap_or_else(|| default_output(path));
    // Everything past this point is the long, silent half of a build: emitting
    // C, running `cc`, linking. The line is what says it is still working.
    // Held until the function returns; dropping it erases the line.
    let _progress = progress::Progress::start(if flags.iter().any(|f| f == "--native-all" || f == "--native") {
        "compiling"
    } else {
        "writing the bundle"
    });
    if flags.iter().any(|f| f == "--native-all") {
        let Some(prog) = prog else {
            return bail(rep, "parse failed".to_string(), None, 1);
        };
        // A project's own C and C++ sources are part of its build. They are
        // read before the backend is chosen, so a manifest that names a file
        // that is not there is reported as that, not as a linker error.
        let root = sources
            .files
            .get(sources.entry)
            .map(|f| project::root_of(&f.path))
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let native = match midad_native::native_sources::NativeSources::load(&root) {
            Ok(n) => n,
            Err(e) => return bail(rep, format!("{e}"), None, 1),
        };
        // The symbols the program declares `extern`, taken from the
        // declarations the checker holds: the C symbol each one names, and the
        // file its own span lands in, so a link that cannot find a symbol names
        // the declaration that asked for it. Nothing is read back out of the
        // source text.
        let declared: Vec<(String, String)> = {
            let mut out: Vec<(String, String)> = Vec::new();
            for n in prog.natives.iter().filter(|n| n.lib.is_empty()) {
                if out.iter().any(|(s, _)| s == n.symbol) {
                    continue;
                }
                let file = sources.files[sources.locate(n.span.start)].path.display().to_string();
                out.push((n.symbol.to_string(), file));
            }
            out
        };
        let backend = flags
            .iter()
            .position(|f| f == "--backend")
            .and_then(|i| flags.get(i + 1))
            .map(String::as_str)
            .unwrap_or("auto");
        if let Some(r) = rep.as_mut() {
            r.at("backend");
        }
        match backend {
            "c" => {
                return match midad_native::c_backend::build_program_c_native(&prog, &out, &native, &declared) {
                    Ok(()) => done(
                        rep,
                        "done",
                        vec![("out", serde_json::json!(out)), ("backend", serde_json::json!("c"))],
                        Some(format!("built {out} (native executable via C, whole program)")),
                        0,
                    ),
                    Err(midad_native::NativeError::Unsupported(why)) => bail(
                        rep,
                        format!(
                            "no native build for this program: the C backend does not cover it: {why}; `--native-all` without `--backend` tries Cranelift, and `midad run` runs it in the interpreter"
                        ),
                        None,
                        1,
                    ),
                    Err(e) => bail(rep, format!("the C backend could not build it: {e}"), None, 1),
                };
            }
            "cranelift" | "clif" => {}
            "auto" => {
                // The C path is the measured-faster one, so it is the default
                // when a C compiler is available. A construct it does not cover
                // falls back to the Cranelift path, and the build says so.
                match midad_native::c_backend::build_program_c_native(&prog, &out, &native, &declared) {
                    Ok(()) => {
                        return done(
                            rep,
                            "done",
                            vec![("out", serde_json::json!(out)), ("backend", serde_json::json!("c"))],
                            Some(format!("built {out} (native executable via C, whole program)")),
                            0,
                        );
                    }
                    Err(midad_native::NativeError::Unsupported(why)) => {
                        // The note used to say "using the Cranelift backend"
                        // before the attempt, so a program that neither backend
                        // covers was told it was falling back and then failed
                        // with "unsupported in native subset". The attempt comes
                        // first now, and the message describes what happened.
                        return match midad_native::build_program_executable(&prog, &out) {
                            Ok(()) => {
                                if let Some(r) = rep.as_mut() {
                                    r.note(format!(
                                        "the C backend does not cover this program: {why}; the Cranelift backend built it"
                                    ));
                                }
                                done(
                                    rep,
                                    "done",
                                    vec![
                                        ("out", serde_json::json!(out)),
                                        ("backend", serde_json::json!("cranelift")),
                                    ],
                                    Some(format!(
                                        "built {out} (native executable via Cranelift; the C backend does not cover it: {why})"
                                    )),
                                    0,
                                )
                            }
                            Err(e) => bail(
                                rep,
                                format!(
                                    "no native build for this program: the C backend does not cover it: {why}; the Cranelift backend refused it too: {e}; `midad run` runs it in the interpreter"
                                ),
                                None,
                                1,
                            ),
                        };
                    }
                    Err(e) => {
                        return bail(rep, format!("the C backend could not build it: {e}"), None, 1);
                    }
                }
            }
            other => {
                return bail(
                    rep,
                    format!("unknown --backend {other}: use auto, c or cranelift"),
                    None,
                    2,
                );
            }
        }
        return match midad_native::build_program_executable(&prog, &out) {
            Ok(()) => done(
                rep,
                "done",
                vec![("out", serde_json::json!(out)), ("backend", serde_json::json!("cranelift"))],
                Some(format!("built {out} (native executable, whole program)")),
                0,
            ),
            Err(midad_native::NativeError::Unsupported(why)) => bail(
                rep,
                format!(
                    "no native build for this program: the Cranelift backend does not cover it: {why}; `midad run` runs it in the interpreter"
                ),
                None,
                1,
            ),
            Err(e) => bail(rep, format!("native build failed: {e}"), None, 1),
        };
    }
    if let Some(npos) = flags.iter().position(|f| f == "--native") {
        let Some(entry) = flags.get(npos + 1) else {
            return bail(rep, "--native needs a function name".to_string(), None, 2);
        };
        let Some(prog) = prog else {
            return bail(rep, "parse failed".to_string(), None, 1);
        };
        return match midad_native::build_executable(&prog, entry, &out) {
            Ok(()) => done(
                rep,
                "done",
                vec![
                    ("out", serde_json::json!(out)),
                    ("backend", serde_json::json!("cranelift")),
                    ("entry", serde_json::json!(entry)),
                ],
                Some(format!("built {out} (native executable)")),
                0,
            ),
            Err(midad_native::NativeError::Unsupported(why)) => bail(
                rep,
                format!("no native build for `{entry}`: the Cranelift backend does not cover it: {why}"),
                None,
                1,
            ),
            Err(e) => bail(rep, format!("native build failed: {e}"), None, 1),
        };
    }
    let payload = encode_embedded(sources);
    let go = || -> std::io::Result<()> {
        let exe = std::env::current_exe()?;
        let mut bytes = std::fs::read(exe)?;
        bytes.extend_from_slice(payload.as_bytes());
        bytes.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        bytes.extend_from_slice(MAGIC);
        std::fs::write(&out, bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    };
    match go() {
        Ok(()) => done(
            rep,
            "done",
            vec![("out", serde_json::json!(out)), ("backend", serde_json::json!("bundle"))],
            Some(format!("built {out} (interpreter + source bundle; not a native compile)")),
            0,
        ),
        Err(e) => bail(rep, format!("build failed: {e}"), None, 1),
    }
}

/// What a plain `midad run` may spend before it stops: two minutes, or ten
/// billion steps if the deadline check cannot reach them first. A program that
/// serves is exempt, because a server is supposed to run forever, and so is a
/// request, which has its own smaller budget in `serve.rs`. `--no-limit` turns
/// this off for a program whose run time is the point, which is what the bench
/// harness passes.
const RUN_BUDGET: std::time::Duration = std::time::Duration::from_secs(120);
const RUN_FUEL: u64 = 10_000_000_000;

/// The run budget in milliseconds, for a test that cannot wait two minutes.
fn run_budget() -> std::time::Duration {
    std::env::var("MIDAD_RUN_BUDGET_MS").ok().and_then(|v| v.parse::<u64>().ok()).map(std::time::Duration::from_millis).unwrap_or(RUN_BUDGET)
}

fn run(sources: &'static Sources, flags: &[String], mut rep: Option<CmdReport>) -> ExitCode {
    let (prog, diags) = project::analyze(sources);
    // `check` runs the project lints as well, and a lint that changes what code
    // runs cannot be the one thing `run` leaves out: an import outside the
    // project layout means the file that executes is not the file a reader of
    // the project sees. Warnings still do not stop the program.
    let root = sources.files.get(sources.entry).map(|f| project::root_of(&f.path)).unwrap_or_else(|| std::path::PathBuf::from("."));
    let mut diags = diags;
    diags.extend(project::lint(sources, &root));
    for d in &diags {
        match rep.as_mut() {
            Some(r) => r.diag(sources, d),
            None => report_diag(sources, d),
        }
    }
    if let Some(r) = rep.as_mut() {
        r.at("check");
    }
    let errors = diags.iter().filter(|d| !d.is_warning()).count();
    let prog = match (prog, errors) {
        (Some(p), 0) => Box::leak(Box::new(p)),
        _ => {
            return match rep {
                Some(mut r) => r.finish(1),
                None => {
                    eprintln!("{errors} error(s); not running");
                    ExitCode::FAILURE
                }
            };
        }
    };
    // A project that carries C or C++ sources has to have them in the process
    // before the program starts: the interpreter resolves an `extern` symbol by
    // name against the image, and the sources are what put it there.
    match midad_native::native_sources::NativeSources::load(&root) {
        Ok(native) if !native.sources.is_empty() => {
            let progress = progress::Progress::start("compiling native sources");
            let loaded = native_ffi::load(&native);
            progress.finish();
            if let Err(e) = loaded {
                return bail(rep, format!("native sources: {e}"), None, 1);
            }
        }
        Ok(_) => {}
        Err(e) => return bail(rep, format!("{e}"), None, 1),
    }
    let mut listen_override: Option<String> = None;
    let mut native_handlers: Option<bool> = None;
    let mut no_limit = false;
    let mut request_budget: Option<u64> = None;
    let mut positional: Vec<String> = vec![];
    let mut i = 0;
    while i < flags.len() {
        if flags[i] == "--listen" {
            listen_override = flags.get(i + 1).cloned();
            i += 2;
        } else if flags[i] == "--native-handlers" {
            native_handlers = Some(true);
            i += 1;
        } else if flags[i] == "--no-native-handlers" {
            native_handlers = Some(false);
            i += 1;
        } else if flags[i] == "--json" {
            i += 1;
        } else if flags[i] == "--no-limit" {
            no_limit = true;
            i += 1;
        } else if flags[i] == "--request-budget" {
            let Some(v) = flags.get(i + 1) else {
                return bail(rep, "--request-budget needs a value in milliseconds, e.g. --request-budget 10000".to_string(), None, 2);
            };
            match v.parse::<u64>() {
                Ok(ms) if ms > 0 => request_budget = Some(ms),
                _ => {
                    return bail(
                        rep,
                        format!("--request-budget {v} is not a number of milliseconds"),
                        Some("write a whole number above zero, e.g. --request-budget 10000"),
                        2,
                    );
                }
            }
            i += 2;
        } else {
            positional.push(flags[i].clone());
            i += 1;
        }
    }
    // What one request may spend: the flag wins, then `[serve]
    // request_budget_ms` in `midad.toml`, then the 2000 ms / 50M-step default.
    let budget = match request_budget {
        Some(ms) => serve::RequestBudget::from_ms(ms),
        None => match manifest_request_budget(&root) {
            Some(ms) => serve::RequestBudget::from_ms(ms),
            None => serve::RequestBudget::default(),
        },
    };
    let mut rt = match Runtime::new(prog) {
        Ok(mut r) => {
            r.max_depth = max_depth();
            r.depth_hint = Some(depth_hint());
            r
        }
        Err(e) => return rt_fail(&mut rep, sources, &mut None, e),
    };
    // Everything that is not a server gets a budget: an `exec` block that loops
    // forever stops with a diagnostic instead of pinning a core until someone
    // kills it. A server is exempt - a program with routes or a granted listen
    // address is meant to keep running - and so is a `--no-limit` run.
    let serving = listen_override.is_some() || !prog.routes.is_empty() || !prog.front.permissions.listen.is_empty();
    if !no_limit && !serving {
        let budget = run_budget();
        rt.fuel = RUN_FUEL;
        rt.deadline = Some(std::time::Instant::now() + budget);
        rt.budget_hint = Some(format!(
            "this run stops after {} second(s); pass --no-limit to let it run as long as it needs",
            budget.as_secs_f32()
        ));
    }
    // A json caller reads the program's output from the object, so `print`
    // fills a buffer instead of writing to stdout. A server keeps streaming:
    // its output belongs to the requests, not to one object.
    if rep.is_some() && prog.routes.is_empty() {
        rt.capture = Some(String::new());
    }
    if let Some(cmd) = positional.first() {
        if prog.commands.iter().any(|c| c.name == cmd) {
            return match rt.run_command(cmd, positional[1..].to_vec()) {
                Ok(_) => {
                    let mut fields = vec![("command_name", serde_json::json!(cmd))];
                    if let Some(f) = output_field(&mut rt) {
                        fields.push(f);
                    }
                    done(rep.take(), "execute", fields, None, 0)
                }
                Err(e) => rt_fail(&mut rep, sources, &mut Some(&mut rt), e),
            };
        }
        return bail(
            rep,
            format!("unknown command `{cmd}`"),
            Some("run `midad check` to list the commands the program declares"),
            2,
        );
    }
    if let Err(e) = rt.run_main() {
        return rt_fail(&mut rep, sources, &mut Some(&mut rt), e);
    }
    if prog.routes.is_empty() {
        let mut fields = Vec::new();
        if let Some(f) = output_field(&mut rt) {
            fields.push(f);
        }
        return done(rep.take(), "execute", fields, None, 0);
    }
    // A program that serves gets compiled route handlers unless it says
    // otherwise. The flag was opt-in while the backend was new; the interpreter
    // is several times slower on the same route, and a compiled handler is what
    // the server rows in BENCHMARKS.md measure. A build without a C compiler, or
    // a handler the C backend refuses by name, falls back to the interpreter
    // with one line on stderr instead of failing to serve. Asking for it
    // explicitly still fails loudly, because then the caller meant it.
    let serving = listen_override.is_some() || !prog.front.permissions.listen.is_empty();
    let want_native = native_handlers.unwrap_or(serving);
    if want_native {
        #[cfg(all(feature = "native-handlers", unix))]
        {
            let progress = progress::Progress::start("compiling route handlers");
            let loaded = native_routes::load_with_budget(prog, budget);
            progress.finish();
            match loaded {
                Ok(n) => {
                    eprintln!("midad: route handlers run as native code: {}", n.names().join(", "));
                    rt.route_backend = Some(Box::new(n));
                }
                Err(e) if native_handlers == Some(true) => {
                    return bail(rep, format!("--native-handlers: {e}"), None, 1);
                }
                Err(e) => eprintln!("midad: route handlers stay interpreted: {e}"),
            }
        }
        // A build without the feature, or one off Unix, has no route backend to
        // load, so the load is empty and every route stays interpreted. Asking
        // for the backend by name still fails loudly, because then the caller
        // meant it.
        #[cfg(not(all(feature = "native-handlers", unix)))]
        {
            if native_handlers == Some(true) {
                return bail(
                    rep,
                    "--native-handlers: this build of midad does not include it (build with the `native-handlers` feature; Unix only)".to_string(),
                    None,
                    1,
                );
            }
        }
    }
    let granted = &prog.front.permissions.listen;
    let addr = match listen_override {
        Some(a) if midad_core::check::has_perm(granted, &a) => a,
        Some(a) => {
            return bail(
                rep,
                format!("--listen {a} is not granted by `permissions.listen` in the frontmatter"),
                Some("add that address to `permissions.listen`, or listen on one that is granted"),
                1,
            );
        }
        None => granted.iter().find(|g| *g != "*").cloned().unwrap_or_else(|| "127.0.0.1:8080".to_string()),
    };
    // A program with no `state:` keeps nothing between requests, so one
    // interpreter per core can answer at once. Native handlers and programs
    // with state keep the single interpreter.
    let mut extra = Vec::new();
    if prog.states.is_empty() && rt.route_backend.is_none() {
        // MIDAD_WORKERS overrides the count (1 turns the pool off)
        let cores = std::env::var("MIDAD_WORKERS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1))
            .clamp(1, 64);
        for _ in 1..cores {
            match Runtime::new(prog) {
                Ok(mut r) => {
                    r.max_depth = max_depth();
                    r.depth_hint = Some(depth_hint());
                    extra.push(r)
                }
                Err(e) => return rt_fail(&mut rep, sources, &mut None, e),
            }
        }
    }
    // The server object goes out now, while it is still true that the server
    // starts: a caller that reads stdout learns the address before the first
    // request, instead of waiting for a process that never exits.
    if let Some(r) = rep.as_mut() {
        r.at("serving");
        r.set("listen", serde_json::json!(addr));
        r.set("workers", serde_json::json!(extra.len() + 1));
        r.emit(true);
    }
    match serve::serve(rt, extra, &addr, prog.front.static_dir.as_deref(), budget) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
