//! `midad vendor`: copy a library's files into a project, and record where they
//! came from.
//!
//! midad has no registry, so using a library means copying its files into your
//! project. `midad vendor` copies the `.md` files, writes a `.vendor` manifest
//! next to them (a fingerprint per file, so a copy edited in place is a `W003`
//! warning), and, when the copy lands inside a project, records it in
//! `midad.lock` with its source, its version and the sha256 of every file.
//!
//! `midad vendor --update` re-reads a recorded dependency from its source and
//! rewrites the lockfile with what it found. `midad check` refuses a copy that no
//! longer matches the lockfile. That is a dependency story without a registry:
//! a directory or a git URL is the transport, the version is a claim the lockfile
//! records, and the hashes are what is enforced.
//!
//! This is a fingerprint, not a signature. It catches drift and a changed copy;
//! it does not defend against anyone who wants to forge the lockfile.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::lockfile::{self, Dependency};

/// The manifest written into a vendored directory.
pub const MANIFEST: &str = ".vendor";

/// What a command reports: one message for stdout, warnings for stderr.
pub struct Report {
    pub message: String,
    pub warnings: Vec<String>,
}

/// One thing `midad check` refuses about a vendored copy.
pub struct Problem {
    pub message: String,
    pub help: String,
    pub file: Option<String>,
}

/// FNV-1a, 64-bit. Small, dependency-free, and good enough to notice that a
/// file changed. The lockfile uses sha256 instead; this stays as it is so a
/// `.vendor` file written by an older midad still reads the same way.
fn fingerprint(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn fingerprint_file(path: &Path) -> Result<u64, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(fingerprint(&bytes))
}

/// Where `midad vendor <src>` puts the copy when `--into` is not given:
/// `lib/<name of src>`.
fn default_into(src: &str) -> PathBuf {
    let trimmed = src.trim_end_matches('/');
    let name = Path::new(trimmed)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "lib".to_string());
    let name = match name.strip_suffix(".git") {
        Some(stem) if !stem.is_empty() => stem.to_string(),
        _ => name,
    };
    PathBuf::from("lib").join(name)
}

fn files_word(n: usize) -> &'static str {
    if n == 1 {
        "file"
    } else {
        "files"
    }
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// A path as a reader of the project sees it: relative to the project root when
/// it is inside it, and the whole path when it is not.
fn shown(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) => rel.display().to_string(),
        Err(_) => path.display().to_string(),
    }
}

/// The source to read now. A relative path in the lockfile is relative to the
/// project root, which is where `midad vendor` was run from, so `--update`
/// finds it from any directory in the project.
fn resolved_source(root: &Path, source: &str) -> String {
    if is_url(source) || Path::new(source).is_absolute() {
        return source.to_string();
    }
    let at_root = root.join(source);
    if at_root.is_dir() {
        at_root.display().to_string()
    } else {
        source.to_string()
    }
}

/// A source is a URL when it names a scheme git understands, or an scp-style
/// `git@host:path`. Anything else is a directory on this machine.
fn is_url(source: &str) -> bool {
    ["http://", "https://", "ssh://", "git://", "file://"].iter().any(|p| source.starts_with(p))
        || source.starts_with("git@")
}

fn git(args: &[&str]) -> Result<String, String> {
    let out = Command::new("git").args(args).output().map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { format!("git {} failed", args.join(" ")) } else { err });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn temp_dir() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("midad-vendor-{}-{nanos}", std::process::id()))
}

/// The library's files, and the commit they came from when there is one.
struct Fetched {
    dir: PathBuf,
    commit: Option<String>,
    cleanup: Option<PathBuf>,
}

