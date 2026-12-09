//! The parent loop: generate a case, run it in a child, classify the answer,
//! shrink a crash, write the report.
//!
//! Every case is a child process, which is what makes the three findings
//! distinguishable: a panic exits 101 with a `FUZZ-PANIC` line, a signal says
//! the process was aborted or overflowed its stack, and a case that outlives
//! the timeout is a hang. The input stays on disk the whole time, so a finding
//! is always reproducible with `midad-fuzz replay --file <case>`.

use crate::gen;
use crate::shrink::{shrink, Trial};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Config {
    pub seed: u64,
    pub seconds: Option<u64>,
    pub cases: Option<u64>,
    pub start_index: u64,
    pub timeout_ms: u64,
    pub out: PathBuf,
    pub stages: Vec<String>,
    pub stack_kb: usize,
    pub fuel: u64,
    pub budget_ms: u64,
    pub shrink: bool,
    pub quiet: bool,
    /// Signatures of defects that are already known and being fixed. A case
    /// that matches one is reported as KNOWN and does not fail the run, so CI
    /// stays green while the defect is open and still catches the next one.
    pub known: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Panic,
    Abort,
    Hang,
    Exit,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Panic => "panic",
            Kind::Abort => "abort",
            Kind::Hang => "hang",
            Kind::Exit => "exit",
        }
    }
}

pub struct Crash {
    pub kind: Kind,
    pub detail: String,
    pub stage: String,
    pub stderr: String,
}

/// How one case is run. Held in one place so a trial run and a real run are
/// literally the same command.
pub struct CaseRun<'a> {
    pub exe: &'a Path,
    pub stages: &'a [String],
    pub stack_kb: usize,
    pub fuel: u64,
    pub budget_ms: u64,
    pub timeout_ms: u64,
}

enum Outcome {
    Clean,
    Skip,
    Crash(Crash),
}

/// The wall clock a case gets before it counts as a hang. A megabyte of source
/// is legitimately slower to parse, check and run than a hundred bytes, so the
/// budget grows by one base unit for each megabyte of input and stops at
/// `MAX_CASE_TIMEOUT_MS`. Without the scaling, a big but healthy program reads
/// as a hang and costs the whole budget; without the ceiling, a program that
/// really does loop forever would take longer and longer to catch as the input
/// grows.
const MAX_CASE_TIMEOUT_MS: u64 = 20_000;

fn budget_ms(base_ms: u64, bytes: usize) -> u64 {
    let mb = (bytes / (1024 * 1024)) as u64;
    base_ms
        .saturating_add(base_ms.saturating_mul(mb))
        .min(MAX_CASE_TIMEOUT_MS)
}

