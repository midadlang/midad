//! One case, run in its own process.
//!
//! The parent (`runner.rs`) spawns this for every generated case and treats a
//! non-zero exit, a signal or a timeout as a finding. Running in a child is
//! what makes a hang and an abort observable: an unwinding panic, a stack
//! overflow and an `abort()` all leave the child, and the parent survives with
//! the input that caused it still on disk.
//!
//! Each stage is announced on stderr before it runs, so the last `FUZZ-STAGE`
//! line in the child's stderr names the stage that died.

use std::path::Path;

/// The stages a case goes through, in the order the CLI runs them.
pub const STAGES: &[&str] = &["parse", "check", "fmt", "project", "run"];

/// The compiled backends. Opt-in, because the C backend runs one `cc` per case.
pub const BACKEND_STAGES: &[&str] = &["jit", "native"];

pub struct Limits {
    pub stack_kb: usize,
    pub fuel: u64,
    pub budget_ms: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            stack_kb: 8 * 1024,
            fuel: 200_000,
            budget_ms: 500,
        }
    }
}

/// Run one file through the selected stages. 0 means every stage answered, 2
/// that the case file could not be read; a panic exits 101 from the hook with a
/// `FUZZ-PANIC` line on stderr.
pub fn run_file(path: &Path, stages: &[String], limits: &Limits) -> u8 {
    install_panic_hook();
    let src = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            // Not a finding: the case file is the harness's own, and a read
            // failure means the harness, not the compiler, is broken.
            eprintln!("FUZZ-SKIP\tcannot read {}: {e}", path.display());
            return 2;
        }
    };
    let selected: Vec<String> = stages.to_vec();
    let stack = limits.stack_kb.max(256) * 1024;
    let fuel = limits.fuel;
    let budget_ms = limits.budget_ms;
    // The interpreter and the checker recurse, and the sandbox runs them on a
    // sized thread for the same reason: a deep program must not exhaust the
    // stack of whatever thread it happens to start on. A stack overflow here
    // is still a finding (the child dies with a signal), but it should mean the
    // program got past every depth cap, not that the harness was stingy.
    let spawned = std::thread::Builder::new()
        .name("midad-fuzz-case".to_string())
        .stack_size(stack)
        .spawn(move || run_stages(&src, &selected, fuel, budget_ms));
    match spawned {
        Ok(handle) => handle.join().unwrap_or(101),
        Err(e) => {
            eprintln!("FUZZ-SKIP\tcould not start the case thread: {e}");
            2
        }
    }
}

fn run_stages(src: &str, stages: &[String], fuel: u64, budget_ms: u64) -> u8 {
    for stage in stages {
        eprintln!("FUZZ-STAGE\t{stage}");
        let code = match stage.as_str() {
            "parse" => {
                let _ = midad_core::parse::parse(src);
                0
            }
            "check" => {
                let _ = midad_core::analyze(src);
                0
            }
            "fmt" => {
                let _ = midad_core::fmt::format_source(src);
                0
            }
            "project" => {
                project(src);
                0
            }
            "run" => {
                run_program(src, fuel, budget_ms);
                0
            }
            "jit" => crate::native::jit(src),
            "native" => crate::native::c_backend(src, budget_ms),
            other => {
                eprintln!("FUZZ-UNKNOWN-STAGE\t{other}");
                0
            }
        };
        if code != 0 {
            return code;
        }
    }
    0
}

/// Load the case as a project entry: the same file stands in for every import
/// it names, so `imports:` resolution, cycles and the multi-file checks run on
/// generated input.
fn project(src: &str) {
    let dir = std::env::temp_dir().join(format!("midad-fuzz-project-{}", std::process::id()));
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let entry = dir.join("entry.md");
    if std::fs::write(&entry, src).is_err() {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let _ = std::fs::write(dir.join("lib.md"), src);
    let (sources, _diags) = midad_core::project::load(&entry);
    let (_prog, _d) = midad_core::project::analyze(&sources);
    let _ = midad_core::project::lint(&sources, &dir);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The sandbox's own recipe, with the panics left visible: `sandbox::run` turns
/// a panic in the interpreter into a `SandboxResult`, which is the right
/// answer for a playground and the wrong one for a fuzzer.
fn run_program(src: &str, fuel: u64, budget_ms: u64) {
    let (prog, diags) = midad_core::analyze(src);
    if diags.iter().any(|d| !d.is_warning()) {
        return;
    }
    let Some(mut prog) = prog else { return };
    // The sandbox runs one file and ignores the grants in the source; so does
    // this, because a fuzz case must not touch the machine it runs on.
    if !prog.front.imports.is_empty() {
        return;
    }
    prog.front.permissions = midad_core::ast::Permissions::default();
    prog.front.persist = None;
    let Ok(mut rt) = midad_core::runtime::Runtime::new(&prog) else {
        return;
    };
    rt.fuel = fuel;
    rt.max_depth = 128;
    rt.capture = Some(String::new());
    rt.deadline =
        Some(midad_core::clock::Instant::now() + std::time::Duration::from_millis(budget_ms));
    let _ = rt.run_main();
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let where_ = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        eprintln!("FUZZ-PANIC\t{where_}\t{}", payload(info));
        // Exiting from the hook rather than unwinding keeps the report to one
        // line and one exit code; the parent already has the input on disk.
        std::process::exit(101);
    }));
}

fn payload(info: &std::panic::PanicHookInfo<'_>) -> String {
    let p = info.payload();
    let text = if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    };
    let one_line: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .take(600)
        .collect();
    one_line
}
