//! midad-core: parser and static checker for Markdown-as-source programs.
//! Phases 1-2 only: no execution engine exists yet.
#![deny(clippy::unwrap_used, clippy::expect_used)]

pub mod tzif;
pub mod ast;
pub mod check;
/// The database builtins, when this build has SQLite to bind.
#[cfg(feature = "sqlite")]
#[path = "db.rs"]
pub mod db;
/// The same builtins in a build without SQLite: every call is refused by name.
#[cfg(not(feature = "sqlite"))]
#[path = "db_off.rs"]
pub mod db;
pub mod clock;
pub mod diag;
pub mod expr;
pub mod hof;
pub mod netguard;
pub mod html;
pub mod parse;
pub mod project;
pub mod runtime;
pub mod testrun;
pub mod sha256;
pub mod value;
pub mod yaml;
pub mod sandbox;
pub mod uploads;
mod vm;
pub mod fmt;

pub use diag::Diagnostic;

/// Parse and statically check a source file. Returns the program (when parsing
/// produced one) and every diagnostic found.
pub fn analyze(src: &str) -> (Option<ast::Program<'_>>, Vec<Diagnostic>) {
    match parse::parse(src) {
        Err(d) => (None, vec![d]),
        Ok((mut prog, mut diags)) => {
            hof::specialize(&mut prog, &mut diags);
            diags.extend(check::check(&prog));
            (Some(prog), diags)
        }
    }
}
