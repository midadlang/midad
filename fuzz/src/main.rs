//! `midad-fuzz`: a structure-aware fuzzer for the midad front end and
//! interpreter.
//!
//! ```text
//! midad-fuzz run --seconds 60            # generate, run, shrink, report
//! midad-fuzz run --cases 5000 --seed 7   # the same, bounded by count
//! midad-fuzz gen --seed 7 --index 12     # print the case, to reproduce one
//! midad-fuzz replay --file case.md       # run one file through every stage
//! midad-fuzz shrink --file case.md       # the smallest input that still crashes
//! ```
//!
//! Exit status: 0 when no case crashed, 1 when at least one did, 2 when the
//! harness itself could not run. CI uses the status, so a crash found here is a
//! red check rather than a line in a log.

mod case;
mod gen;
mod native;
mod rng;
mod runner;
mod shrink;

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
midad-fuzz: structure-aware fuzzing for the midad parser, checker, interpreter and backends

USAGE
  midad-fuzz run [options]        generate cases, run them, report and shrink crashes
  midad-fuzz gen --seed N --index I [--out FILE]
  midad-fuzz replay --file FILE   run one file through every stage, in the foreground
  midad-fuzz shrink --file FILE   shrink a crashing file, printing the result
  midad-fuzz stats [--seed N --cases M]
                                  how far generated cases get: parse, check, run
  midad-fuzz case --file FILE     internal: one case in this process, for `run`

RUN OPTIONS
  --seed N            run seed (default 1); a case is a pure function of seed and index
  --seconds S         run for S seconds (default 60 when neither bound is given)
  --cases N           run N cases instead
  --start-index I     start at case index I (default 0)
  --timeout-ms N      a case that outlives its budget is a hang (default
                      3000 ms; the budget grows by one base unit per MB of
                      source and stops at 20000 ms)
  --stages LIST       parse,check,fmt,project,run (default: all of them), plus
                      jit and native for the Cranelift and C backends
  --stack-kb N        stack the case runs on (default 8192, the sandbox's size)
  --fuel N            interpreter step budget per case (default 200000)
  --budget-ms N       interpreter wall clock per case (default 500)
  --out DIR           where cases, reports and the summary go (default target/fuzz)
  --known FILE        signatures of known defects, reported but not failing
                      (default: fuzz/known-defects.txt when present)
  --no-shrink         keep the generated case as found, skip minimising
  --quiet             no progress lines, only findings and the summary
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        print!("{USAGE}");
        return ExitCode::from(2);
    };
    let rest = &args[1..];
    let outcome = match cmd {
        "run" => cmd_run(rest),
        "gen" => cmd_gen(rest),
        "replay" => cmd_replay(rest),
        "shrink" => cmd_shrink(rest),
        "case" => cmd_case(rest),
        "stats" => cmd_stats(rest),
        "help" | "-h" | "--help" => {
            print!("{USAGE}");
            Ok(0)
        }
        other => {
            eprintln!("midad-fuzz: unknown command `{other}`\n");
            print!("{USAGE}");
            Ok(2)
        }
    };
    match outcome {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("midad-fuzz: {e}");
            ExitCode::from(2)
        }
    }
}

fn cmd_run(args: &[String]) -> Result<u8, String> {
    let stages = match value(args, "stages") {
        Some(list) => split_stages(&list)?,
        None => case::STAGES.iter().map(|s| (*s).to_string()).collect(),
    };
    let seconds = match value(args, "seconds") {
        Some(v) => Some(parse_num::<u64>(&v, "seconds")?),
        None => None,
    };
    let cases = match value(args, "cases") {
        Some(v) => Some(parse_num::<u64>(&v, "cases")?),
        None => None,
    };
    let cfg = runner::Config {
        seed: num(args, "seed")?.unwrap_or(1),
        seconds: if seconds.is_none() && cases.is_none() {
            Some(60)
        } else {
            seconds
        },
        cases,
        start_index: num(args, "start-index")?.unwrap_or(0),
        timeout_ms: num(args, "timeout-ms")?.unwrap_or(3_000),
        out: value(args, "out")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("target/fuzz")),
        stages,
        stack_kb: num::<usize>(args, "stack-kb")?.unwrap_or(8 * 1024),
        fuel: num(args, "fuel")?.unwrap_or(200_000),
        budget_ms: num(args, "budget-ms")?.unwrap_or(500),
        shrink: !has(args, "no-shrink"),
        quiet: has(args, "quiet"),
        known: load_known(args)?,
    };
    let findings = runner::run(&cfg)?;
    Ok(if findings > 0 { 1 } else { 0 })
}

