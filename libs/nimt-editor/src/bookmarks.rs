//! Bookmarks in the editor: the switcher's list model, checkout / merge /
//! create against the repo (no UI), and the "next conflict" walk across files.

use crate::fuzzy::fuzzy_score;
use nimt_store::{Error, MergeOutcome, Repo};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookmarkEntry {
    pub name: String,
    pub short: String,
    pub message: String,
    pub active: bool,
}

impl BookmarkEntry {
    /// The switcher row.
    pub fn label(&self) -> String {
        let mark = if self.active { "\u{25cf}" } else { " " };
        format!("{mark} {}  {}  {}", self.name, self.short, self.message)
    }
}

/// Shown when unsaved or uncommitted changes block a checkout or merge.
pub const DIRTY_MESSAGE: &str = "Save and commit (or discard) your changes before switching bookmarks";

/// Why a repo operation did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpError {
    /// Uncommitted saved changes in the working copy.
    Dirty(String),
    Other(String),
}

impl OpError {
    pub fn message(&self) -> &str {
        match self {
            OpError::Dirty(m) | OpError::Other(m) => m,
        }
    }
}

impl From<Error> for OpError {
    fn from(e: Error) -> Self {
        match e {
            Error::DirtyWorkingCopy => OpError::Dirty(DIRTY_MESSAGE.to_string()),
            e => OpError::Other(e.to_string()),
        }
    }
}

/// Result of a completed checkout or merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpReport {
    /// The status-bar note.
    pub note: String,
    /// Absolute paths of files left with conflict markers (merge only).
    pub conflicted: Vec<PathBuf>,
    /// The working copy changed on disk (open tabs must reload).
    pub changed: bool,
}

/// Active bookmark first, then by name.
pub fn sort_entries(entries: &mut [BookmarkEntry]) {
    entries.sort_by(|a, b| b.active.cmp(&a.active).then_with(|| a.name.cmp(&b.name)));
}

/// Indices of `entries` matching `query` (all, in list order, when empty;
/// else best fuzzy match first, ties in list order), at most `limit`.
pub fn filter(query: &str, entries: &[BookmarkEntry], limit: usize) -> Vec<usize> {
    if query.is_empty() {
        return (0..entries.len()).take(limit).collect();
    }
    let mut hits: Vec<(i32, usize)> =
        entries.iter().enumerate().filter_map(|(i, e)| fuzzy_score(query, &e.name).map(|s| (s, i))).collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    hits.into_iter().take(limit).map(|(_, i)| i).collect()
}

/// Whether `query` names no existing bookmark (so alt-enter may create it).
pub fn can_create(query: &str, entries: &[BookmarkEntry]) -> bool {
    let q = query.trim();
    !q.is_empty() && !entries.iter().any(|e| e.name == q)
}

/// All bookmarks of the repo at `root`, sorted for display.
pub fn list(root: &Path) -> Result<Vec<BookmarkEntry>, OpError> {
    let repo = Repo::open(root)?;
    let active = repo.active_bookmark()?;
    let mut out = Vec::new();
    for (name, h) in repo.bookmarks()? {
        let message = repo.change(&h).map(|c| c.message.lines().next().unwrap_or("").to_string()).unwrap_or_default();
        out.push(BookmarkEntry { active: active.as_deref() == Some(name.as_str()), name, short: h.short(), message });
    }
    sort_entries(&mut out);
    Ok(out)
}

/// Create bookmark `name` at HEAD.
pub fn create_at_head(root: &Path, name: &str) -> Result<String, OpError> {
    let repo = Repo::open(root)?;
    let name = name.trim();
    let head = repo.head()?.ok_or_else(|| OpError::Other("no commits yet".into()))?;
    repo.set_bookmark(name, &head)?;
    Ok(format!("Created bookmark {name}"))
}

/// Check out bookmark `name` (the working copy must be clean).
pub fn checkout(root: &Path, name: &str) -> Result<OpReport, OpError> {
    let repo = Repo::open(root)?;
    let before = repo.head()?;
    let h = repo.checkout(name)?;
    Ok(OpReport {
        note: format!("Checked out {name}"),
        conflicted: Vec::new(),
        changed: before != Some(h),
    })
}

