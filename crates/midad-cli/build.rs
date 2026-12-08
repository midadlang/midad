//! Link flags the `midad` binary needs.
//!
//! The interpreter resolves a program's `extern` declarations by name against
//! the process image: the shared object a project's C and C++ sources are built
//! into is loaded at run time (`src/native_ffi.rs`), and the lookup that finds
//! its symbols starts at the image. `--export-dynamic` is what keeps a symbol
//! the binary itself defines in that table; on macOS the dynamic symbol table
//! carries them by default, and the flag does not exist.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg=-Wl,--export-dynamic");
    }
}