impl<'a> CaseRun<'a> {
    fn run(&self, file: &Path, stderr_path: &Path, bytes: usize) -> Outcome {
        let stderr = match std::fs::File::create(stderr_path) {
            Ok(f) => f,
            Err(e) => {
                return Outcome::Crash(Crash {
                    kind: Kind::Exit,
                    detail: format!("cannot open {}: {e}", stderr_path.display()),
                    stage: String::new(),
                    stderr: String::new(),
                })
            }
        };
        let mut cmd = Command::new(self.exe);
        cmd.arg("case")
            .arg("--file")
            .arg(file)
            .arg("--stages")
            .arg(self.stages.join(","))
            .arg("--stack-kb")
            .arg(self.stack_kb.to_string())
            .arg("--fuel")
            .arg(self.fuel.to_string())
            .arg("--budget-ms")
            .arg(self.budget_ms.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr));
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                return Outcome::Crash(Crash {
                    kind: Kind::Exit,
                    detail: format!("cannot start the case process: {e}"),
                    stage: String::new(),
                    stderr: String::new(),
                })
            }
        };
        let started = Instant::now();
        let timeout_ms = budget_ms(self.timeout_ms, bytes);
        let timeout = Duration::from_millis(timeout_ms);
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => {
                    if started.elapsed() > timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Outcome::Crash(Crash {
                            kind: Kind::Hang,
                            detail: format!("no answer within {timeout_ms} ms"),
                            stage: last_stage(
                                &std::fs::read_to_string(stderr_path).unwrap_or_default(),
                            ),
                            stderr: std::fs::read_to_string(stderr_path).unwrap_or_default(),
                        });
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(e) => {
                    return Outcome::Crash(Crash {
                        kind: Kind::Exit,
                        detail: format!("wait failed: {e}"),
                        stage: String::new(),
                        stderr: String::new(),
                    })
                }
            }
        };
        let text = std::fs::read_to_string(stderr_path).unwrap_or_default();
        let stage = last_stage(&text);
        if let Some(sig) = signal_of(&status) {
            let overflow = if text.contains("has overflowed its stack") {
                ": stack overflow"
            } else {
                ""
            };
            return Outcome::Crash(Crash {
                kind: Kind::Abort,
                detail: format!("killed by {sig}{overflow}"),
                stage,
                stderr: text,
            });
        }
        match status.code() {
            Some(0) => Outcome::Clean,
            Some(2) => Outcome::Skip,
            Some(101) => Outcome::Crash(Crash {
                kind: Kind::Panic,
                detail: panic_line(&text),
                stage,
                stderr: text,
            }),
            Some(code) => {
                // A compiled-backend stage that found something says so on its
                // own line; that reads better than "exit status 3".
                let named = text
                    .lines()
                    .find(|l| l.starts_with("FUZZ-NATIVE-"))
                    .map(|l| l.replace('\t', " "))
                    .unwrap_or_else(|| format!("exit status {code}"));
                Outcome::Crash(Crash {
                    kind: Kind::Exit,
                    detail: named,
                    stage,
                    stderr: text,
                })
            }
            None => Outcome::Crash(Crash {
                kind: Kind::Abort,
                detail: "killed by a signal".to_string(),
                stage,
                stderr: text,
            }),
        }
    }
}

impl CaseRun<'_> {
    /// `Some((kind, detail))` when this file crashes, for the shrinker.
    pub fn first_crash(&self, file: &Path, stderr_path: &Path, bytes: usize) -> Option<(Kind, String)> {
        match self.run(file, stderr_path, bytes) {
            Outcome::Crash(c) => Some((c.kind, c.detail)),
            _ => None,
        }
    }
}


#[cfg(unix)]
fn signal_of(status: &std::process::ExitStatus) -> Option<String> {
    use std::os::unix::process::ExitStatusExt;
    status.signal().map(|s| match s {
        4 => "SIGILL".to_string(),
        6 => "SIGABRT".to_string(),
        9 => "SIGKILL".to_string(),
        11 => "SIGSEGV".to_string(),
        other => format!("signal {other}"),
    })
}

#[cfg(not(unix))]
fn signal_of(_status: &std::process::ExitStatus) -> Option<String> {
    None
}

fn last_stage(stderr: &str) -> String {
    stderr
        .lines()
        .filter_map(|l| l.strip_prefix("FUZZ-STAGE\t"))
        .next_back()
        .unwrap_or("unknown")
        .to_string()
}

fn panic_line(stderr: &str) -> String {
    if let Some(line) = stderr.lines().find(|l| l.starts_with("FUZZ-PANIC\t")) {
        return line
            .trim_start_matches("FUZZ-PANIC\t")
            .replace('\t', " at ");
    }
    stderr
        .lines()
        .find(|l| l.contains("panicked at"))
        .unwrap_or("panic without a message")
        .to_string()
}