/// Merge bookmark `name` into HEAD.
pub fn merge_into_head(root: &Path, name: &str) -> Result<OpReport, OpError> {
    let repo = Repo::open(root)?;
    let theirs = repo.bookmark(name)?.ok_or_else(|| OpError::Other(format!("no bookmark {name}")))?;
    let author = repo.default_author();
    let outcome = repo.merge(&theirs, &format!("Merge {name}"), &author)?;
    Ok(match outcome {
        MergeOutcome::UpToDate => OpReport { note: "Already up to date".into(), conflicted: Vec::new(), changed: false },
        MergeOutcome::FastForward(_) => {
            OpReport { note: "Fast-forwarded".into(), conflicted: Vec::new(), changed: true }
        }
        MergeOutcome::Merged { change, conflicts } => {
            let paths: Vec<PathBuf> = repo.conflicts(&change)?.into_iter().map(|(p, _)| repo.root().join(p)).collect();
            let n = conflicts.len().max(paths.len());
            let note = match n {
                0 => format!("Merged {name}"),
                1 => format!("Merged {name} \u{2014} 1 conflict"),
                n => format!("Merged {name} \u{2014} {n} conflicts"),
            };
            OpReport { note, conflicted: paths, changed: true }
        }
    })
}

// ---- next conflict ----

/// One file in the conflict walk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictFile {
    pub path: PathBuf,
    /// Block offsets when the file is open in a tab; `None` when it is not
    /// (it counts as a single stop at its start, to be opened).
    pub offsets: Option<Vec<usize>>,
}