fn cmd_case(args: &[String]) -> Result<u8, String> {
    let file = value(args, "file").ok_or("case needs --file")?;
    let stages = match value(args, "stages") {
        Some(list) => split_stages(&list)?,
        None => case::STAGES.iter().map(|s| (*s).to_string()).collect(),
    };
    let limits = case::Limits {
        stack_kb: num::<usize>(args, "stack-kb")?.unwrap_or(8 * 1024),
        fuel: num(args, "fuel")?.unwrap_or(200_000),
        budget_ms: num(args, "budget-ms")?.unwrap_or(500),
    };
    Ok(case::run_file(&PathBuf::from(file), &stages, &limits))
}

fn cmd_gen(args: &[String]) -> Result<u8, String> {
    let seed = num(args, "seed")?.unwrap_or(1);
    let index = num(args, "index")?.unwrap_or(0);
    let generated = gen::program(seed, index);
    match value(args, "out") {
        Some(path) => {
            std::fs::write(&path, &generated.source)
                .map_err(|e| format!("cannot write {path}: {e}"))?;
            println!(
                "{path}: {} bytes, shape {}",
                generated.source.len(),
                generated.shape
            );
        }
        None => print!("{}", generated.source),
    }
    Ok(0)
}

/// Run one file through the stages in this process and print what each one
/// said: the diagnostic codes, the formatter's answer, the interpreter's error.
/// For looking at a case by hand; a panic here is the finding, not a harness
/// failure.
fn cmd_replay(args: &[String]) -> Result<u8, String> {
    let file = value(args, "file").ok_or("replay needs --file")?;
    let src = std::fs::read_to_string(&file).map_err(|e| format!("cannot read {file}: {e}"))?;
    println!("{file}: {} bytes", src.len());
    match midad_core::parse::parse(&src) {
        Ok((prog, diags)) => {
            println!(
                "parse: ok, {} blocks' worth of diagnostics ({})",
                diags.len(),
                prog.functions.len()
            );
            for d in diags.iter().take(10) {
                println!("  {}: {}", d.code, d.message);
            }
        }
        Err(d) => println!("parse: {}: {}", d.code, d.message),
    }
    let (prog, diags) = midad_core::analyze(&src);
    let errors = diags.iter().filter(|d| !d.is_warning()).count();
    println!("check: {errors} errors, {} warnings", diags.len() - errors);
    for d in diags.iter().filter(|d| !d.is_warning()).take(10) {
        println!("  {}: {}", d.code, d.message);
    }
    let formatted = midad_core::fmt::format_source(&src);
    println!("fmt: {} bytes", formatted.len());
    if let Some(mut prog) = prog {
        if errors == 0 && prog.front.imports.is_empty() {
            prog.front.permissions = midad_core::ast::Permissions::default();
            prog.front.persist = None;
            match midad_core::runtime::Runtime::new(&prog) {
                Ok(mut rt) => {
                    rt.fuel = 200_000;
                    rt.max_depth = 128;
                    rt.capture = Some(String::new());
                    rt.deadline = Some(
                        midad_core::clock::Instant::now() + std::time::Duration::from_millis(500),
                    );
                    match rt.run_main() {
                        Ok(()) => println!("run: ok"),
                        Err(e) => println!("run: {}", e.message),
                    }
                    if let Some(out) = rt.capture {
                        println!("output:\n{out}");
                    }
                }
                Err(e) => println!("run: refused: {}", e.message),
            }
        }
    }
    Ok(0)
}

fn cmd_shrink(args: &[String]) -> Result<u8, String> {
    let file = value(args, "file").ok_or("shrink needs --file")?;
    let original =
        std::fs::read_to_string(&file).map_err(|e| format!("cannot read {file}: {e}"))?;
    let stages = match value(args, "stages") {
        Some(list) => split_stages(&list)?,
        None => case::STAGES.iter().map(|s| (*s).to_string()).collect(),
    };
    let exe = std::env::current_exe().map_err(|e| format!("cannot find my own binary: {e}"))?;
    let out = PathBuf::from(value(args, "out").unwrap_or_else(|| "target/fuzz".to_string()));
    std::fs::create_dir_all(&out).map_err(|e| format!("cannot create {}: {e}", out.display()))?;
    let trial_file = out.join("trial.md");
    let stderr_path = out.join("stderr.txt");
    let run = runner::CaseRun {
        exe: &exe,
        stages: &stages,
        stack_kb: 8 * 1024,
        fuel: 200_000,
        budget_ms: 500,
        timeout_ms: num(args, "timeout-ms")?.unwrap_or(3_000),
    };
    let first = run.first_crash(&PathBuf::from(&file), &stderr_path, original.len());
    let Some((kind, detail)) = first else {
        println!("{file}: no crash in stages {}", stages.join(","));
        return Ok(0);
    };
    println!("{file}: {kind:?} {detail}");
    let mut trial = |candidate: &str| -> bool {
        if std::fs::write(&trial_file, candidate).is_err() {
            return false;
        }
        matches!(run.first_crash(&trial_file, &stderr_path, candidate.len()), Some((k, _)) if k == kind)
    };
    let mut t = shrink::Trial::new(&mut trial, 400, 120);
    let small = shrink::shrink(&original, &mut t);
    let out_path = out.join("smallest.md");
    std::fs::write(&out_path, &small)
        .map_err(|e| format!("cannot write {}: {e}", out_path.display()))?;
    println!(
        "{} bytes -> {} bytes in {} trials, written to {}",
        original.len(),
        small.len(),
        t.used(),
        out_path.display()
    );
    Ok(0)
}

