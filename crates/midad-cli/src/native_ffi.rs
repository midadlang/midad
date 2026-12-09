//! The C and C++ half of a project, for the interpreted run.
//!
//! `midad build --native-all` links a project's C and C++ sources into the
//! executable it produces, so an `extern "C" fn` is an ordinary call by the
//! time the program runs. The interpreter cannot do that: the program is
//! already running. So the same sources are built into a shared object and
//! loaded into this process before the program starts, which is what puts the
//! symbols where the interpreter's lookup can find them.
//!
//! The object is loaded with `RTLD_GLOBAL` on purpose. A program's `extern`
//! declarations are resolved by name against the process image, and a library
//! loaded with the default `RTLD_LOCAL` is not part of that image: the symbols
//! would be in the process and invisible to the lookup.

use std::path::{Path, PathBuf};

use midad_core::project::Sources;
use midad_native::native_sources::NativeSources;

/// Build the project's C and C++ sources into a shared object and load it into
/// this process. Answers the object's path when there was something to build,
/// and `None` when the project has no native sources.
///
/// The handle is never closed: the symbols have to stay in the process for as
/// long as the program runs.
pub fn load(native: &NativeSources) -> Result<Option<PathBuf>, String> {
    if native.sources.is_empty() {
        return Ok(None);
    }
    let dir = shared_dir(&native.root);
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let name = native
        .root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("program");
    let lib = dir.join(format!("lib{name}.{}", std::env::consts::DLL_EXTENSION));
    native.build_shared(&lib).map_err(|e| e.to_string())?;
    open(&lib)?;
    Ok(Some(lib))
}

/// One directory per project, so two projects in the same session do not
/// overwrite each other's object.
fn shared_dir(root: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    root.hash(&mut h);
    std::env::temp_dir().join("midad-native-libs").join(format!("{:016x}", h.finish()))
}

/// Load `path` so that its symbols are visible to a lookup that starts at the
/// process image.
#[cfg(unix)]
fn open(path: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    static KEPT: std::sync::atomic::AtomicPtr<std::ffi::c_void> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| format!("{} has a NUL in its path", path.display()))?;
    // SAFETY: `c` is a valid NUL-terminated path and outlives the call. The
    // handle is stored rather than dropped, and never passed to `dlclose`.
    let handle = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
    if handle.is_null() {
        // SAFETY: `dlerror` answers the last error for this thread, as a C
        // string or null when there is none.
        let err = unsafe { libc::dlerror() };
        let said = if err.is_null() {
            "unknown error".to_string()
        } else {
            // SAFETY: a non-null answer from `dlerror` is a NUL-terminated string.
            unsafe { std::ffi::CStr::from_ptr(err) }.to_string_lossy().into_owned()
        };
        return Err(format!("cannot load {}: {said}", path.display()));
    }
    KEPT.store(handle, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

#[cfg(not(unix))]
fn open(path: &Path) -> Result<(), String> {
    Err(format!(
        "{}: loading C and C++ sources into an interpreted run needs a Unix shared object, and this platform has no `dlopen`",
        path.display()
    ))
}

/// Every symbol the program declares `extern`, with the file that declared it.
///
/// This reads the declarations out of the source text rather than the syntax
/// tree, on purpose: the link step uses the list only to say which file to open
/// when a symbol is missing, and a declaration this scan does not recognise
/// costs a worse message and nothing else.
pub fn declared_symbols(sources: &Sources) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (i, file) in sources.files.iter().enumerate() {
        for line in sources.text(i).lines() {
            let code = line.split("//").next().unwrap_or("");
            let Some(name) = extern_name(code) else { continue };
            let shown = file.path.display().to_string();
            if !out.iter().any(|(s, _)| *s == name) {
                out.push((name, shown));
            }
        }
    }
    out
}