/// Run the generator for a bounded time or a bounded number of cases. Answers
/// the number of distinct findings, which the CLI turns into the exit code.
pub fn run(cfg: &Config) -> Result<usize, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find my own binary: {e}"))?;
    let run_dir = cfg.out.join(format!("run-{}", stamp()));
    std::fs::create_dir_all(&run_dir)
        .map_err(|e| format!("cannot create {}: {e}", run_dir.display()))?;
    let current = run_dir.join("current.md");
    let trial_file = run_dir.join("trial.md");
    let stderr_path = run_dir.join("stderr.txt");
    let runner = CaseRun {
        exe: &exe,
        stages: &cfg.stages,
        stack_kb: cfg.stack_kb,
        fuel: cfg.fuel,
        budget_ms: cfg.budget_ms,
        timeout_ms: cfg.timeout_ms,
    };
    let mut seen: Vec<(String, u64, u64)> = Vec::new(); // key, count, first index
    let mut findings = 0usize;
    let mut index = cfg.start_index;
    let started = Instant::now();
    let mut last_report = Instant::now();
    println!(
        "midad-fuzz: seed {} stages {} out {}",
        cfg.seed,
        cfg.stages.join(","),
        run_dir.display()
    );
    loop {
        if let Some(secs) = cfg.seconds {
            if started.elapsed() >= Duration::from_secs(secs) {
                break;
            }
        }
        if let Some(n) = cfg.cases {
            if index - cfg.start_index >= n {
                break;
            }
        }
        let case = gen::program(cfg.seed, index);
        if std::fs::write(&current, &case.source).is_err() {
            return Err(format!("cannot write {}", current.display()));
        }
        let outcome = runner.run(&current, &stderr_path, case.source.len());
        if let Outcome::Crash(crash) = outcome {
            let key = signature(&crash);
            if cfg.known.iter().any(|k| k == &key) {
                println!("KNOWN\t{key}\tseed={} index={}", cfg.seed, index);
                index += 1;
                continue;
            }
            if let Some(entry) = seen.iter_mut().find(|e| e.0 == key) {
                entry.1 += 1;
                println!(
                    "  (repeat of {}) index {}: {}",
                    entry.2, index, crash.detail
                );
            } else {
                findings += 1;
                let dir = run_dir.join(format!(
                    "{findings:03}-{}-{}",
                    crash.kind.name(),
                    crash.stage
                ));
                std::fs::create_dir_all(&dir)
                    .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
                let case_path = dir.join("case.md");
                std::fs::write(&case_path, &case.source)
                    .map_err(|e| format!("cannot write case: {e}"))?;
                let smallest = if cfg.shrink {
                    let mut trial = |candidate: &str| -> bool {
                        if std::fs::write(&trial_file, candidate).is_err() {
                            return false;
                        }
                        match runner.run(&trial_file, &stderr_path, candidate.len()) {
                            Outcome::Crash(c) => c.kind == crash.kind,
                            _ => false,
                        }
                    };
                    let (max, secs) = if crash.kind == Kind::Hang {
                        (40, 60)
                    } else {
                        (400, 90)
                    };
                    let mut t = Trial::new(&mut trial, max, secs);
                    let small = shrink(&case.source, &mut t);
                    println!(
                        "  shrunk {} bytes to {} bytes in {} trials",
                        case.source.len(),
                        small.len(),
                        t.used()
                    );
                    std::fs::write(dir.join("smallest.md"), &small)
                        .map_err(|e| format!("cannot write smallest: {e}"))?;
                    Some(small)
                } else {
                    None
                };
                write_report(&dir, cfg, index, &case, &crash, smallest.as_deref(), &exe);
                println!(
                    "FAIL\t{}\tstage={}\tshape={}\tseed={}\tindex={}\t{}",
                    crash.kind.name(),
                    crash.stage,
                    case.shape,
                    cfg.seed,
                    index,
                    dir.display()
                );
                println!("  {}", crash.detail);
                seen.push((key, 1, index));
            }
        }
        index += 1;
        if !cfg.quiet && last_report.elapsed() >= Duration::from_secs(5) {
            let done = index - cfg.start_index;
            let rate = done as f64 / started.elapsed().as_secs_f64().max(0.001);
            println!("  {done} cases, {findings} findings, {rate:.0} cases/s");
            last_report = Instant::now();
        }
    }
    let done = index - cfg.start_index;
    let secs = started.elapsed().as_secs_f64();
    println!(
        "midad-fuzz: {done} cases in {secs:.1}s ({:.0}/s), {findings} distinct findings",
        done as f64 / secs.max(0.001)
    );
    for (key, count, first) in &seen {
        println!("  {count:>5} x {key}  (first at index {first})");
    }
    std::fs::write(run_dir.join("summary.txt"), summary(cfg, done, secs, &seen))
        .map_err(|e| format!("cannot write summary: {e}"))?;
    Ok(findings)
}