/// How far generated cases get: what share parses, what share type-checks
/// cleanly, and what share reaches the interpreter. A generator that only ever
/// exercises the parser would look busy and test nothing.
fn cmd_stats(args: &[String]) -> Result<u8, String> {
    let seed = num(args, "seed")?.unwrap_or(1);
    let count = num::<u64>(args, "cases")?.unwrap_or(1_000);
    let show = num::<u64>(args, "show")?.unwrap_or(0);
    // The parser recurses, and one of the shapes this generates is a template
    // nested past the stack a thread gets by default. A big stack here keeps the
    // harness alive to report the case rather than dying with it.
    let spawned = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || {
            let mut parsed = 0u64;
            let mut clean = 0u64;
            let mut ran = 0u64;
            let mut shown = 0u64;
            for index in 0..count {
                let case = gen::program(seed, index);
                let src = case.source.as_str();
                if midad_core::parse::parse(src).is_ok() {
                    parsed += 1;
                }
                let (prog, diags) = midad_core::analyze(src);
                let errors = diags.iter().filter(|d| !d.is_warning()).count();
                if show > 0 && shown < show && errors > 0 && case.shape.starts_with("valid") {
                    shown += 1;
                    println!("---- case {index} ({}) ----", case.shape);
                    for d in diags.iter().filter(|d| !d.is_warning()).take(3) {
                        println!("  {}: {}", d.code, d.message);
                    }
                    let cut: String = src.chars().take(1200).collect();
                    println!("{cut}");
                }
                if errors == 0 && prog.is_some() {
                    clean += 1;
                    if let Some(mut prog) = prog {
                        if prog.front.imports.is_empty() {
                            prog.front.permissions = midad_core::ast::Permissions::default();
                            prog.front.persist = None;
                            if let Ok(mut rt) = midad_core::runtime::Runtime::new(&prog) {
                                rt.fuel = 200_000;
                                rt.max_depth = 128;
                                rt.capture = Some(String::new());
                                rt.deadline = Some(
                                    midad_core::clock::Instant::now()
                                        + std::time::Duration::from_millis(500),
                                );
                                let _ = rt.run_main();
                                ran += 1;
                            }
                        }
                    }
                }
            }
            (parsed, clean, ran)
        })
        .map_err(|e| format!("cannot start the stats thread: {e}"))?;
    let (parsed, clean, ran) = spawned
        .join()
        .map_err(|_| "the stats thread panicked".to_string())?;
    println!(
        "{count} cases: {parsed} parse ({:.0}%), {clean} type-check clean ({:.0}%), {ran} reach the interpreter ({:.0}%)",
        100.0 * parsed as f64 / count as f64,
        100.0 * clean as f64 / count as f64,
        100.0 * ran as f64 / count as f64
    );
    Ok(0)
}

/// The signatures of defects that are already known. `--known FILE` reads a
/// file; with no flag the file shipped next to this crate is used when it is
/// there, so a plain `midad-fuzz run` in CI matches the same list.
fn load_known(args: &[String]) -> Result<Vec<String>, String> {
    let path = match value(args, "known") {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("known-defects.txt"),
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => return Ok(Vec::new()),
    };
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect())
}

fn split_stages(list: &str) -> Result<Vec<String>, String> {
    let stages: Vec<String> = list
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if stages.is_empty() {
        return Err("--stages names no stage".to_string());
    }
    for s in &stages {
        if !case::STAGES.contains(&s.as_str()) && !case::BACKEND_STAGES.contains(&s.as_str()) {
            return Err(format!(
                "unknown stage `{s}`: the stages are {} and {}",
                case::STAGES.join(","),
                case::BACKEND_STAGES.join(",")
            ));
        }
    }
    Ok(stages)
}

fn has(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == &format!("--{name}"))
}

fn value(args: &[String], name: &str) -> Option<String> {
    let flag = format!("--{name}");
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == &flag {
            return it.next().cloned();
        }
        if let Some(rest) = a.strip_prefix(&format!("{flag}=")) {
            return Some(rest.to_string());
        }
    }
    None
}

fn num<T: std::str::FromStr>(args: &[String], name: &str) -> Result<Option<T>, String> {
    match value(args, name) {
        Some(v) => parse_num::<T>(&v, name).map(Some),
        None => Ok(None),
    }
}

fn parse_num<T: std::str::FromStr>(v: &str, name: &str) -> Result<T, String> {
    v.parse::<T>()
        .map_err(|_| format!("--{name} takes a number, got `{v}`"))
}
