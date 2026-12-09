//! `midad.lock`: what a project vendored, from where, and at which version.
//!
//! midad has no registry. A dependency is a directory of `.md` files copied into
//! the project with `midad vendor`, and a copy on its own cannot say which
//! version it is or whether it is still what the library published. So
//! `midad vendor` writes one block per dependency into `midad.lock`, and
//! `midad check` reads it back and refuses a copy that no longer matches.
//!
//! The format is one block per dependency, one fact per line, in a fixed order,
//! sorted, so a diff shows exactly what moved:
//!
//! ```text
//! [[dependency]]
//! into lib/web
//! source https://github.com/midadlang/midad-web
//! version v0.7.0
//! commit 9f2c1ab3d1e0c1f4b7a2e8d6c5b4a39281716051
//! hash sha256:5c1e...
//! file layout.md sha256:3f0a...
//! file view.md sha256:9c11...
//! ```
//!
//! `hash` is the sha256 of the file list below it, one `<hash>  <name>` line per
//! file in order, so a lockfile edited in one place and not the other is caught
//! by the same check that catches an edited copy. `commit` is present when the
//! source is a git repository, and it is what makes "the same version, different
//! bytes" visible.
//!
//! The parser is deliberately small: this file is written by `midad vendor` and
//! read by `midad check`, so it has to be readable by a person in a diff and
//! parseable without a TOML or YAML dependency.

use std::path::{Component, Path, PathBuf};

use midad_core::sha256::{sha256, to_hex};

/// The lockfile's name, at the root of a project.
pub const NAME: &str = "midad.lock";

const HEADER: &str = "\
# midad.lock: written by `midad vendor`; commit it, and do not edit it by hand.
# One block per vendored dependency: where it came from, which version, and the
# sha256 of every file copied. `midad check` refuses a copy that does not match.
";

/// One vendored dependency.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dependency {
    /// Where the copy lives, relative to the project root, with `/` separators.
    pub into: String,
    /// Where it came from: a directory path, or a URL fetched with git.
    pub source: String,
    /// The version the copy claims to be: `--version`, a git describe of the
    /// source, a short commit, or the literal `unversioned`.
    pub version: String,
    /// The commit the files came from, when the source is a git repository.
    pub commit: Option<String>,
    /// The sha256 of the file list, as `sha256:<hex>`.
    pub hash: String,
    /// `(name, sha256:<hex>)` for every file copied, sorted by name.
    pub files: Vec<(String, String)>,
}

/// `sha256:<hex>` for one file's bytes.
pub fn file_hash(bytes: &[u8]) -> String {
    format!("sha256:{}", to_hex(&sha256(bytes)))
}

/// `sha256:<hex>` over the file list: one `<hash>  <name>` line per file, in the
/// order given. The caller sorts, so the same set of bytes gives the same hash
/// whatever order the filesystem listed them in.
pub fn tree_hash(files: &[(String, String)]) -> String {
    let mut buf = String::new();
    for (name, hash) in files {
        buf.push_str(hash);
        buf.push_str("  ");
        buf.push_str(name);
        buf.push('\n');
    }
    format!("sha256:{}", to_hex(&sha256(buf.as_bytes())))
}

/// A hash as it appears in a message: the first twelve hex digits.
pub fn short(hash: &str) -> String {
    let hex = hash.strip_prefix("sha256:").unwrap_or(hash);
    let take = hex.len().min(12);
    match hex.get(..take) {
        Some(head) => format!("sha256:{head}…"),
        None => format!("sha256:{hex}"),
    }
}

fn is_hash(s: &str) -> bool {
    match s.strip_prefix("sha256:") {
        Some(hex) => hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()),
        None => false,
    }
}

/// The lockfile's text for a set of dependencies, sorted and with a header, so
/// writing it twice with the same content writes the same bytes.
pub fn render(deps: &[Dependency]) -> String {
    let mut out = String::from(HEADER);
    let mut order: Vec<&Dependency> = deps.iter().collect();
    order.sort_by(|a, b| a.into.cmp(&b.into));
    for d in order {
        out.push('\n');
        out.push_str("[[dependency]]\n");
        out.push_str(&format!("into {}\n", d.into));
        out.push_str(&format!("source {}\n", d.source));
        out.push_str(&format!("version {}\n", d.version));
        if let Some(commit) = &d.commit {
            out.push_str(&format!("commit {commit}\n"));
        }
        out.push_str(&format!("hash {}\n", d.hash));
        let mut files = d.files.clone();
        files.sort();
        for (name, hash) in &files {
            out.push_str(&format!("file {name} {hash}\n"));
        }
    }
    out
}