impl Fetched {
    fn clean(&self) {
        if let Some(dir) = &self.cleanup {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Fetch a dependency's files: a directory is used as it is, a URL is cloned at
/// `rev` into a temporary directory that the caller removes.
fn fetch(source: &str, rev: Option<&str>) -> Result<Fetched, String> {
    if !is_url(source) {
        let dir = PathBuf::from(source);
        if !dir.is_dir() {
            return Err(format!("{source}: not a directory, and not a URL"));
        }
        let at = dir.to_string_lossy().into_owned();
        let commit = git(&["-C", &at, "rev-parse", "HEAD"]).ok().filter(|s| !s.is_empty());
        return Ok(Fetched { dir, commit, cleanup: None });
    }
    let dir = temp_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let at = dir.to_string_lossy().into_owned();
    let want = rev.unwrap_or("HEAD");
    let cloned = (|| -> Result<String, String> {
        git(&["init", "-q", &at])?;
        git(&["-C", &at, "remote", "add", "origin", source])?;
        // A shallow fetch of one ref is the cheap path; a server that refuses a
        // bare commit as a ref still answers a full fetch of it.
        if git(&["-C", &at, "fetch", "-q", "--depth", "1", "origin", want]).is_err() {
            git(&["-C", &at, "fetch", "-q", "origin", want]).map_err(|e| format!("{source}: cannot fetch {want}: {e}"))?;
        }
        git(&["-C", &at, "checkout", "-q", "FETCH_HEAD"])?;
        git(&["-C", &at, "rev-parse", "HEAD"])
    })();
    match cloned {
        Ok(commit) => Ok(Fetched { dir: dir.clone(), commit: Some(commit), cleanup: Some(dir) }),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(e)
        }
    }
}

/// The version a copy claims to be.
///
/// `--version` wins, because the person vendoring knows what they checked out.
/// Without it a git source is its commit (a tag can move, a commit cannot), and
/// a directory is whatever `git describe` says when the directory is a work
/// tree. A directory that is not in git has no version to report, and the
/// lockfile says so rather than inventing one.
fn version_of(source: &str, dir: &Path, commit: &Option<String>, asked: Option<&str>) -> String {
    if let Some(v) = asked {
        return v.to_string();
    }
    if is_url(source) {
        if let Some(c) = commit {
            return c.chars().take(12).collect();
        }
        return "unversioned".to_string();
    }
    let at = dir.to_string_lossy().into_owned();
    match git(&["-C", &at, "describe", "--tags", "--always", "--dirty"]) {
        Ok(v) if !v.is_empty() => v,
        _ => "unversioned".to_string(),
    }
}

/// Every `.md` file in a directory, flat and sorted. A library is a directory of
/// files that import each other by relative path, and a nested copy would
/// silently change those paths.
fn md_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "md"))
        .collect();
    files.sort();
    Ok(files)
}

/// Copy the files into `target`, answering `(name, sha256)` per file.
fn copy_into(files: &[PathBuf], target: &Path) -> Result<Vec<(String, String)>, String> {
    std::fs::create_dir_all(target).map_err(|e| format!("cannot create {}: {e}", target.display()))?;
    let mut out = Vec::new();
    for f in files {
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let bytes = std::fs::read(f).map_err(|e| format!("cannot read {}: {e}", f.display()))?;
        let to = target.join(&name);
        std::fs::write(&to, &bytes).map_err(|e| format!("cannot write {}: {e}", to.display()))?;
        out.push((name, lockfile::file_hash(&bytes)));
    }
    out.sort();
    Ok(out)
}