/// The stable name of a crash: its kind, the stage that died, and what it said.
fn signature(crash: &Crash) -> String {
    format!("{}|{}|{}", crash.kind.name(), crash.stage, crash.detail)
}

fn summary(cfg: &Config, done: u64, secs: f64, seen: &[(String, u64, u64)]) -> String {
    let mut s = format!(
        "seed {}\nstages {}\ncases {done}\nseconds {secs:.1}\nstack_kb {}\nfuel {}\nrun_budget_ms {}\ncase_timeout_ms {}\nfindings {}\n",
        cfg.seed,
        cfg.stages.join(","),
        cfg.stack_kb,
        cfg.fuel,
        cfg.budget_ms,
        cfg.timeout_ms,
        seen.len()
    );
    for (key, count, first) in seen {
        s.push_str(&format!("{count}\t{key}\tfirst_index {first}\n"));
    }
    s
}

fn write_report(
    dir: &Path,
    cfg: &Config,
    index: u64,
    case: &gen::Case,
    crash: &Crash,
    smallest: Option<&str>,
    exe: &Path,
) {
    let mut r = String::new();
    r.push_str(&format!("# {}\n\n", crash.kind.name()));
    r.push_str(&format!("- detail: {}\n", crash.detail));
    r.push_str(&format!("- stage: {}\n", crash.stage));
    r.push_str(&format!("- shape: {}\n", case.shape));
    r.push_str(&format!("- seed: {}\n- index: {}\n", cfg.seed, index));
    r.push_str(&format!("- source bytes: {}\n", case.source.len()));
    r.push_str(&format!("- stages: {}\n", cfg.stages.join(",")));
    if let Some(s) = smallest {
        r.push_str(&format!("- smallest bytes: {}\n", s.len()));
    }
    r.push_str(&format!(
        "\nreproduce:\n\n```sh\n{} gen --seed {} --index {} --out /tmp/case.md\n{} replay --file /tmp/case.md\n```\n",
        exe.display(),
        cfg.seed,
        index,
        exe.display()
    ));
    r.push_str("\n## stderr\n\n```\n");
    let tail: Vec<&str> = crash.stderr.lines().rev().take(40).collect();
    for line in tail.iter().rev() {
        r.push_str(line);
        r.push('\n');
    }
    r.push_str("```\n");
    let _ = std::fs::write(dir.join("report.txt"), r);
}

fn stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    now.to_string()
}

#[cfg(test)]
mod tests {
    use super::{budget_ms, MAX_CASE_TIMEOUT_MS};

    #[test]
    fn the_budget_grows_with_the_input() {
        assert_eq!(budget_ms(3_000, 0), 3_000);
        assert_eq!(budget_ms(3_000, 999_999), 3_000);
        assert_eq!(budget_ms(3_000, 1024 * 1024), 6_000);
        assert_eq!(budget_ms(3_000, 5 * 1024 * 1024), 18_000);
    }

    #[test]
    fn the_budget_stops_at_the_ceiling() {
        assert_eq!(budget_ms(3_000, 6 * 1024 * 1024), MAX_CASE_TIMEOUT_MS);
        assert_eq!(budget_ms(3_000, 100 * 1024 * 1024), MAX_CASE_TIMEOUT_MS);
    }
}
