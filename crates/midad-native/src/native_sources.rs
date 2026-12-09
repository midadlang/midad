//! C and C++ sources a project is built with.
//!
//! A program that declares `extern "C" fn` calls symbols the midad compiler
//! never emits: they come from source files the project carries. `[native]` in
//! `midad.toml` names those files and the libraries the linker has to be given:
//!
//! ```toml
//! [native]
//! sources = ["native/adder.c", "native/scale.cpp"]
//! include = ["native/include"]
//! libs = ["m"]
//! cflags = ["-DMY_FLAG"]
//! ```
//!
//! Every `.c` is compiled with `cc` and every `.cpp` (`.cc`, `.cxx`, `.c++`)
//! with `c++`, to one object per file, and the objects are then either linked
//! into the executable a native build produces or into a shared library the
//! interpreter loads. A C++ file only ever exports a C name by saying so
//! (`extern "C"`); a name that is not `extern "C"` reaches the linker mangled
//! and is reported here in those words rather than as a linker dump.
//!
//! Two build shapes, and the flags each needs:
//!
//! - an executable (a static link, like every other native build here): the
//!   objects are passed to the link command next to the generated C file;
//! - a shared object (`build_shared`), for the interpreted run, which needs
//!   `-shared -fPIC` and is what `-fPIC` on every object is there for.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::NativeError;

/// The manifest a project carries at its root.
const MANIFEST: &str = "midad.toml";

/// What `[native]` in a project's `midad.toml` says, resolved against the
/// project directory. An empty value means the project has no C or C++ sources,
/// which is every project that does not use this.
#[derive(Debug, Clone, Default)]
pub struct NativeSources {
    /// The project directory every relative path here was resolved against.
    pub root: PathBuf,
    /// The manifest the section was read from, for messages.
    pub manifest: Option<PathBuf>,
    /// Absolute paths, in the order the manifest lists them.
    pub sources: Vec<PathBuf>,
    /// `-I` directories, absolute.
    pub includes: Vec<PathBuf>,
    /// Libraries: `-l` names, or paths to an archive or shared object.
    pub libs: Vec<String>,
    /// Extra flags for the C compiler.
    pub cflags: Vec<String>,
    /// Extra flags for the C++ compiler.
    pub cxxflags: Vec<String>,
    /// Raw arguments for the link command, placed after the objects and the
    /// libraries.
    pub ldflags: Vec<String>,
}

impl NativeSources {
    /// A project with no native sources: the shape every caller that has no
    /// manifest uses, and the one a build without `[native]` passes.
    pub fn empty() -> NativeSources {
        NativeSources::default()
    }

    /// Read `[native]` from `<root>/midad.toml`. A project without the section,
    /// or without a manifest at all, has no native sources: that is not an
    /// error, because most projects have none.
    pub fn load(root: &Path) -> Result<NativeSources, NativeError> {
        let manifest = root.join(MANIFEST);
        if !manifest.is_file() {
            return Ok(NativeSources { root: root.to_path_buf(), ..NativeSources::empty() });
        }
        let text = std::fs::read_to_string(&manifest)
            .map_err(|e| NativeError::Backend(format!("{}: {e}", manifest.display())))?;
        let fields = parse_native_section(&text, &manifest)?;
        let mut out = NativeSources { root: root.to_path_buf(), manifest: Some(manifest.clone()), ..NativeSources::empty() };
        for (key, values) in fields {
            match key.as_str() {
                "sources" => {
                    for v in values {
                        let path = resolve(root, &v);
                        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                        if !matches!(ext.as_str(), "c" | "cc" | "cpp" | "cxx" | "c++") {
                            return Err(NativeError::Backend(format!(
                                "{}: `[native] sources` lists `{v}`, which is not a C or C++ source: the extension has to be .c for C, or .cc, .cpp, .cxx or .c++ for C++",
                                manifest.display()
                            )));
                        }
                        if !path.is_file() {
                            return Err(NativeError::Backend(format!(
                                "{}: `[native] sources` lists `{v}`, and there is no such file (looked for {})",
                                manifest.display(),
                                path.display()
                            )));
                        }
                        out.sources.push(path);
                    }
                }
                "include" => out.includes.extend(values.iter().map(|v| resolve(root, v))),
                "libs" => out.libs.extend(values.iter().map(|v| lib_arg(root, v))),
                "cflags" => out.cflags.extend(values),
                "cxxflags" => out.cxxflags.extend(values),
                "ldflags" => out.ldflags.extend(values),
                other => {
                    return Err(NativeError::Backend(format!(
                        "{}: `[native]` has no key `{other}`: the keys are sources, include, libs, cflags, cxxflags and ldflags",
                        manifest.display()
                    )))
                }
            }
        }
        Ok(out)
    }