/// The next (or previous) conflict stop as `(file index, offset)`, walking
/// blocks in file order then offset order, wrapping around. `from` is the
/// current `(file index, cursor offset)`; `None` starts at the first
/// (or last) stop. A stop at the cursor itself does not count.
pub fn next_stop(files: &[ConflictFile], from: Option<(usize, usize)>, forward: bool) -> Option<(usize, usize)> {
    let stops: Vec<(usize, usize)> = files
        .iter()
        .enumerate()
        .flat_map(|(i, f)| match &f.offsets {
            Some(o) => o.iter().map(|&off| (i, off)).collect::<Vec<_>>(),
            None => vec![(i, 0)],
        })
        .collect();
    if stops.is_empty() {
        return None;
    }
    let pick = match from {
        None if forward => stops.first(),
        None => stops.last(),
        Some(cur) if forward => stops.iter().find(|s| **s > cur).or(stops.first()),
        Some(cur) => stops.iter().rev().find(|s| **s < cur).or(stops.last()),
    };
    pick.copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, active: bool) -> BookmarkEntry {
        BookmarkEntry { name: name.into(), short: "abcd1234".into(), message: "msg".into(), active }
    }

    #[test]
    fn sort_puts_active_first() {
        let mut v = vec![e("zeta", false), e("alpha", false), e("main", true)];
        sort_entries(&mut v);
        let names: Vec<_> = v.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["main", "alpha", "zeta"]);
        assert!(v[0].label().starts_with('\u{25cf}'));
        assert!(!v[1].label().starts_with('\u{25cf}'));
        assert!(v[0].label().contains("abcd1234") && v[0].label().contains("msg"));
    }

    #[test]
    fn filtering() {
        let v = vec![e("main", true), e("feature/login", false), e("fix-login", false)];
        assert_eq!(filter("", &v, 10), vec![0, 1, 2]);
        assert_eq!(filter("", &v, 2), vec![0, 1]);
        assert_eq!(filter("login", &v, 10).len(), 2);
        assert_eq!(filter("mn", &v, 10), vec![0]);
        assert!(filter("zzz", &v, 10).is_empty());
        assert!(can_create("new", &v));
        assert!(!can_create("main", &v));
        assert!(!can_create("  ", &v));
    }

    fn f(name: &str, offs: Option<&[usize]>) -> ConflictFile {
        ConflictFile { path: PathBuf::from(name), offsets: offs.map(|o| o.to_vec()) }
    }

    #[test]
    fn next_conflict_walks_blocks_then_files_and_wraps() {
        let files = vec![f("a", Some(&[10, 50])), f("b", Some(&[])), f("c", None), f("d", Some(&[5]))];
        assert_eq!(next_stop(&files, None, true), Some((0, 10)));
        assert_eq!(next_stop(&files, Some((0, 10)), true), Some((0, 50)));
        assert_eq!(next_stop(&files, Some((0, 20)), true), Some((0, 50)));
        assert_eq!(next_stop(&files, Some((0, 50)), true), Some((2, 0)));
        assert_eq!(next_stop(&files, Some((2, 0)), true), Some((3, 5)));
        assert_eq!(next_stop(&files, Some((3, 5)), true), Some((0, 10))); // wrap
        assert_eq!(next_stop(&files, Some((1, 0)), true), Some((2, 0))); // from a file with none
        assert_eq!(next_stop(&files, None, false), Some((3, 5)));
        assert_eq!(next_stop(&files, Some((3, 5)), false), Some((2, 0)));
        assert_eq!(next_stop(&files, Some((0, 10)), false), Some((3, 5))); // wrap back
        assert_eq!(next_stop(&files, Some((0, 30)), false), Some((0, 10)));
        assert_eq!(next_stop(&[f("x", Some(&[]))], None, true), None);
        assert_eq!(next_stop(&[], Some((0, 0)), false), None);
    }

    const BASE: &str = "function f() {\n  return 1;\n}\n\nfunction g() {\n  return 2;\n}\n";

    fn w(root: &Path, s: &str) {
        std::fs::write(root.join("a.ts"), s).unwrap();
    }

    /// main and topic diverged with a conflicting edit; HEAD on main.
    fn diverged() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let r = Repo::init(d.path()).unwrap();
        w(d.path(), BASE);
        let base = r.commit("base", "t").unwrap();
        r.set_bookmark("main", &base).unwrap();
        r.set_bookmark("topic", &base).unwrap();
        r.checkout("topic").unwrap();
        w(d.path(), &BASE.replace("1;", "11;").replace("2;", "20;"));
        r.commit("theirs edit", "t").unwrap();
        r.checkout("main").unwrap();
        w(d.path(), &BASE.replace("1;", "10;"));
        r.commit("ours edit", "t").unwrap();
        d
    }

    #[test]
    fn list_checkout_merge_with_conflict() {
        let d = diverged();
        let root = d.path();
        let l = list(root).unwrap();
        assert_eq!(l.iter().map(|b| (b.name.as_str(), b.active)).collect::<Vec<_>>(), [("main", true), ("topic", false)]);
        assert_eq!(l[1].message, "theirs edit");

        assert_eq!(create_at_head(root, "side").unwrap(), "Created bookmark side");
        assert_eq!(list(root).unwrap().len(), 3);

        // Uncommitted saved change: checkout and merge refuse.
        w(root, "function f() {\n  return 99;\n}\n");
        assert_eq!(checkout(root, "topic"), Err(OpError::Dirty(DIRTY_MESSAGE.to_string())));
        assert!(matches!(merge_into_head(root, "topic"), Err(OpError::Dirty(_))));
        w(root, &BASE.replace("1;", "10;"));

        let r = merge_into_head(root, "topic").unwrap();
        assert_eq!(r.note, "Merged topic \u{2014} 1 conflict");
        assert!(r.changed);
        assert_eq!(r.conflicted.len(), 1);
        assert!(r.conflicted[0].ends_with("a.ts"));
        let disk = std::fs::read_to_string(&r.conflicted[0]).unwrap();
        assert!(disk.contains("<<<<<<<") && disk.contains(">>>>>>>"));
        assert_eq!(crate::conflicts::conflict_blocks(&disk).len(), 1);
    }

    #[test]
    fn checkout_and_merge_trivial_cases() {
        let d = tempfile::tempdir().unwrap();
        let r = Repo::init(d.path()).unwrap();
        w(d.path(), BASE);
        let base = r.commit("base", "t").unwrap();
        r.set_bookmark("main", &base).unwrap();
        r.set_active_bookmark(Some("main")).unwrap();
        r.set_bookmark("ahead", &base).unwrap();
        r.checkout("ahead").unwrap();
        w(d.path(), &BASE.replace("1;", "10;"));
        r.commit("more", "t").unwrap();
        let rep = checkout(d.path(), "main").unwrap();
        assert_eq!(rep.note, "Checked out main");
        assert!(rep.changed);
        assert!(!std::fs::read_to_string(d.path().join("a.ts")).unwrap().contains("10;"));
        let rep = merge_into_head(d.path(), "ahead").unwrap();
        assert_eq!(rep.note, "Fast-forwarded");
        assert!(std::fs::read_to_string(d.path().join("a.ts")).unwrap().contains("10;"));
        let rep = merge_into_head(d.path(), "ahead").unwrap();
        assert_eq!(rep.note, "Already up to date");
        assert!(!rep.changed);
        assert!(matches!(merge_into_head(d.path(), "nope"), Err(OpError::Other(_))));
    }
}