/// Parse the lockfile. Every failure names the line it came from.
pub fn parse(text: &str) -> Result<Vec<Dependency>, String> {
    let mut deps: Vec<Dependency> = Vec::new();
    let mut current: Option<Dependency> = None;
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[[dependency]]" {
            if let Some(d) = current.take() {
                deps.push(d);
            }
            current = Some(Dependency::default());
            continue;
        }
        let Some(d) = current.as_mut() else {
            return Err(format!("line {n}: expected `[[dependency]]` before `{line}`"));
        };
        let (key, rest) = match line.split_once(' ') {
            Some((k, r)) => (k, r.trim()),
            None => (line, ""),
        };
        match key {
            "into" => d.into = rest.to_string(),
            "source" => d.source = rest.to_string(),
            "version" => d.version = rest.to_string(),
            "commit" => d.commit = Some(rest.to_string()),
            "hash" => d.hash = rest.to_string(),
            "file" => match rest.rsplit_once(' ') {
                Some((name, hash)) => d.files.push((name.trim().to_string(), hash.trim().to_string())),
                None => return Err(format!("line {n}: expected `file <name> sha256:<hex>`")),
            },
            other => return Err(format!("line {n}: unknown key `{other}`")),
        }
    }
    if let Some(d) = current.take() {
        deps.push(d);
    }
    for (i, d) in deps.iter().enumerate() {
        let block = if d.into.is_empty() { format!("block {}", i + 1) } else { format!("`{}`", d.into) };
        if d.into.is_empty() {
            return Err(format!("{block}: no `into` line"));
        }
        if d.source.is_empty() {
            return Err(format!("{block}: no `source` line"));
        }
        if d.version.is_empty() {
            return Err(format!("{block}: no `version` line"));
        }
        if d.files.is_empty() {
            return Err(format!("{block}: no `file` lines, so there is nothing to check"));
        }
        if !is_hash(&d.hash) {
            return Err(format!("{block}: `hash` is not a sha256: `{}`", d.hash));
        }
        for (name, hash) in &d.files {
            if !is_hash(hash) {
                return Err(format!("{block}: `{name}` has no sha256: `{hash}`"));
            }
        }
        if Path::new(&d.into).is_absolute()
            || Path::new(&d.into)
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            return Err(format!("{block}: `into` must be a path inside the project, not `{}`", d.into));
        }
        if deps[..i].iter().any(|other| other.into == d.into) {
            return Err(format!("{block}: two blocks name the same directory"));
        }
    }
    Ok(deps)
}

/// The lockfile in a project, or `None` when the project has not vendored
/// anything.
pub fn read(root: &Path) -> Result<Option<Vec<Dependency>>, String> {
    let path = root.join(NAME);
    match std::fs::read_to_string(&path) {
        Ok(text) => match parse(&text) {
            Ok(deps) => Ok(Some(deps)),
            Err(e) => Err(format!("{}: {e}", path.display())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// Write the lockfile, sorted, and answer its path.
pub fn write(root: &Path, deps: &[Dependency]) -> Result<PathBuf, String> {
    let path = root.join(NAME);
    std::fs::write(&path, render(deps)).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use super::*;

    fn one() -> Dependency {
        let files = vec![
            ("layout.md".to_string(), file_hash(b"layout\n")),
            ("view.md".to_string(), file_hash(b"view\n")),
        ];
        Dependency {
            into: "lib/web".to_string(),
            source: "https://example.test/web".to_string(),
            version: "v1.2.0".to_string(),
            commit: Some("9f2c1ab".to_string()),
            hash: tree_hash(&files),
            files,
        }
    }

    #[test]
    fn a_rendered_lockfile_parses_back_to_the_same_blocks() {
        let deps = vec![one()];
        let text = render(&deps);
        assert_eq!(parse(&text).expect("parse"), deps);
    }

    #[test]
    fn the_same_blocks_render_to_the_same_bytes_whatever_the_order() {
        let mut a = one();
        a.into = "lib/a".to_string();
        let mut b = one();
        b.into = "lib/b".to_string();
        assert_eq!(render(&[a.clone(), b.clone()]), render(&[b, a]));
    }

    #[test]
    fn the_tree_hash_moves_when_one_file_does() {
        let mut files = vec![("a.md".to_string(), file_hash(b"a"))];
        let before = tree_hash(&files);
        files[0].1 = file_hash(b"b");
        assert_ne!(before, tree_hash(&files));
    }

    #[test]
    fn a_block_with_no_files_is_refused() {
        let text = "[[dependency]]\ninto lib/x\nsource ./x\nversion v1\nhash sha256:0000000000000000000000000000000000000000000000000000000000000000\n";
        let err = parse(text).expect_err("no file lines");
        assert!(err.contains("no `file` lines"), "{err}");
    }

    #[test]
    fn a_path_that_climbs_out_of_the_project_is_refused() {
        let mut d = one();
        d.into = "../elsewhere".to_string();
        let err = parse(&render(&[d])).expect_err("parent dir");
        assert!(err.contains("inside the project"), "{err}");
    }

    #[test]
    fn an_unknown_key_names_its_line() {
        let text = "[[dependency]]\ninto lib/x\nwat yes\n";
        let err = parse(text).expect_err("unknown key");
        assert!(err.contains("line 3") && err.contains("wat"), "{err}");
    }
}