    /// Nothing to compile and nothing to link: a build that takes the same path
    /// it took before this feature existed.
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty() && self.libs.is_empty()
    }

    /// Whether any source is C++, which decides the link command: only the C++
    /// driver links the C++ runtime the objects need.
    pub fn has_cxx(&self) -> bool {
        self.sources.iter().any(|s| compiler_for(s) == "c++")
    }

    /// The driver that links this project: `c++` when a C++ source is in it,
    /// `cc` otherwise.
    pub fn linker(&self) -> &'static str {
        if self.has_cxx() {
            "c++"
        } else {
            "cc"
        }
    }

    /// Compile every source to an object file, and answer the objects in the
    /// order the manifest lists them. Objects are cached by source path, source
    /// modification time and flags, so the interpreted path does not pay for a
    /// compile on every run.
    pub fn compile(&self) -> Result<Vec<PathBuf>, NativeError> {
        if self.sources.is_empty() {
            return Ok(Vec::new());
        }
        let dir = object_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| NativeError::Backend(format!("cannot create the object cache {}: {e}", dir.display())))?;
        let mut out = Vec::new();
        for src in &self.sources {
            let compiler = compiler_for(src);
            let flags = self.flags_for(compiler);
            let obj = dir.join(format!("{}.o", self.cache_key(src, compiler, &flags)));
            if !obj.is_file() {
                crate::phase(if compiler == "c++" { "compiling C++" } else { "compiling C" });
                self.compile_one(src, compiler, &flags, &obj)?;
            }
            out.push(obj);
        }
        Ok(out)
    }

    fn compile_one(&self, src: &Path, compiler: &str, flags: &[String], obj: &Path) -> Result<(), NativeError> {
        let mut cmd = Command::new(compiler);
        cmd.arg("-c").arg("-O2").arg("-fPIC");
        for inc in &self.includes {
            cmd.arg("-I").arg(inc);
        }
        cmd.args(flags).arg(src).arg("-o").arg(obj);
        let output = cmd.output().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                missing_compiler(compiler, Some(src))
            } else {
                NativeError::Backend(format!("run {compiler}: {e}"))
            }
        })?;
        if output.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        Err(NativeError::Backend(format!(
            "{} failed on {}:\n{}",
            compiler,
            self.show(src),
            said.trim_end()
        )))
    }

    /// The flags one source is compiled with: the project's, plus `cxxflags`
    /// for a C++ file.
    fn flags_for(&self, compiler: &str) -> Vec<String> {
        let mut out = self.cflags.clone();
        if compiler == "c++" {
            out.extend(self.cxxflags.iter().cloned());
        }
        out
    }

    /// One object name per (source, flags) pair: two builds of the same file
    /// with different flags must not share a cache entry.
    fn cache_key(&self, src: &Path, compiler: &str, flags: &[String]) -> String {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        src.hash(&mut h);
        if let Ok(meta) = std::fs::metadata(src) {
            meta.len().hash(&mut h);
            if let Ok(modified) = meta.modified() {
                if let Ok(since) = modified.duration_since(std::time::UNIX_EPOCH) {
                    since.as_nanos().hash(&mut h);
                }
            }
        }
        compiler.hash(&mut h);
        flags.hash(&mut h);
        self.includes.hash(&mut h);
        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("src");
        format!("{stem}-{:016x}", h.finish())
    }

    /// What the linker has to be given for the libraries the manifest names.
    pub fn link_libs(&self) -> Vec<String> {
        self.libs.clone()
    }

    /// Raw arguments for the link command, placed after the objects and the
    /// libraries so a flag that pairs with another (`--whole-archive` and its
    /// `--no-whole-archive`) or sets the runtime path does what it would do on a
    /// hand-written link line.
    pub fn link_flags(&self) -> Vec<String> {
        self.ldflags.clone()
    }

    /// Build every source into a shared object at `out`, which is what the
    /// interpreter loads so `dlsym` finds the symbols a program declares
    /// `extern`. `-shared -fPIC` is the same pair the route-handler library is
    /// built with.
    pub fn build_shared(&self, out: &Path) -> Result<(), NativeError> {
        let objects = self.compile()?;
        if objects.is_empty() {
            return Err(NativeError::Backend("no C or C++ sources to build".to_string()));
        }
        crate::phase("linking the native library");
        let mut cmd = Command::new(self.linker());
        cmd.args(["-shared", "-fPIC", "-pthread", "-o"]).arg(out).args(&objects).args(self.link_libs()).args(self.link_flags());
        let output = cmd.output().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                missing_compiler(self.linker(), None)
            } else {
                NativeError::Backend(format!("run {}: {e}", self.linker()))
            }
        })?;
        if output.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        Err(NativeError::Backend(self.explain_link_failure(&said, &objects, &[]).unwrap_or_else(|| {
            format!("{} could not link the shared object:\n{}", self.linker(), said.trim_end())
        })))
    }

    /// A path as the user wrote it, for messages: relative to the project root
    /// when it is inside it.
    pub fn show(&self, path: &Path) -> String {
        match path.strip_prefix(&self.root) {
            Ok(rest) if !rest.as_os_str().is_empty() => rest.display().to_string(),
            _ => path.display().to_string(),
        }
    }

    /// The sentence a failed link should print instead of the linker's own
    /// output, when the failure is one this module can explain.
    ///
    /// Two shapes matter. A symbol nothing defines is the one the language half
    /// cannot see: the program declared it and the sources are silent. A C++
    /// name that is not `extern "C"` is the one a C++ author hits first: the
    /// object exports `_Z7mx_scalell`, the program asks for `mx_scale`, and the
    /// linker says only that it cannot find `mx_scale`.
    pub fn explain_link_failure(
        &self,
        stderr: &str,
        objects: &[PathBuf],
        declared: &[(String, String)],
    ) -> Option<String> {
        let missing = undefined_symbols(stderr);
        if missing.is_empty() {
            return None;
        }
        let mut defined: Vec<String> = Vec::new();
        let mut unreadable: Option<String> = None;
        for object in objects {
            match defined_symbols(object) {
                Ok(names) => defined.extend(names),
                Err(why) => unreadable = Some(why),
            }
        }
        let mut lines: Vec<String> = Vec::new();
        for sym in &missing {
            lines.push(self.missing_symbol_message(sym, &defined, declared));
        }
        if let Some(why) = unreadable {
            // The link failed on its own; say what could not be read rather
            // than pretending the exports were empty.
            lines.push(format!(
                "The object's exported names could not be read, so a C++ linkage problem cannot be ruled out: {why}"
            ));
        }
        Some(lines.join("\n"))
    }

    /// Why one symbol the linker could not find is not there.
    pub fn missing_symbol_message(
        &self,
        sym: &str,
        defined: &[String],
        declared: &[(String, String)],
    ) -> String {
        // A definition with C++ linkage: the object exports the mangled name,
        // so the C name the program calls does not exist.
        if let Some(mangled) = mangled_cxx_name(defined, sym) {
            let where_ = self.cxx_definition(sym);
            return match where_ {
                Some((file, line)) => format!(
                    "`{sym}` is not a C name: {file}:{line} defines it with C++ linkage (the object exports `{mangled}`), so the linker looks for `{sym}` and finds nothing. Write `extern \"C\"` on the definition, or wrap it in `extern \"C\" {{ ... }}` in {file}."
                ),
                None => format!(
                    "`{sym}` is not a C name: a C++ source in `[native] sources` defines it with C++ linkage (the object exports `{mangled}`), so the linker looks for `{sym}` and finds nothing. Write `extern \"C\"` on that definition, or wrap it in `extern \"C\" {{ ... }}`."
                ),
            };
        }
        match declared.iter().find(|(s, _)| s == sym) {
            Some((_, file)) => format!(
                "`{sym}` is declared `extern` in {file}, and no .c or .cpp file listed under `[native] sources` in midad.toml defines it. Add the definition, or fix the name in {file}."
            ),
            None => format!(
                "`{sym}` is not defined by any C or C++ source listed under `[native] sources` in midad.toml, and nothing else in the link provides it."
            ),
        }
    }

    /// The C++ source and line that defines `name` as a function, for the
    /// message above. Best effort: a name is looked for as a whole word
    /// followed by `(`, which is what a definition looks like.
    fn cxx_definition(&self, name: &str) -> Option<(String, usize)> {
        for src in self.sources.iter().filter(|s| compiler_for(s) == "c++") {
            let Ok(text) = std::fs::read_to_string(src) else { continue };
            for (i, line) in text.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                let Some(at) = line.find(name) else { continue };
                let before = &line[..at];
                let after = &line[at + name.len()..];
                let word_start = before.chars().next_back().is_none_or(|c| !c.is_alphanumeric() && c != '_');
                if !word_start || !after.trim_start().starts_with('(') {
                    continue;
                }
                if line.contains("extern \"C\"") {
                    continue;
                }
                return Some((self.show(src), i + 1));
            }
        }
        None
    }

    /// After a link that succeeded, the program's `extern` declarations have to
    /// be in the image: a symbol nothing calls is not a link error, and a
    /// program that says it calls one has to be able to.
    pub fn check_declared(&self, image: &Path, declared: &[(String, String)]) -> Result<(), NativeError> {
        if declared.is_empty() {
            return Ok(());
        }
        let defined = defined_symbols(image).map_err(|why| {
            NativeError::Backend(format!(
                "the linked program's symbols could not be checked: {why}"
            ))
        })?;
        for (sym, file) in declared {
            if defined.iter().any(|d| d == sym || d.strip_prefix('_') == Some(sym.as_str())) {
                continue;
            }
            return Err(NativeError::Backend(format!(
                "`{sym}` is declared `extern` in {file}, and the linked program does not define it: add a C or C++ source that defines `{sym}` to `[native] sources` in midad.toml"
            )));
        }
        Ok(())
    }
}

