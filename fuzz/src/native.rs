//! The compiled backends on the same programs.
//!
//! `case.rs` reaches the front end and the interpreter. These two stages reach
//! the newest code in the tree: the Cranelift backend (`jit`) and the C backend,
//! which writes a C file, compiles it with the system compiler, links the runtime
//! archive and runs the binary (`native`).
//!
//! A program outside a backend's subset is a refusal, not a finding: both
//! backends answer `NativeError` and the stage stops there. A finding is what the
//! assignment calls one: a panic in the compiler (the child dies and the parent
//! keeps the case), or a signal or a hang from the generated binary. A non-zero
//! exit is not a finding: a program is allowed to refuse at runtime, and the C
//! backend's refusals are the interpreter's.
//!
//! `jit` compiles but does not call: a trap in compiled code (integer division by
//! zero, an overflowing add) traps the process "for now" by design, so running
//! every generated program would turn documented behaviour into signals. The C
//! backend's binary is run, because that path refuses cleanly.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Whether a C compiler is on PATH. The C backend's own tests ask the same way
/// and skip with a printed note when it is missing.
pub fn has_cc() -> bool {
    ["cc", "gcc", "clang"].iter().any(|c| {
        Command::new(c)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

/// The program as both backends see it: no diagnostics, no imports, and the
/// default permissions, so a generated case cannot touch the machine it runs on.
fn prepared(src: &str) -> Option<midad_core::ast::Program<'_>> {
    let (prog, diags) = midad_core::analyze(src);
    if diags.iter().any(|d| !d.is_warning()) {
        return None;
    }
    let mut prog = prog?;
    if !prog.front.imports.is_empty() {
        return None;
    }
    prog.front.permissions = midad_core::ast::Permissions::default();
    prog.front.persist = None;
    Some(prog)
}

/// The Cranelift backend: compile every function the native subset covers.
pub fn jit(src: &str) -> u8 {
    let Some(prog) = prepared(src) else { return 0 };
    let _ = midad_native::compile(&prog);
    0
}

/// The C backend: build a real executable and run it. One `cc` per case, so this
/// is opt-in (`--stages parse,check,native`) and bounded by case count.
pub fn c_backend(src: &str, budget_ms: u64) -> u8 {
    let Some(prog) = prepared(src) else { return 0 };
    if !has_cc() {
        eprintln!("FUZZ-SKIP\tno C compiler on PATH: skipping the C backend");
        return 0;
    }
    let dir = std::env::temp_dir().join(format!("midad-fuzz-native-{}", std::process::id()));
    if std::fs::create_dir_all(&dir).is_err() {
        eprintln!("FUZZ-SKIP\tcould not make {}: skipping the C backend", dir.display());
        return 0;
    }
    let out = dir.join("case");
    let built = midad_native::build_program_executable(&prog, &out.to_string_lossy()).is_ok();
    if !built {
        let _ = std::fs::remove_dir_all(&dir);
        return 0;
    }
    eprintln!("FUZZ-NATIVE-BUILT\tthe C backend built and linked an executable");
    let spawned = Command::new(&out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            eprintln!("FUZZ-SKIP\tcould not start the generated binary: {e}");
            let _ = std::fs::remove_dir_all(&dir);
            return 0;
        }
    };
    // The generated binary gets the interpreter's budget plus the slack a process
    // start and exit need, so a slow machine is not a finding.
    let deadline = Instant::now() + Duration::from_millis(budget_ms.max(500) + 2_000);
    let mut code = 0;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.code().is_none() {
                    // A signal: the generated code took the process down. This is
                    // the finding the stage exists for, and it is what the parent
                    // reads to keep the case.
                    eprintln!("FUZZ-NATIVE-SIGNAL\tthe C backend's binary died on a signal");
                    code = 3;
                }
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    eprintln!("FUZZ-NATIVE-HANG\tthe C backend's binary outlived its budget");
                    code = 3;
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                eprintln!("FUZZ-SKIP\tcould not wait for the generated binary: {e}");
                break;
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    code
}