/// The `.vendor` manifest: the copy's own record of what was written into it,
/// which `midad check` reads as a `W003` warning when the copy is edited and no
/// lockfile covers it.
fn write_manifest(target: &Path, source: &str, copied: &[(String, String)]) -> Result<(), String> {
    let mut manifest = String::from("# written by `midad vendor`; do not edit\n");
    manifest.push_str(&format!("source: {source}\n"));
    for (name, _) in copied {
        let path = target.join(name);
        let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        manifest.push_str(&format!("{:016x}  {name}\n", fingerprint(&bytes)));
    }
    let path = target.join(MANIFEST);
    std::fs::write(&path, manifest).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// The project a copy lands in: the nearest directory at or above `target` that
/// holds `midad.toml`. `None` when the copy is not inside a project, and then
/// there is no lockfile to write.
fn project_root(target: &Path) -> Option<PathBuf> {
    let mut dir = canonical(target);
    loop {
        if dir.join("midad.toml").is_file() {
            return Some(dir);
        }
        dir = dir.parent()?.to_path_buf();
    }
}

/// `target` relative to `root`, with `/` separators, which is how the lockfile
/// records it: the lockfile is committed, so it cannot hold a path that is only
/// true on this machine.
fn relative_into(root: &Path, target: &Path) -> Result<String, String> {
    let root = canonical(root);
    let target = canonical(target);
    let rel = target.strip_prefix(&root).map_err(|_| {
        format!(
            "{} is outside the project {}: a vendored copy lives inside the project it belongs to",
            target.display(),
            root.display()
        )
    })?;
    let mut out = String::new();
    for part in rel.components() {
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(&part.as_os_str().to_string_lossy());
    }
    if out.is_empty() {
        return Err(format!("{} is the project root itself; give --into a directory under it", target.display()));
    }
    Ok(out)
}

fn normalize(path: &str) -> String {
    path.trim_end_matches('/').trim_start_matches("./").replace('\\', "/")
}

fn recorded(deps: &[Dependency]) -> String {
    let names: Vec<String> = deps.iter().map(|d| d.into.clone()).collect();
    names.join(", ")
}

/// Copy a library in, and record it.
pub fn vendor(src: &str, into: Option<&str>, version: Option<&str>) -> Result<Report, String> {
    let target = match into {
        Some(d) => PathBuf::from(d),
        None => default_into(src),
    };
    std::fs::create_dir_all(&target).map_err(|e| format!("cannot create {}: {e}", target.display()))?;
    // The project the copy lands in is settled before anything is written: a
    // target the lockfile could not record is a mistake worth reporting before
    // the copy exists, not after.
    let root = project_root(&target);
    let rel = match &root {
        Some(root) => Some(relative_into(root, &target)?),
        None => None,
    };
    let fetched = fetch(src, version)?;
    let files = match md_files(&fetched.dir) {
        Ok(f) => f,
        Err(e) => {
            fetched.clean();
            return Err(e);
        }
    };
    if files.is_empty() {
        fetched.clean();
        return Err(format!("{src}: no .md files to vendor"));
    }
    let copied = match copy_into(&files, &target) {
        Ok(c) => c,
        Err(e) => {
            fetched.clean();
            return Err(e);
        }
    };
    let version = version_of(src, &fetched.dir, &fetched.commit, version);
    if let Err(e) = write_manifest(&target, src, &copied) {
        fetched.clean();
        return Err(e);
    }
    let mut warnings = Vec::new();
    let mut message = format!("{} {} vendored into {} from {src}", copied.len(), files_word(copied.len()), target.display());
    match (&root, rel) {
        (Some(root), Some(rel)) => {
            let mut deps = lockfile::read(root)?.unwrap_or_default();
            deps.retain(|d| d.into != rel);
            deps.push(Dependency {
                into: rel.clone(),
                source: src.to_string(),
                version: version.clone(),
                commit: fetched.commit.clone(),
                hash: lockfile::tree_hash(&copied),
                files: copied.clone(),
            });
            lockfile::write(root, &deps)?;
            message.push_str(&format!("\n{rel} recorded in {} at version {version}", lockfile::NAME));
        }
        _ => warnings.push(format!(
            "no midad.toml above {}: the copy carries {}/{} only, so nothing records it for `midad check`; run `midad vendor` inside a project to get a {}",
            target.display(),
            target.display(),
            MANIFEST,
            lockfile::NAME
        )),
    }
    fetched.clean();
    Ok(Report { message, warnings })
}

/// Re-read every recorded dependency, or one of them, from its source, and
/// rewrite the lockfile with what is there now.
pub fn update(target: Option<&str>, version: Option<&str>) -> Result<Report, String> {
    let cwd = std::env::current_dir().map_err(|e| format!("cannot read the current directory: {e}"))?;
    let root = project_root(&cwd).ok_or_else(|| {
        format!("{}: no midad.toml here, so there is no project whose {} to update", cwd.display(), lockfile::NAME)
    })?;
    let mut deps = lockfile::read(&root)?
        .ok_or_else(|| format!("{}: no {} to update", root.display(), lockfile::NAME))?;
    if deps.is_empty() {
        return Err(format!("{}: {} records no dependencies", root.display(), lockfile::NAME));
    }
    let wanted: Vec<usize> = match target {
        Some(t) => {
            let want = normalize(t);
            let found: Vec<usize> = deps
                .iter()
                .enumerate()
                .filter(|(_, d)| normalize(&d.into) == want)
                .map(|(i, _)| i)
                .collect();
            if found.is_empty() {
                return Err(format!("{t}: not in {}; it records {}", lockfile::NAME, recorded(&deps)));
            }
            found
        }
        None => (0..deps.len()).collect(),
    };
    let mut message = String::new();
    let mut warnings = Vec::new();
    let mut changed_any = false;
    for i in wanted {
        let old = deps[i].clone();
        let target_dir = root.join(&old.into);
        // The recorded version is the ref to fetch. If it is gone from the
        // remote, the commit recorded beside it is the fallback: that is the
        // one thing about the copy that cannot be moved.
        let source = resolved_source(&root, &old.source);
        let fetched = match fetch(&source, version.or(Some(old.version.as_str()))) {
            Ok(f) => f,
            Err(first) => match (&old.commit, version) {
                (Some(commit), None) => fetch(&source, Some(commit)).map_err(|_| first)?,
                _ => return Err(first),
            },
        };
        let files = match md_files(&fetched.dir) {
            Ok(f) => f,
            Err(e) => {
                fetched.clean();
                return Err(e);
            }
        };
        if files.is_empty() {
            fetched.clean();
            return Err(format!("{}: no .md files to vendor", old.source));
        }
        // A copy edited by hand is put back the way the source has it, and that
        // is worth a line: an edit that disappears without a word is the one
        // thing a person would not forgive.
        let mut restored: Vec<String> = Vec::new();
        for (name, hash) in &old.files {
            let path = target_dir.join(name);
            match std::fs::read(&path) {
                Ok(bytes) => {
                    if &lockfile::file_hash(&bytes) != hash {
                        restored.push(name.clone());
                    }
                }
                Err(_) => restored.push(name.clone()),
            }
        }
        let copied = match copy_into(&files, &target_dir) {
            Ok(c) => c,
            Err(e) => {
                fetched.clean();
                return Err(e);
            }
        };
        // The directory is the dependency: a file the library deleted must not
        // survive in the copy.
        let mut removed: Vec<String> = Vec::new();
        for (name, _) in &old.files {
            if !copied.iter().any(|(n, _)| n == name) {
                let path = target_dir.join(name);
                if path.exists() {
                    std::fs::remove_file(&path).map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
                }
                removed.push(name.clone());
            }
        }
        let version_now = version.map(str::to_string).unwrap_or_else(|| old.version.clone());
        let changed: Vec<String> = copied
            .iter()
            .filter(|(n, h)| old.files.iter().any(|(on, oh)| on == n && oh != h))
            .map(|(n, _)| n.clone())
            .collect();
        let added: Vec<String> = copied
            .iter()
            .filter(|(n, _)| !old.files.iter().any(|(on, _)| on == n))
            .map(|(n, _)| n.clone())
            .collect();
        if let Err(e) = write_manifest(&target_dir, &old.source, &copied) {
            fetched.clean();
            return Err(e);
        }
        let content_changed = !(changed.is_empty() && added.is_empty() && removed.is_empty());
        if content_changed {
            message.push_str(&format!(
                "{}: {} changed, {} added, {} removed (source {}, version {})\n",
                old.into,
                changed.len(),
                added.len(),
                removed.len(),
                old.source,
                version_now
            ));
            for name in &changed {
                let before = old.files.iter().find(|(n, _)| n == name).map(|(_, h)| h.as_str()).unwrap_or("");
                let after = copied.iter().find(|(n, _)| n == name).map(|(_, h)| h.as_str()).unwrap_or("");
                message.push_str(&format!(
                    "  changed  {}/{name}  {} -> {}\n",
                    old.into,
                    lockfile::short(before),
                    lockfile::short(after)
                ));
            }
            for name in &added {
                let after = copied.iter().find(|(n, _)| n == name).map(|(_, h)| h.as_str()).unwrap_or("");
                message.push_str(&format!("  added    {}/{name}  {}\n", old.into, lockfile::short(after)));
            }
            for name in &removed {
                message.push_str(&format!("  removed  {}/{name}\n", old.into));
            }
            if version.is_none() {
                warnings.push(format!(
                    "{} changed under the same version {version_now}: the version no longer names one content. Pass `--version <new>` to record a different one",
                    old.into
                ));
            }
        } else if !restored.is_empty() {
            message.push_str(&format!(
                "{}: {} {} in the copy did not match {} and {} restored from {} (version {})\n",
                old.into,
                restored.len(),
                files_word(restored.len()),
                lockfile::NAME,
                if restored.len() == 1 { "was" } else { "were" },
                old.source,
                version_now
            ));
            for name in &restored {
                message.push_str(&format!("  restored {}/{name}\n", old.into));
            }
        } else if old.version != version_now || old.commit != fetched.commit {
            message.push_str(&format!(
                "{}: version {} -> {} (source {}, {})\n",
                old.into,
                old.version,
                version_now,
                old.source,
                lockfile::short(&lockfile::tree_hash(&copied))
            ));
        } else {
            message.push_str(&format!(
                "{} is up to date (source {}, version {}, {})\n",
                old.into,
                old.source,
                version_now,
                lockfile::short(&lockfile::tree_hash(&copied))
            ));
        }
        let new = Dependency {
            into: old.into.clone(),
            source: old.source.clone(),
            version: version_now,
            commit: fetched.commit.clone(),
            hash: lockfile::tree_hash(&copied),
            files: copied.clone(),
        };
        if new != old {
            changed_any = true;
        }
        deps[i] = new;
        fetched.clean();
    }
    let text = message.trim_end().to_string();
    let message = if changed_any {
        lockfile::write(&root, &deps)?;
        format!("{text}\n{} updated", lockfile::NAME)
    } else {
        text
    };
    Ok(Report { message, warnings })
}

/// Every problem `midad check` should refuse: a copy that no longer matches the
/// lockfile, a file that is missing, a directory that is gone, and a lockfile
/// whose own hashes disagree. Answers `(problems, drift warnings)`; the drift
/// warnings are the `W003` messages for copies no lockfile covers.
pub fn audit(root: &Path) -> (Vec<Problem>, Vec<String>) {
    let deps = match lockfile::read(root) {
        Ok(Some(deps)) => deps,
        Ok(None) => return (Vec::new(), drift(root, &BTreeSet::new())),
        Err(e) => {
            return (
                vec![Problem {
                    message: e,
                    help: format!(
                        "fix it, or delete {} to go back to the copies' own {} files",
                        lockfile::NAME, MANIFEST
                    ),
                    file: Some(root.join(lockfile::NAME).display().to_string()),
                }],
                Vec::new(),
            )
        }
    };
    let mut problems = Vec::new();
    let mut covered: BTreeSet<PathBuf> = BTreeSet::new();
    for d in &deps {
        let dir = root.join(&d.into);
        covered.insert(canonical(&dir));
        if !dir.is_dir() {
            problems.push(Problem {
                message: format!("{} is recorded in {} but the directory is gone", d.into, lockfile::NAME),
                help: format!(
                    "run `midad vendor --update {}` to copy it back from {}, or delete its block from {}",
                    d.into,
                    d.source,
                    lockfile::NAME
                ),
                file: Some(shown(root, &dir)),
            });
            continue;
        }
        if lockfile::tree_hash(&d.files) != d.hash {
            problems.push(Problem {
                message: format!(
                    "{}: the hash recorded for {} does not match its own file list",
                    lockfile::NAME,
                    d.into
                ),
                help: format!(
                    "{} was edited by hand; run `midad vendor --update {}` to write it again from the source",
                    lockfile::NAME,
                    d.into
                ),
                file: Some(root.join(lockfile::NAME).display().to_string()),
            });
            continue;
        }
        for (name, hash) in &d.files {
            let path = dir.join(name);
            match std::fs::read(&path) {
                Ok(bytes) => {
                    let got = lockfile::file_hash(&bytes);
                    if &got != hash {
                        problems.push(Problem {
                            message: format!(
                                "{} does not match {}: recorded {}, found {} (vendored from {} at {})",
                                shown(root, &path),
                                lockfile::NAME,
                                lockfile::short(hash),
                                lockfile::short(&got),
                                d.source,
                                d.version
                            ),
                            help: format!(
                                "run `midad vendor --update {}` to take the current bytes and record them, or delete its block from {} if you meant to fork the copy",
                                d.into,
                                lockfile::NAME
                            ),
                            file: Some(shown(root, &path)),
                        });
                    }
                }
                Err(_) => problems.push(Problem {
                    message: format!("{} is recorded in {} but is missing", shown(root, &path), lockfile::NAME),
                    help: format!(
                        "run `midad vendor --update {}` to copy it back from {}, or delete its block from {}",
                        d.into,
                        d.source,
                        lockfile::NAME
                    ),
                    file: Some(shown(root, &path)),
                }),
            }
        }
        for file in md_files(&dir).unwrap_or_default() {
            let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !d.files.iter().any(|(known, _)| known == &name) {
                problems.push(Problem {
                    message: format!("{} is in the copy of {} but not in {}", shown(root, &file), d.into, lockfile::NAME),
                    help: format!(
                        "run `midad vendor --update {}` to record it, or delete it, or delete the block from {} if you meant to fork the copy",
                        d.into,
                        lockfile::NAME
                    ),
                    file: Some(shown(root, &file)),
                });
            }
        }
    }
    (problems, drift(root, &covered))
}

/// Every vendored directory under `root` whose copy no longer matches its
/// `.vendor` manifest, skipping the ones a lockfile entry covers: the lockfile
/// is the stricter record, and one problem should be reported once.
pub fn drift(root: &Path, covered: &BTreeSet<PathBuf>) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name();
            if p.is_dir() {
                // `.git` is never a project, and `target` is a build directory
                // that can be enormous.
                if name != ".git" && name != "target" && name != "node_modules" {
                    stack.push(p);
                }
                continue;
            }
            if name != MANIFEST {
                continue;
            }
            if covered.contains(&canonical(&dir)) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else { continue };
            let mut source = String::from("(unknown)");
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some(s) = line.strip_prefix("source:") {
                    source = s.trim().to_string();
                    continue;
                }
                let mut parts = line.split_whitespace();
                let (Some(hex), Some(file)) = (parts.next(), parts.next()) else { continue };
                let Ok(want) = u64::from_str_radix(hex, 16) else { continue };
                let path = dir.join(file);
                let where_ = dir.display();
                match fingerprint_file(&path) {
                    Ok(got) if got == want => {}
                    Ok(_) => out.push(format!(
                        "{where_}/{file} has changed since it was vendored from {source}: run `midad vendor {source}` to refresh it, or delete {where_}/{MANIFEST} if you meant to fork it"
                    )),
                    Err(_) => out.push(format!("{where_}/{file} is listed in {where_}/{MANIFEST} but is missing")),
                }
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("midad-vendor-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("temp dir");
        d
    }

    #[test]
    fn vendor_copies_and_drift_notices_a_changed_copy() {
        let root = scratch("copy");
        let lib = root.join("midad-web");
        std::fs::create_dir_all(&lib).expect("lib");
        std::fs::write(lib.join("view.md"), "one\n").expect("write");
        std::fs::write(lib.join("notes.txt"), "not markdown\n").expect("write");
        let into = root.join("app/lib/web");

        let src = lib.to_str().expect("utf8");
        let report = vendor(src, Some(into.to_str().expect("utf8")), None).expect("vendor");
        assert!(report.message.starts_with("1 file vendored"), "{}", report.message);
        assert!(!report.warnings.is_empty(), "a copy outside a project says why it has no lockfile");
        assert!(into.join("view.md").exists());
        assert!(!into.join("notes.txt").exists(), "only .md files are vendored");
        assert!(!into.join(lockfile::NAME).exists(), "no project, no lockfile");
        assert!(drift(&root, &BTreeSet::new()).is_empty(), "a fresh copy is not drift");

        std::fs::write(into.join("view.md"), "edited\n").expect("write");
        let d = drift(&root, &BTreeSet::new());
        assert_eq!(d.len(), 1, "{d:?}");
        assert!(d[0].contains("view.md has changed since it was vendored"), "{d:?}");
    }

    #[test]
    fn a_missing_vendored_file_is_reported() {
        let root = scratch("missing");
        let lib = root.join("lib-src");
        std::fs::create_dir_all(&lib).expect("lib");
        std::fs::write(lib.join("a.md"), "a\n").expect("write");
        let into = root.join("app/lib");
        vendor(lib.to_str().expect("utf8"), Some(into.to_str().expect("utf8")), None).expect("vendor");
        std::fs::remove_file(into.join("a.md")).expect("remove");
        let d = drift(&root, &BTreeSet::new());
        assert_eq!(d.len(), 1, "{d:?}");
        assert!(d[0].contains("is missing"), "{d:?}");
    }

    #[test]
    fn the_same_bytes_give_the_same_fingerprint() {
        assert_eq!(fingerprint(b"abc"), fingerprint(b"abc"));
        assert_ne!(fingerprint(b"abc"), fingerprint(b"abd"));
    }

    #[test]
    fn vendoring_into_a_project_records_the_copy_and_check_refuses_an_edit() {
        let root = scratch("project");
        std::fs::write(root.join("midad.toml"), "[project]\nentry = \"main.md\"\n").expect("manifest");
        std::fs::write(root.join("main.md"), "---\nmidad: \"0.1\"\nmodule: app\n---\n").expect("main");
        let lib = root.join("src-lib");
        std::fs::create_dir_all(&lib).expect("lib");
        std::fs::write(lib.join("a.md"), "a\n").expect("write");
        std::fs::write(lib.join("b.md"), "b\n").expect("write");

        let into = root.join("lib/web");
        let report = vendor(lib.to_str().expect("utf8"), Some(into.to_str().expect("utf8")), Some("v1.0.0")).expect("vendor");
        assert!(report.message.contains("lib/web recorded in"), "{}", report.message);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);

        let deps = lockfile::read(&root).expect("read").expect("a lockfile");
        assert_eq!(deps.len(), 1);
        let d = &deps[0];
        assert_eq!(d.into, "lib/web");
        assert_eq!(d.version, "v1.0.0");
        assert_eq!(d.files.len(), 2);
        assert_eq!(d.hash, lockfile::tree_hash(&d.files));
        assert!(d.commit.is_none(), "a plain directory has no commit");

        let (problems, warnings) = audit(&root);
        assert!(problems.is_empty(), "{:?}", problems.iter().map(|p| &p.message).collect::<Vec<_>>());
        assert!(warnings.is_empty(), "{warnings:?}");

        std::fs::write(into.join("a.md"), "edited\n").expect("write");
        let (problems, _) = audit(&root);
        assert_eq!(problems.len(), 1, "{:?}", problems.iter().map(|p| &p.message).collect::<Vec<_>>());
        assert!(problems[0].message.contains("does not match midad.lock"), "{}", problems[0].message);
        assert!(problems[0].help.contains("midad vendor --update lib/web"), "{}", problems[0].help);
    }

}