/// The compiler one source is built with.
fn compiler_for(src: &Path) -> &'static str {
    match src.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "c" => "cc",
        _ => "c++",
    }
}

/// The error a build gives when the compiler it needs is not installed. It
/// names the package to install for the common systems rather than the failing
/// command, because "run cc: No such file or directory" tells nobody what to do.
pub fn missing_compiler(compiler: &str, src: Option<&Path>) -> NativeError {
    let for_what = match src {
        Some(s) => format!(" (it is needed to build {})", s.display()),
        None => String::new(),
    };
    match compiler {
        "c++" => NativeError::Backend(format!(
            "`c++` is not on PATH{for_what}: a C++ source in midad.toml needs a C++ compiler. Install one: Debian/Ubuntu `sudo apt-get install g++`, Fedora `sudo dnf install gcc-c++`, Alpine `apk add g++`, macOS `xcode-select --install`, then run again."
        )),
        _ => NativeError::Backend(format!(
            "`cc` is not on PATH{for_what}: a native build needs a C compiler. Install one: Debian/Ubuntu `sudo apt-get install build-essential`, Fedora `sudo dnf install gcc`, Alpine `apk add build-base`, macOS `xcode-select --install`, then run again."
        )),
    }
}

/// Where compiled objects are cached: one directory per user, outside the
/// project, so a build never writes into the tree it was given.
fn object_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("midad").join("native")
}

