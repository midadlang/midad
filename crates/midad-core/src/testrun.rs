//! `test` blocks: what `midad test` runs.
//!
//! A `test:NAME` block is a body of statements that sits in the file with the
//! code it is about, so a library can ship its tests with itself. `midad test`
//! runs every block it finds in the entry file and in every file that file
//! imports, and answers one line per test.
//!
//! Each test gets its own runtime. The program's `exec` block never runs first,
//! persisted state is never written, and a state a test changes is gone before
//! the next test starts, so the order the tests are written in cannot change
//! what they prove.
//!
//! Tests run on the interpreter and only there. `Program::tests` is not compiled
//! by the C or the Cranelift backend, which is why a test body may call `assert`
//! and a compiled program may not.

use crate::ast::{Program, Type};
use crate::project::Sources;
use crate::runtime::Runtime;
// The deadline is the runtime's clock, which is `std::time::Instant` on a
// platform with an operating system and a millisecond counter on wasm32. Taking
// std's type here broke the playground's WebAssembly build, which is the only
// build that compiles this module for wasm.
use crate::clock::Instant;
use std::time::Duration;

/// What running one `test` block answered.
#[derive(Debug, Clone, PartialEq)]
pub struct TestOutcome {
    pub name: String,
    /// The file the block is written in, and the line its fence is on.
    pub file: String,
    pub line: usize,
    pub ok: bool,
    /// Where and why it failed, when it did.
    pub failure: Option<Failure>,
    /// What the test printed. A passing test's output is kept and not shown:
    /// the report is one line per test.
    pub output: String,
}

/// A failed test: the runtime's message, at the place in the file it happened.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub message: String,
    pub file: String,
    pub line: usize,
}

/// Run every `test` block in `prog`, one fresh runtime each.
///
/// `fuel` and `budget` are the limits a caller gives a program, applied per
/// test: a test that loops forever stops with a diagnostic instead of holding
/// the command.
pub fn run<'a>(prog: &'a Program<'a>, sources: &Sources, fuel: u64, budget: Duration) -> Vec<TestOutcome> {
    let mut out = Vec::with_capacity(prog.tests.len());
    for t in &prog.tests {
        let (file, line) = position(sources, t.span.start);
        let mut rt = match Runtime::new(prog) {
            Ok(r) => r,
            Err(e) => {
                // A program whose own state cannot be built fails every test for
                // the same reason, and the report says which reason once per
                // test rather than hiding it behind the first one.
                let (f, l) = position(sources, e.span.start);
                out.push(TestOutcome {
                    name: t.name.to_string(),
                    file,
                    line,
                    ok: false,
                    failure: Some(Failure { message: e.message, file: f, line: l }),
                    output: String::new(),
                });
                continue;
            }
        };
        rt.fuel = fuel;
        rt.deadline = Some(Instant::now() + budget);
        rt.capture = Some(String::new());
        let failed = rt.run_test(&t.body).err();
        let output = rt.capture.take().unwrap_or_default();
        let failure = failed.map(|e| {
            let (f, l) = position(sources, e.span.start);
            Failure { message: e.message, file: f, line: l }
        });
        out.push(TestOutcome { name: t.name.to_string(), file, line, ok: failure.is_none(), failure, output });
    }
    out
}

/// The file a byte offset falls in, and the line within that file.
fn position(sources: &Sources, off: usize) -> (String, usize) {
    let i = sources.locate(off);
    let Some(f) = sources.files.get(i) else { return (String::new(), 1) };
    let end = off.clamp(f.start, f.end);
    let line = sources.buf[f.start..end].matches('\n').count() + 1;
    (f.path.display().to_string(), line)
}

/// The builtins a `test` block may call, and the single place the checker has
/// to know about them.
///
/// `assert` and `assert_eq` exist for tests and nowhere else: `check::builtin`
/// does not carry them, so a program that calls one from `exec`, a function, a
/// route or a command is refused with `unknown function`, and only a `test`
/// body may use them.
///
/// The rules that type-check a `test` body land in `check.rs` separately. When
/// they do, the walk over `Program::tests` asks this function for each call in
/// the body, the same way it asks `check::builtin` for an ordinary one:
///
/// ```ignore
/// let sig = crate::testrun::test_builtin(name).or_else(|| crate::check::builtin(name));
/// ```
pub fn test_builtin(name: &str) -> Option<(Vec<&'static [Type]>, Type)> {
    match name {
        "assert" => Some((vec![&[Type::Bool]], Type::Void)),
        "assert_eq" => Some((vec![ANY_VALUE, ANY_VALUE], Type::Void)),
        _ => None,
    }
}

/// Every type a value can have, for a builtin that takes anything. It is the
/// same set `check.rs` calls `ALL`; that one is private to the checker, and a
/// second copy here is cheaper than widening it.
const ANY_VALUE: &[Type] = &[Type::Int, Type::Float, Type::Str, Type::Bool, Type::List, Type::Map, Type::Opt, Type::Res, Type::Any];