/// The symbol one line of source declares, when it declares one.
///
/// `extern "C" fn mx_add(a: number, b: number): number` is the spelling the
/// language documents; a line that starts with `extern` and names something
/// called like a function is accepted too, so a change of shape costs a
/// message rather than the feature.
fn extern_name(line: &str) -> Option<String> {
    let t = line.trim();
    let rest = t.strip_prefix("extern")?;
    if !rest.starts_with(char::is_whitespace) && !rest.starts_with('(') {
        return None;
    }
    let after_fn = match rest.find("fn ") {
        Some(at) => &rest[at + 3..],
        None => rest,
    };
    let name: String = after_fn
        .trim_start()
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    if name.is_empty() || name.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    // `as "mx_scale"` names the C symbol the object exports, and that is the
    // name the linker has to find: the program's own name never reaches C.
    let tail = &after_fn.trim_start()[name.len()..];
    let mut tokens = tail.split_whitespace();
    while let Some(token) = tokens.next() {
        if token == "as" {
            if let Some(next) = tokens.next() {
                let symbol = next.trim_matches(|c| c == '"' || c == ';').to_string();
                if !symbol.is_empty() {
                    return Some(symbol);
                }
            }
        }
    }
    Some(name)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn the_documented_spelling_is_read() {
        assert_eq!(extern_name("extern \"C\" fn mx_add(a: number, b: number): number;").as_deref(), Some("mx_add"));
        assert_eq!(extern_name("  extern fn mx_scale(v: number): number;").as_deref(), Some("mx_scale"));
    }

    #[test]
    fn a_line_that_declares_nothing_is_skipped() {
        assert!(extern_name("a string with extern in it").is_none());
        assert!(extern_name("externally").is_none());
    }

    /// The name in quotes is the C symbol. The program's own name never reaches
    /// C, so the symbol the linker has to find is the one after `as`.
    #[test]
    fn a_renamed_declaration_names_the_c_symbol() {
        assert_eq!(
            extern_name("extern \"C\" fn scale(v: number, by: number): number as \"mx_scale\";").as_deref(),
            Some("mx_scale")
        );
        assert_eq!(
            extern_name("extern \"C\" fn scale(v: number): number as \"mx_scale\" ;").as_deref(),
            Some("mx_scale")
        );
        assert_eq!(extern_name("extern \"C\" fn mx_add(a: number): number;").as_deref(), Some("mx_add"));
    }

    /// The interpreted half proved without the language: the example's own C
    /// and C++ files are built into a shared object, loaded, and both symbols
    /// are looked up on the process image and called. If the language half
    /// later finds a problem, it is in the language half.
    #[cfg(unix)]
    #[test]
    fn the_examples_c_and_cxx_answer_a_lookup_on_the_process_image() {
        let cc = std::process::Command::new("cc").arg("--version").output().map(|o| o.status.success()).unwrap_or(false);
        let cxx = std::process::Command::new("c++").arg("--version").output().map(|o| o.status.success()).unwrap_or(false);
        if !cc || !cxx {
            eprintln!("skipping: no C and C++ compiler on PATH");
            return;
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ffi");
        let native = NativeSources::load(&root).expect("examples/ffi/midad.toml");
        assert_eq!(native.sources.len(), 2, "the example has one .c and one .cpp");
        load(&native).expect("build and load");

        // SAFETY: each name is a NUL-terminated string, and the library stays
        // loaded for the rest of the process.
        let look = |name: &str| -> *mut std::ffi::c_void {
            let c = std::ffi::CString::new(name).expect("name");
            unsafe { libc::dlsym(libc::RTLD_DEFAULT, c.as_ptr()) }
        };
        let add = look("mx_add");
        let scale = look("mx_scale");
        assert!(!add.is_null(), "mx_add is not in the process image");
        assert!(!scale.is_null(), "mx_scale is not in the process image");
        // SAFETY: the C files define these as `int64_t (int64_t, int64_t)`.
        let add: unsafe extern "C" fn(i64, i64) -> i64 = unsafe { std::mem::transmute(add) };
        let scale: unsafe extern "C" fn(i64, i64) -> i64 = unsafe { std::mem::transmute(scale) };
        assert_eq!(unsafe { add(20, 22) }, 42);
        assert_eq!(unsafe { scale(21, 2) }, 42);
        assert_eq!(unsafe { scale(3, 4) }, 12);
    }

    /// The whole interpreted half, end to end: a project's C source is
    /// compiled, built into a shared object, loaded, and its symbol answers a
    /// lookup that starts at the process image - which is how the interpreter
    /// finds an `extern` declaration.
    #[cfg(unix)]
    #[test]
    fn a_projects_c_source_answers_a_lookup_on_the_process_image() {
        let cc = std::process::Command::new("cc").arg("--version").output().map(|o| o.status.success()).unwrap_or(false);
        if !cc {
            eprintln!("skipping: no C compiler on PATH");
            return;
        }
        let dir = std::env::temp_dir().join(format!("midad-ffi-load-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("native")).unwrap();
        std::fs::write(dir.join("midad.toml"), "[native]\nsources = [\"native/answer.c\"]\n").unwrap();
        std::fs::write(dir.join("native/answer.c"), "long mx_test_answer(void) { return 42; }\n").unwrap();
        let native = NativeSources::load(&dir).unwrap();
        let built = load(&native).unwrap();
        assert!(built.is_some(), "a project with sources builds one");
        let name = std::ffi::CString::new("mx_test_answer").unwrap();
        // SAFETY: `name` is a NUL-terminated string, and the handle stays loaded.
        let sym = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        assert!(!sym.is_null(), "the symbol is not in the process image");
        let f: unsafe extern "C" fn() -> std::ffi::c_long = unsafe { std::mem::transmute(sym) };
        // SAFETY: the symbol is the `long mx_test_answer(void)` the C source above defines.
        assert_eq!(unsafe { f() }, 42);
    }
}