fn resolve(root: &Path, value: &str) -> PathBuf {
    let p = Path::new(value);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}

/// A `libs` entry as the linker wants it: `m` and `-lm` both mean `-lm`, and
/// something that names a file (`native/libfoo.a`) is passed as a path.
fn lib_arg(root: &Path, value: &str) -> String {
    if value.starts_with('-') {
        return value.to_string();
    }
    let looks_like_path = value.contains('/')
        || value.ends_with(".a")
        || value.ends_with(".so")
        || value.ends_with(".dylib");
    if looks_like_path {
        resolve(root, value).display().to_string()
    } else {
        format!("-l{value}")
    }
}

/// The `[native]` table of a manifest, as key to list of strings. Only that
/// table is read: the rest of the manifest belongs to the project, and a key
/// this module does not know is an error rather than something ignored.
fn parse_native_section(text: &str, at: &Path) -> Result<BTreeMap<String, Vec<String>>, NativeError> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut in_native = false;
    let mut lines = text.lines().enumerate();
    while let Some((n, raw)) = lines.next() {
        let line = strip_comment(raw);
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with('[') {
            in_native = t == "[native]";
            continue;
        }
        if !in_native {
            continue;
        }
        let Some((key, value)) = t.split_once('=') else {
            return Err(NativeError::Backend(format!(
                "{}:{}: `[native]` lines look like `sources = [\"a.c\"]`, and this one has no `=`",
                at.display(),
                n + 1
            )));
        };
        let key = key.trim().to_string();
        let mut value = value.trim().to_string();
        // A list may wrap over several lines; anything else has to be one line.
        let mut joined = 0;
        while value.starts_with('[') && !value.contains(']') {
            match lines.next() {
                Some((_, more)) => {
                    value.push(' ');
                    value.push_str(strip_comment(more).trim());
                    joined += 1;
                    if joined > 50 {
                        break;
                    }
                }
                None => break,
            }
        }
        let list = parse_string_list(&value).map_err(|why| {
            NativeError::Backend(format!(
                "{}:{}: `[native] {key}` {why}",
                at.display(),
                n + 1
            ))
        })?;
        if out.insert(key.clone(), list).is_some() {
            return Err(NativeError::Backend(format!(
                "{}:{}: `[native]` sets `{key}` twice",
                at.display(),
                n + 1
            )));
        }
    }
    Ok(out)
}

