//! Working-copy changes (`Repo::diff(HEAD, None)`) as text lines, and commit.

use nimt_diff::anchor::{Edit, NodeId};
use nimt_store::{FileDiff, FileStatus, Repo};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    /// Repo-relative, `/`-separated.
    pub path: String,
    /// `A`, `D` or `M`.
    pub status: char,
    /// One line per edit (CLI style: `~ fn x`, `+`, `-`, `R`, `>`).
    pub lines: Vec<String>,
}

fn status_char(s: FileStatus) -> char {
    match s {
        FileStatus::Added => 'A',
        FileStatus::Deleted => 'D',
        FileStatus::Modified => 'M',
    }
}

fn label(fd: &FileDiff, id: NodeId) -> String {
    match fd.labels.get(&id) {
        Some(l) => match &l.name {
            Some(n) => format!("{} {n}", l.kind),
            None => l.kind.clone(),
        },
        None => "anchor".to_string(),
    }
}

/// One edit as a line, in the CLI's `vcs diff` style (without ids).
pub fn describe_edit(fd: &FileDiff, e: &Edit) -> String {
    let id = e.id();
    match e {
        Edit::Insert { .. } => format!("+ {}", label(fd, id)),
        Edit::Delete { .. } => format!("- {}", label(fd, id)),
        Edit::Rename { old, new, .. } => {
            let kind = fd.labels.get(&id).map_or("anchor", |l| l.kind.as_str());
            format!("R {kind} {old} \u{2192} {new}")
        }
        Edit::Update { trivia_only: true, .. } => format!("~ {} (format)", label(fd, id)),
        Edit::Update { .. } => format!("~ {}", label(fd, id)),
        Edit::Move { .. } => format!("> moved {}", label(fd, id)),
        Edit::Opaque { text_hunks, .. } => format!("? {} ({} text hunks)", label(fd, id), text_hunks.len()),
    }
}

pub fn describe_file(fd: &FileDiff) -> ChangedFile {
    let lines = if fd.structural {
        fd.edits.iter().map(|e| describe_edit(fd, e)).collect()
    } else {
        vec!["(text change)".to_string()]
    };
    ChangedFile { path: fd.path.clone(), status: status_char(fd.status), lines }
}

/// Repo root and the changed files of the working copy against HEAD. Empty
/// when there are no commits yet.
pub fn load_changes(start: &Path) -> Result<(PathBuf, Vec<ChangedFile>), String> {
    let repo = Repo::open(start).map_err(|e| e.to_string())?;
    let files = match repo.head().map_err(|e| e.to_string())? {
        Some(h) => repo.diff(&h, None).map_err(|e| e.to_string())?.iter().map(describe_file).collect(),
        None => Vec::new(),
    };
    Ok((repo.root().to_path_buf(), files))
}

/// Commit the working copy with the repo's default author; the short hash.
pub fn commit_all(start: &Path, message: &str) -> Result<String, String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("enter a commit message".to_string());
    }
    let repo = Repo::open(start).map_err(|e| e.to_string())?;
    let author = repo.default_author();
    repo.commit(message, &author).map(|h| h.short()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_edits_and_commits() {
        let d = tempfile::tempdir().unwrap();
        Repo::init(d.path()).unwrap();
        std::fs::write(d.path().join("a.rs"), "fn alpha() {}\nfn beta() {}\n").unwrap();
        assert!(load_changes(d.path()).unwrap().1.is_empty()); // no commits yet
        assert!(commit_all(d.path(), "  ").is_err());
        commit_all(d.path(), "first").unwrap();
        let (root, files) = load_changes(d.path()).unwrap();
        assert!(files.is_empty());
        assert_eq!(root, d.path().canonicalize().unwrap());
        assert!(commit_all(d.path(), "again").is_err()); // nothing to commit

        std::fs::write(d.path().join("a.rs"), "fn alpha() {}\nfn beta() {}\nfn gamma() {}\n").unwrap();
        std::fs::write(d.path().join("b.rs"), "fn b() {}\n").unwrap();
        let (_, files) = load_changes(d.path()).unwrap();
        assert_eq!(files.len(), 2);
        let a = files.iter().find(|f| f.path == "a.rs").unwrap();
        assert_eq!(a.status, 'M');
        assert!(a.lines.iter().any(|l| l.starts_with("+ ") && l.contains("gamma")), "{:?}", a.lines);
        let b = files.iter().find(|f| f.path == "b.rs").unwrap();
        assert_eq!(b.status, 'A');

        commit_all(d.path(), "second").unwrap();
        assert!(load_changes(d.path()).unwrap().1.is_empty());
    }
}
