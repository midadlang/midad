//! The build entry points: write the C, compile it with `cc`, name the routes.
use super::*;
use super::analyze::*;
use crate::native_sources::{missing_compiler, NativeSources};

/// Emit the whole program as one C file, compile it with `cc -O2`, and leave the
/// executable at `out`. Refuses (rather than miscompiles) anything outside the
/// covered subset.
/// Extra flags for `cc` from `MIDAD_C_CFLAGS`, for development: a sanitizer, or
/// `-DMX_STATS` to have the binary report how many heap objects it made and how
/// many are still live when it exits.
fn extra_cflags() -> Vec<String> {
    std::env::var("MIDAD_C_CFLAGS")
        .map(|v| v.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default()
}

pub fn build_program_c(program: &Program<'_>, out: &str) -> Result<(), NativeError> {
    let checks = std::env::var_os("MIDAD_C_UNCHECKED").is_none();
    build_program_c_with(program, out, checks)
}

/// Same as [`build_program_c`], with checked arithmetic chosen explicitly
/// rather than by environment. `checks` traps on integer overflow and division
/// by zero instead of wrapping or faulting; BENCHMARKS.md measures what it costs.
pub fn build_program_c_with(program: &Program<'_>, out: &str, checks: bool) -> Result<(), NativeError> {
    build_program_c_flags(program, out, checks, &extra_cflags())
}

/// [`build_program_c_with`] plus extra `cc` flags, for tests that build with a
/// sanitizer or `-DMX_STATS` without touching the process environment.
pub fn build_program_c_flags(
    program: &Program<'_>,
    out: &str,
    checks: bool,
    flags: &[String],
) -> Result<(), NativeError> {
    build_program_c_project(program, out, checks, flags, &NativeSources::empty(), &[])
}

/// [`build_program_c`] for a project that carries C or C++ sources: the same
/// checks, the same `MIDAD_C_CFLAGS`, plus the objects and libraries its
/// `midad.toml` asks for.
pub fn build_program_c_native(
    program: &Program<'_>,
    out: &str,
    native: &NativeSources,
    declared: &[(String, String)],
) -> Result<(), NativeError> {
    let checks = std::env::var_os("MIDAD_C_UNCHECKED").is_none();
    build_program_c_project(program, out, checks, &extra_cflags(), native, declared)
}

/// The whole C backend for a project: the program's C, the C and C++ sources
/// its `midad.toml` lists under `[native]`, and the libraries it asks the
/// linker for, all in one executable.
///
/// `declared` is every symbol the program declares `extern`, with the file that
/// declared it. It is only used to explain a link that failed: the linker knows
/// the symbol is missing, and this is what turns that into the file to open.
/// A link that succeeds is then checked against the same list, because a
/// declaration nothing calls is not a link error and a program that says it
/// calls a symbol has to be able to.
pub fn build_program_c_project(
    program: &Program<'_>,
    out: &str,
    checks: bool,
    flags: &[String],
    native: &NativeSources,
    declared: &[(String, String)],
) -> Result<(), NativeError> {
    crate::phase("emitting C");
    let source = emit_program_c(program, checks)?;
    let c_path = format!("{out}.c");
    std::fs::write(&c_path, &source).map_err(|e| NativeError::Backend(format!("write {c_path}: {e}")))?;
    // The project's own C and C++ sources are compiled first, so a mistake in
    // one of them is reported as that file's compiler error rather than as a
    // missing symbol in the link.
    let objects = native.compile()?;
    // Only the C++ driver links the C++ runtime the objects need; `cc` is the
    // driver for a project with no C++ in it, which is every build before this
    // feature existed.
    let linker = native.linker();
    // `db.*` loads SQLite with dlopen, which is its own library before glibc
    // 2.34. macOS and the BSDs keep dlopen in libc and have no `-ldl`.
    let mut cc_args: Vec<&str> = vec!["-O2", "-fno-math-errno", "-pthread"];
    if cfg!(target_os = "linux") {
        cc_args.push("-ldl");
    }
    crate::phase(if linker == "c++" { "linking with c++" } else { "compiling with cc" });
    let mut cmd = std::process::Command::new(linker);
    cmd.args(&cc_args).args(flags);
    if linker == "c++" {
        // `c++` reads a `.c` file as C++, and the file this backend writes is
        // C: without pinning the language, `_Thread_local` and a `void *` that
        // becomes a `char *` are errors. `-x c` holds for the one source in
        // this command; the objects after it are already compiled.
        cmd.arg("-x").arg("c").arg(&c_path).arg("-x").arg("none");
    } else {
        cmd.arg(&c_path);
    }
    let output = cmd
        .args(&objects)
        .args(native.link_libs())
        .args(["-o", out])
        .args(native.link_flags())
        .output();
    match output {
        Ok(o) if o.status.success() => {
            if std::env::var_os("MIDAD_KEEP_C").is_none() {
                let _ = std::fs::remove_file(&c_path);
            }
            native.check_declared(std::path::Path::new(out), declared)?;
            Ok(())
        }
        Ok(o) => {
            let said = String::from_utf8_lossy(&o.stderr).to_string();
            let why = native.explain_link_failure(&said, &objects, declared).unwrap_or_else(|| {
                if said.trim().is_empty() {
                    format!("{linker} failed with {}; kept {c_path}", o.status)
                } else {
                    format!("{linker} failed with {}; kept {c_path}\n{}", o.status, said.trim_end())
                }
            });
            Err(NativeError::Backend(why))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(missing_compiler(linker, None)),
        Err(e) => Err(NativeError::Backend(format!("run {linker}: {e}"))),
    }
}

/// The symbol a host looks up to call route handler `h` in a library built by
/// [`build_library_c`].
pub fn route_symbol(h: &str) -> String {
    format!("mx_ffi_call_{}", c_fn_name(h))
}

/// Build the program's route handlers into a shared library at `out`, for a
/// host that loads it and calls the handlers (see [`emit_library_c`]). Needs a
/// C compiler, like every native build here.
pub fn build_library_c(program: &Program<'_>, out: &str) -> Result<(), NativeError> {
    let checks = std::env::var_os("MIDAD_C_UNCHECKED").is_none();
    crate::phase("emitting C");
    let source = emit_library_c(program, checks)?;
    let c_path = format!("{out}.c");
    std::fs::write(&c_path, &source).map_err(|e| NativeError::Backend(format!("write {c_path}: {e}")))?;
    let mut lib_args: Vec<&str> = vec!["-O2", "-fno-math-errno", "-pthread", "-shared", "-fPIC"];
    if cfg!(target_os = "linux") {
        lib_args.push("-ldl");
    }
    crate::phase("compiling with cc");
    let status = std::process::Command::new("cc")
        .args(&lib_args)
        .args(extra_cflags())
        .args([&c_path, "-o", out])
        .status();
    match status {
        Ok(s) if s.success() => {
            if std::env::var_os("MIDAD_KEEP_C").is_none() {
                let _ = std::fs::remove_file(&c_path);
            }
            Ok(())
        }
        Ok(s) => Err(NativeError::Backend(format!("cc failed with {s}; kept {c_path}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(missing_compiler("cc", None)),
        Err(e) => Err(NativeError::Backend(format!("run cc: {e}"))),
    }
}

/// The C source a native build compiles: the runtime header, the program's
/// functions, its commands, `exec`, `main`, and one exported entry point per
/// route handler. Public so a test can compile it with its own driver and call a
/// handler the way a server would.
pub fn emit_program_c(program: &Program<'_>, checks: bool) -> Result<String, NativeError> {
    emit_c(program, checks, false)
}

/// The C source of a shared library: the same functions and route handlers as
/// [`emit_program_c`], no `main` and no `exec`, and the bridge a host process
/// uses to build a request and read the response (`mx_ffi_*`). A runtime error
/// in a handler returns to the host as an error instead of ending the process.
pub fn emit_library_c(program: &Program<'_>, checks: bool) -> Result<String, NativeError> {
    emit_c(program, checks, true)
}

fn emit_c(program: &Program<'_>, checks: bool, lib: bool) -> Result<String, NativeError> {
    // The checker is the only gate a native build has: a literal path or host
    // is checked at compile time, and a computed one needs a `*` grant. A binary
    // has no permission table to check a computed target against, so it refuses
    // the grant instead of compiling unbounded access.
    crate::reject_wildcard_grants(program)?;
    if lib && !program.states.is_empty() {
        return Err(refuse(
            "a native handler library does not carry `state` yet: its cells are set up in the program's `main`, which a library does not run (run it interpreted, or move the state out of the program)",
        ));
    }
    // A route's handler is an ordinary `function h(req: map): map`, which is
    // exactly the shape a server can call: one map in, one map out. A route
    // written inline has no such function, so it is refused by name rather than
    // compiled into a binary that ignores it.
    for r in &program.routes {
        if r.handler.is_none() {
            return Err(NativeError::Unsupported(format!(
                "route:{} {}: a native build serves a route only when it is answered by a named handler (`handler: name`), not by an inline body",
                r.method, r.path
            )));
        }
    }
    // `persist:` writes the `state` block back after every run. Nothing in the
    // native runtime does that yet, and a binary that ran without persisting
    // would look like it worked: refused by name instead of losing the state.
    if program.front.persist.is_some() {
        return Err(refuse(
            "`persist:` is interpreter-only for now: a native build would run without saving the `state` block, so it refuses rather than losing it (run it interpreted, or drop `persist:`)",
        ));
    }
    let mut funcs = HashMap::new();
    for f in &program.functions {
        let mut params = Vec::new();
        for p in &f.params {
            params.push(ty_of_ast(p.1.clone()).ok_or_else(|| refuse(&format!("parameter type of `{}`", f.name)))?);
        }
        let ret = match f.ret.clone() {
            midad_core::ast::Type::Void => None,
            t => Some(ty_of_ast(t).ok_or_else(|| refuse(&format!("return type of `{}`", f.name)))?),
        };
        funcs.insert(f.name, (params, ret));
    }
    let mut grow = HashSet::new();
    for f in &program.functions {
        let mut state: HashMap<&str, bool> = HashMap::new();
        analyze_block(&f.body, &mut state, &mut grow);
    }
    let mut state: HashMap<&str, bool> = HashMap::new();
    analyze_block(&program.exec, &mut state, &mut grow);
    for c in &program.commands {
        let mut state: HashMap<&str, bool> = HashMap::new();
        analyze_block(&c.body, &mut state, &mut grow);
    }
    // A name C cannot spell is refused here, once, rather than failing later as
    // a `cc` error the user has to read.
    let mut names: HashSet<&str> = HashSet::new();
    for f in &program.functions {
        // function names are mangled, so only parameters and locals are checked
        for p in &f.params {
            names.insert(p.0);
        }
        check_c_names(&f.body, &mut names);
    }
    check_c_names(&program.exec, &mut names);
    for c in &program.commands {
        check_c_names(&c.body, &mut names);
    }
    let mut bad: Vec<&&str> = names.iter().filter(|n| C_KEYWORDS.contains(*n)).collect();
    bad.sort();
    if let Some(name) = bad.first() {
        return Err(refuse(&format!(
            "a variable named `{name}`: it is a C keyword (rename it)"
        )));
    }
    let mut states: HashMap<&str, Cty> = HashMap::new();
    for st in &program.states {
        let t = ty_of_ast(st.ty.clone())
            .ok_or_else(|| refuse(&format!("the type of state `{}`", st.name)))?;
        states.insert(st.name, t);
    }
    // a state name is emitted as `st_NAME`, so a keyword there is fine
    names.retain(|n| !states.contains_key(*n));
    let mut lits: HashMap<String, usize> = HashMap::new();
    for f in &program.functions {
        collect_lits_block(&f.body, &mut lits);
    }
    collect_lits_block(&program.exec, &mut lits);
    for c in &program.commands {
        collect_lits_block(&c.body, &mut lits);
    }
    // State initialisers and intent fallbacks are emitted too (a state cell is
    // initialised in `main`, an intent lowers to its fallback).
    for st in &program.states {
        collect_lits(&st.init, &mut lits);
    }
    for it in &program.intents {
        if let Some(fb) = &it.fallback {
            collect_lits(fb, &mut lits);
        }
    }
    // Template literal text is emitted as data-section strings too: a plan's
    // `Lit` segments are the escaped text the interpreter would write, and the
    // concat chain needs each one as an `mx_lit_N`.
    for t in &program.html {
        let (ops, sites) = midad_core::html::program(&t.nodes);
        for op in ops {
            if let midad_core::html::Op::Lit(text) = op {
                let next = lits.len();
                lits.entry(text).or_insert(next);
            }
        }
        // A template's holes and conditions are expressions rendered at the
        // call site, so a string literal written in one needs a slot too: a
        // hole like `{{ "hi" }}` used to fail the build with "string literal
        // missing from the table".
        for s in sites {
            collect_lits(s.expr, &mut lits);
        }
    }
    let mut em = Emitter {
        out: String::new(),
        checks,
        lits: &lits,
        funcs: funcs.clone(),
        vars: HashMap::new(),
        grow,
        states: &states,
        intents: &program.intents,
        natives: &program.natives,
        html: &program.html,
        par_decls: String::new(),
        par_defs: String::new(),
        par_ids: HashMap::new(),
        par_next: 0,
        par_work: Vec::new(),
        temps: 0,
        ord: 0,
        bound: HashMap::new(),
        scopes: Vec::new(),
        loops: Vec::new(),
        marks: 0,
        budget: lib,
        in_fn: false,
        ret: None,
    };
    for f in &program.functions {
        register_pars(&mut em, &f.body)?;
    }
    register_pars(&mut em, &program.exec)?;
    em.out.push_str("/* generated by mdx: C backend */\n");
    if checks {
        em.out.push_str("#define MX_CHECKS 1\n");
    }
    // Worker threads share objects, so counts are atomic when the program has a
    // `par` loop and plain otherwise.
    if !em.par_ids.is_empty() {
        em.out.push_str("#define MX_PAR 1\n");
    }
    if lib {
        em.out.push_str("#define MX_LIB 1\n#include <setjmp.h>\n");
        // A call's objects from one bump arena, given back at `mx_ffi_end`.
        // A `par` program allocates on other threads, so it keeps malloc.
        // `MIDAD_ARENA=0` at build time keeps malloc everywhere, for measuring
        // the two side by side.
        if em.par_ids.is_empty() && std::env::var("MIDAD_ARENA").as_deref() != Ok("0") {
            em.out.push_str("#define MX_ARENA 1\n");
        }
    }
    em.out.push_str("#include <math.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n");
    // The granted paths, baked in so the runtime can hold a native grant to the
    // file the interpreter's check holds it to: the literal path, with no
    // symlink standing in it.
    em.out.push_str("#define MX_GRANTS_DEFINED 1\n");
    // The directory the source came from: the runtime anchors a relative path
    // and a relative grant to it, the way the interpreter does.
    em.out.push_str("#define MX_PROGRAM_DIR_DEFINED 1\n");
    let dir = program.dir.to_string_lossy().into_owned();
    let _ = writeln!(
        em.out,
        "static const char *mx_program_dir = \"{}\";",
        c_escape(&dir)
    );
    for (name, list) in [
        ("read", &program.front.permissions.fs_read),
        ("write", &program.front.permissions.fs_write),
    ] {
        if list.is_empty() {
            let _ = writeln!(
                em.out,
                "static const char *const mx_grant_{name}[] = {{0}};\nstatic const size_t mx_grant_{name}_n = 0;"
            );
        } else {
            let _ = writeln!(em.out, "static const char *const mx_grant_{name}[] = {{");
            for path in list {
                let _ = writeln!(em.out, "  \"{}\",", c_escape(path));
            }
            let _ = writeln!(
                em.out,
                "}};\nstatic const size_t mx_grant_{name}_n = {};",
                list.len()
            );
        }
    }
    em.out.push_str(FMT_F64);
    em.out.push_str(RUNTIME);
    em.out.push('\n');
    let mut ordered: Vec<(&String, &usize)> = lits.iter().collect();
    ordered.sort_by_key(|(_, i)| **i);
    for (text, i) in ordered {
        let _ = writeln!(
            em.out,
            "static MxStr mx_lit_{i} = {{{}, {}, (char *)\"{}\", 0, MX_IMMORTAL, 0}};",
            text.len(),
            text.len(),
            c_escape(text)
        );
    }
    em.out.push('\n');

    // prototypes first, so functions can call each other in any order
    // `state` variables are file-scope cells so functions and `exec` share them
    for st in &program.states {
        let t = states
            .get(st.name)
            .copied()
            .ok_or_else(|| refuse(&format!("state `{}` has a type that cannot be emitted", st.name)))?;
        let _ = writeln!(em.out, "static {} st_{};", t.c(), st.name);
    }
    em.out.push('\n');

    for f in &program.functions {
        let (params, ret) = funcs
            .get(f.name)
            .ok_or_else(|| NativeError::Backend("function missing from table".into()))?;
        let ps: Vec<String> = params
            .iter()
            .enumerate()
            .map(|(i, t)| format!("{} {}", t.c(), f.params[i].0))
            .collect();
        let _ = writeln!(
            em.out,
            "static {} {}({});",
            ret.unwrap_or(Cty::Int).c(),
            c_fn_name(f.name),
            if ps.is_empty() { "void".to_string() } else { ps.join(", ") }
        );
    }
    // `extern "C"` declarations: the build links these symbols in, so the C
    // compiler needs their prototype and nothing else. The symbol emitted is
    // the C name, which is what the linked object exports.
    for n in &program.natives {
        let ps: Vec<String> = n.params.iter().enumerate().map(|(i, t)| format!("{} a{i}", extern_cty(t.clone()))).collect();
        let _ = writeln!(
            em.out,
            "extern {} {}({});",
            extern_cty(n.ret.clone()),
            n.symbol,
            if ps.is_empty() { "void".to_string() } else { ps.join(", ") }
        );
    }
    em.out.push('\n');
    em.out.push_str(&em.par_decls);
    em.out.push('\n');

    for f in &program.functions {
        let (params, ret) = funcs
            .get(f.name)
            .ok_or_else(|| NativeError::Backend("function missing from table".into()))?
            .clone();
        em.vars.clear();
        let ps: Vec<String> = params
            .iter()
            .enumerate()
            .map(|(i, t)| format!("{} {}", t.c(), f.params[i].0))
            .collect();
        let _ = writeln!(
            em.out,
            "static {} {}_impl({}) {{",
            ret.unwrap_or(Cty::Int).c(),
            c_fn_name(f.name),
            if ps.is_empty() { "void".to_string() } else { ps.join(", ") }
        );
        let mut pre: Vec<(String, Cty)> = Vec::new();
        let _ = writeln!(em.out, "  size_t mx_fm = MX_MARK(); (void)mx_fm;");
        for (i, p) in f.params.iter().enumerate() {
            em.vars.insert(p.0, params[i]);
            // the callee holds its own reference to a parameter, so assigning
            // to it cannot give back one the caller still owns
            if params[i].heap() {
                let _ = writeln!(em.out, "  {};", params[i].retain(p.0));
                pre.push((p.0.to_string(), params[i]));
            }
        }
        em.in_fn = true;
        em.ret = ret;
        em.scopes.clear();
        em.loops.clear();
        let r = em.block_with(&f.body, 1, pre);
        em.in_fn = false;
        r?;
        if let Some(r) = ret {
            let _ = writeln!(em.out, "  return {};", zero_of(r));
        }
        em.out.push_str("}\n\n");
        // Every call goes through a counter, not the C stack: a recursive
        // function stops with the same diagnostic the interpreter gives
        // instead of overflowing the stack and aborting the process. The body
        // keeps its own name plus `_impl` so the recursion inside it lands here.
        let args: Vec<String> = f.params.iter().map(|(n, _)| (*n).to_string()).collect();
        let call = format!("{}_impl({})", c_fn_name(f.name), args.join(", "));
        let decl = format!("static {} {}({})", ret.unwrap_or(Cty::Int).c(), c_fn_name(f.name), if ps.is_empty() { "void".to_string() } else { ps.join(", ") });
        match ret {
            Some(r) => {
                let _ = writeln!(em.out, "{decl} {{ mx_enter(); {} mx_out = {call}; mx_leave(); return mx_out; }}\n", r.c());
            }
            None => {
                let _ = writeln!(em.out, "{decl} {{ mx_enter(); (void){call}; mx_leave(); return 0; }}\n");
            }
        }
    }

    // the exec block becomes main; a library has neither
    if !lib {
    em.vars.clear();
    em.out.push_str("int main(int argc, char **argv) {\n");
    // state initialisers run once, before the `exec` block, like the interpreter
    for st in &program.states {
        let t = states
            .get(st.name)
            .copied()
            .ok_or_else(|| refuse(&format!("state `{}` has a type that cannot be emitted", st.name)))?;
        let v = em.expr(&st.init)?;
        let _ = writeln!(em.out, "  st_{} = {};", st.name, t.retain(&v));
    }
    // A named command runs on its own, with `args` as the words after it, and
    // `exec` does not run: the same dispatch the interpreter does.
    if !program.commands.is_empty() {
        em.out.push_str("  if (argc > 1) {\n");
        for c in &program.commands {
            let _ = writeln!(em.out, "    if (strcmp(argv[1], \"{}\") == 0) {{", c.name);
            em.out.push_str("      MxList *args = mx_args_from(argc, argv, 2);\n");
            em.vars.clear();
            em.vars.insert("args", Cty::List);
            em.block(&c.body, 3)?;
            em.out.push_str("      return 0;\n    }\n");
        }
        em.out.push_str("    fprintf(stderr, \"unknown command `%s`\\n\", argv[1]);\n");
        em.out.push_str("    return 2;\n  }\n");
        em.vars.clear();
    }
    em.block(&program.exec, 1)?;
    // The interpreter runs `exec` and then the entry function (`entry:` or
    // `main`), so the binary does the same. A program whose work is all in
    // `function main()` otherwise builds into something that prints nothing.
    let entry = program.front.entry.as_deref().unwrap_or("main");
    if program.functions.iter().any(|f| f.name == entry) {
        let _ = writeln!(em.out, "  {}( );", c_fn_name(entry));
    }
    em.out.push_str("  return 0;\n}\n");
    }
    em.emit_par_workers()?;
    em.out.push_str(&em.par_defs);

    // A route handler is an ordinary `function h(req: map): map`, so the ABI at
    // the boundary is the one it already has. The wrapper gives the caller a
    // reference it owns and drains everything the call made: the caller is
    // outside the runtime and has no pool to give them back to.
    let mut seen: HashSet<&str> = HashSet::new();
    for r in &program.routes {
        let Some(h) = r.handler else { continue };
        if !seen.insert(h) {
            continue;
        }
        let (params, ret) = funcs
            .get(h)
            .ok_or_else(|| refuse(&format!("route handler `{h}` (no such function)")))?
            .clone();
        if params.as_slice() != [Cty::Map] || ret != Some(Cty::Map) {
            return Err(NativeError::Unsupported(format!(
                "route handler `{h}`: a native build calls it as `function {h}(req: map): map`, which is what a server can pass a request to"
            )));
        }
        let _ = writeln!(
            em.out,
            "\nMxMap *mx_route_{}(MxMap *req) {{\n  size_t mx_fm = MX_MARK(); (void)mx_fm;\n  MxMap *out = {}(req);\n  mx_rm(out);\n  MX_DRAIN(mx_fm);\n  return out;\n}}",
            c_fn_name(h),
            c_fn_name(h)
        );
        if lib {
            let _ = writeln!(
                em.out,
                "\nint mx_ffi_call_{n}(void *req, void **out) {{\n  jmp_buf jb;\n  jmp_buf *prev = mx_lib_jb;\n  if (setjmp(jb)) {{ mx_lib_jb = prev; *out = NULL; mx_arena_off = 1; return -1; }}\n  mx_lib_jb = &jb;\n  mx_arena_off = 0;\n  *out = mx_route_{n}((MxMap *)req);\n  mx_arena_off = 1;\n  mx_lib_jb = prev;\n  return 0;\n}}",
                n = c_fn_name(h)
            );
        }
    }
    if lib {
        // Whether any code path in this module can read the request body: the
        // program's own string literals decide it, not the emitted text (the
        // bridge and the route wrappers mention the key themselves). A program
        // that never writes "body" cannot read one, so the bridge skips the
        // parse; one that does keeps it.
        let wants_body = lits.contains_key("body");
        em.out.push_str(LIB_BRIDGE);
        let _ = writeln!(em.out, "\nint mx_wants_body = {};", if wants_body { 1 } else { 0 });
    }
    Ok(em.out)
}