/// `"x"`, or `["x", "y"]`, with nothing else accepted: a manifest this module
/// reads has no place for numbers or tables.
fn parse_string_list(value: &str) -> Result<Vec<String>, String> {
    let v = value.trim();
    if let Some(rest) = v.strip_prefix('[') {
        let Some(inner) = rest.strip_suffix(']') else {
            return Err("opens a list that never closes: write the list on one line, or close it with `]`".to_string());
        };
        let mut out = Vec::new();
        for item in split_items(inner) {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            out.push(unquote(item)?);
        }
        return Ok(out);
    }
    if v.is_empty() {
        return Err("has no value".to_string());
    }
    Ok(vec![unquote(v)?])
}

/// Split a list body on the commas that are not inside quotes.
fn split_items(inner: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut quote: Option<char> = None;
    for (i, ch) in inner.char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == ',' => {
                out.push(&inner[start..i]);
                start = i + 1;
            }
            None => {}
        }
    }
    out.push(&inner[start..]);
    out
}

fn unquote(item: &str) -> Result<String, String> {
    for q in ['"', '\''] {
        if let Some(inner) = item.strip_prefix(q).and_then(|r| r.strip_suffix(q)) {
            return Ok(inner.to_string());
        }
    }
    Err(format!("has the value `{item}`, which is not a quoted string"))
}

/// A line without its `#` comment, keeping a `#` inside quotes.
fn strip_comment(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    for ch in line.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                out.push(ch);
            }
            Some(_) => out.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                out.push(ch);
            }
            None if ch == '#' => break,
            None => out.push(ch),
        }
    }
    out
}

/// Every symbol `nm` reports as defined in one object or executable.
///
/// A failed `nm` is an error, not an empty list: an empty list is what a
/// missing or unusable `nm` looks like, and it would switch off the check that
/// a declared `extern` symbol reached the program without saying so.
pub fn defined_symbols(path: &Path) -> Result<Vec<String>, String> {
    // `nm -g` lists every external symbol. GNU nm also takes `--defined-only`,
    // but the nm that ships with Xcode rejects it and fails the whole call.
    // Ask for the plain listing and drop the undefined entries by type letter.
    let output = Command::new("nm").arg("-g").arg(path).output().map_err(|e| {
        format!(
            "could not run `nm -g {}`: {e}. Install binutils for `nm`, which the Xcode command line tools also provide on macOS",
            path.display()
        )
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(format!(
            "`nm -g {}` failed ({}): {}",
            path.display(),
            output.status,
            if stderr.is_empty() { "no output on stderr" } else { stderr }
        ));
    }
    Ok(parse_nm(&String::from_utf8_lossy(&output.stdout)))
}

/// The names in one `nm -g` listing that the object defines. Undefined entries
/// are left out: they are what the object needs, not what it offers.
fn parse_nm(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        // "0000000000000000 T mx_add", or "                 U free" with no
        // address. Mach-O adds a leading underscore: "0 T __Z8mx_scalexx".
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (kind, name) = match fields.len() {
            0 | 1 => continue,
            2 => (fields[0], fields[1]),
            n => (fields[n - 2], fields[n - 1]),
        };
        // The type letter: T/D/B/R/S for a definition, U for a reference, and
        // lowercase for a local symbol, which is still a definition.
        if kind.len() != 1 || !kind.chars().all(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        if matches!(kind, "U" | "u" | "v" | "w") {
            continue;
        }
        if !name.is_empty() {
            out.push(name.to_string());
        }
    }
    out
}

/// The name an object exports for `sym` when a C++ source defined it without
/// `extern "C"`. Mach-O puts an underscore in front of every symbol, so the
/// mangled name arrives as `__Z8mx_scalexx` there and `_Z8mx_scalexx` on ELF.
pub fn mangled_cxx_name<'a>(defined: &'a [String], sym: &str) -> Option<&'a String> {
    defined.iter().find(|d| {
        let bare = match d.strip_prefix('_') {
            Some(rest) if rest.starts_with("_Z") => rest,
            _ => d.as_str(),
        };
        bare.starts_with("_Z") && bare.len() > sym.len() && bare.contains(sym)
    })
}

/// The symbols a linker said it could not find, in the three spellings the
/// common linkers use.
pub fn undefined_symbols(stderr: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |name: &str| {
        let name = name.trim_matches(|c: char| c == '`' || c == '\'' || c == '"' || c == ',' || c == ')');
        if !name.is_empty() && !out.iter().any(|s| s == name) {
            out.push(name.to_string());
        }
    };
    for line in stderr.lines() {
        let t = line.trim();
        if let Some(rest) = t.split("undefined reference to ").nth(1) {
            push(rest);
        } else if let Some(rest) = t.split("undefined symbol: ").nth(1) {
            push(rest);
        } else if t.starts_with("\"_") || t.starts_with("\"__") {
            // ld64: `  "_mx_add", referenced from:` - the name is the first
            // quoted token, and it carries the leading underscore the Mach-O
            // symbol table uses.
            let quoted = t.trim_start_matches('"').split('"').next().unwrap_or("");
            if let Some(stripped) = quoted.strip_prefix('_') {
                push(stripped);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn a_list_of_strings_parses() {
        assert_eq!(parse_string_list("[\"a.c\", \"b.cpp\"]").unwrap(), vec!["a.c", "b.cpp"]);
        assert_eq!(parse_string_list("[]").unwrap(), Vec::<String>::new());
        assert_eq!(parse_string_list("\"m\"").unwrap(), vec!["m"]);
    }

    #[test]
    fn a_list_that_never_closes_says_so() {
        let why = parse_string_list("[\"a.c\"").unwrap_err();
        assert!(why.contains("never closes"), "{why}");
    }

    #[test]
    fn a_comment_inside_a_string_survives() {
        assert_eq!(strip_comment("sources = [\"a#b.c\"] # two").trim(), "sources = [\"a#b.c\"]");
    }

    #[test]
    fn ld_and_ld64_undefined_names_are_read() {
        let gnu = "ld: prog.o: in function `main':\nprog.c:(.text+0x12): undefined reference to `mx_add'\ncollect2: error: ld returned 1 exit status";
        assert_eq!(undefined_symbols(gnu), vec!["mx_add"]);
        let mac = "Undefined symbols for architecture arm64:\n  \"_mx_add\", referenced from:\n      _main in prog.o";
        assert_eq!(undefined_symbols(mac), vec!["mx_add"]);
    }

    #[test]
    fn a_failed_nm_is_an_error_that_names_the_command() {
        let why = defined_symbols(Path::new("/nowhere/object.o")).unwrap_err();
        assert!(why.contains("nm -g /nowhere/object.o"), "{why}");
        assert!(why.contains("No such file"), "the stderr is the useful part: {why}");
    }

    #[test]
    fn both_nm_listings_give_the_names_an_object_defines() {
        // GNU: address, type letter, name. `U` is a symbol it needs, not one it
        // offers, so it has to be dropped even though nm prints it.
        let gnu = "0000000000000000 T mx_add\n0000000000000000 T mx_scale\n                 U free\n                 U printf\n";
        assert_eq!(parse_nm(gnu), vec!["mx_add", "mx_scale"]);
        // Mach-O: same shape, one extra underscore on every symbol.
        let mac = "0000000000000000 T _mx_add\n0000000000000000 T __Z8mx_scalexx\n                 U _free\n";
        assert_eq!(parse_nm(mac), vec!["_mx_add", "__Z8mx_scalexx"]);
        assert_eq!(parse_nm(""), Vec::<String>::new());
    }

    #[test]
    fn a_mangled_name_is_found_in_either_symbol_table() {
        let elf = vec!["_Z8mx_scalexx".to_string()];
        assert_eq!(mangled_cxx_name(&elf, "mx_scale").map(String::as_str), Some("_Z8mx_scalexx"));
        let macho = vec!["__Z8mx_scalexx".to_string()];
        assert_eq!(mangled_cxx_name(&macho, "mx_scale").map(String::as_str), Some("__Z8mx_scalexx"));
        // A plain C name, or a mangled name for something else, is not it.
        assert!(mangled_cxx_name(&["_mx_scale".to_string()], "mx_scale").is_none());
        assert!(mangled_cxx_name(&["_Z5otherxx".to_string()], "mx_scale").is_none());
    }

    #[test]
    fn a_mach_o_mangled_name_is_explained() {
        let ns = NativeSources { root: PathBuf::from("/nowhere"), ..NativeSources::empty() };
        let said = ns.missing_symbol_message("mx_scale", &["__Z8mx_scalexx".to_string()], &[]);
        assert!(said.contains("C++ linkage"), "{said}");
        assert!(said.contains("__Z8mx_scalexx"), "{said}");
    }

    #[test]
    fn a_cxx_name_without_extern_c_is_explained() {
        let ns = NativeSources { root: PathBuf::from("/nowhere"), ..NativeSources::empty() };
        let said = ns.missing_symbol_message("mx_scale", &["_Z7mx_scalell".to_string()], &[]);
        assert!(said.contains("C++ linkage"), "{said}");
        assert!(said.contains("extern \"C\""), "{said}");
        assert!(said.contains("_Z7mx_scalell"), "{said}");
    }

    #[test]
    fn a_missing_symbol_names_the_file_that_declared_it() {
        let ns = NativeSources::empty();
        let said = ns.missing_symbol_message("mx_add", &[], &[("mx_add".to_string(), "main.md".to_string())]);
        assert!(said.contains("declared `extern` in main.md"), "{said}");
    }
}
