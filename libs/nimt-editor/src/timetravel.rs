//! Time travel: a file as of an earlier change (read-only), stepping through
//! one statement's history, and restoring that statement into the live file.

use nimt_diff::anchor::NodeId;
use nimt_store::{FileAnchors, Hash, HistoryOptions, Repo};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// Open the file as of `change` in a read-only tab. `anchor`: the statement
/// that was clicked (highlighted, restorable, stepped through).
pub struct OpenRevision {
    pub change: Hash,
    pub anchor: Option<NodeId>,
}

/// Put `text` (the statement `id` at an old change) back into the live file.
pub struct RestoreRequest {
    pub live: PathBuf,
    pub id: NodeId,
    pub text: String,
    /// Byte offset of the statement in the old file (for "insert at the
    /// original position").
    pub old_offset: usize,
    /// Insert when the statement no longer exists instead of failing.
    pub insert: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub change: Hash,
    pub author: String,
    pub timestamp: i64,
    pub message: String,
    pub text: String,
    /// Span of the clicked statement in `text` (`None`: it does not exist
    /// at this change).
    pub span: Option<(usize, usize)>,
}

/// Everything a revision tab needs.
pub struct Travel {
    pub live: PathBuf,
    pub rel: String,
    pub anchor: Option<NodeId>,
    /// Changes of the statement, newest first.
    pub entries: Vec<Hash>,
    pub idx: usize,
    pub rev: Revision,
}

fn open_repo(file: &Path) -> Result<(Repo, String), String> {
    let dir = match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let repo = Repo::open(&dir).map_err(|e| e.to_string())?;
    let rel = repo.rel_path(file).map_err(|e| e.to_string())?;
    Ok((repo, rel))
}

/// Load `change`'s version of `rel` with the statement `anchor` located.
pub fn load_revision(repo: &Repo, rel: &str, change: Hash, anchor: Option<NodeId>) -> Result<Revision, String> {
    let c = repo.change(&change).map_err(|e| e.to_string())?;
    let bytes = repo
        .read_file(Some(change), rel)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("{rel} does not exist at {}", change.short()))?;
    let text = String::from_utf8(bytes).map_err(|_| "not valid UTF-8".to_string())?;
    let span = anchor.and_then(|id| {
        let fa = repo.anchors(&change, rel).ok()?;
        let a = fa.anchors.iter().find(|a| a.id == id)?;
        Some((a.span.0 as usize, a.span.1 as usize))
    });
    Ok(Revision { change, author: c.author, timestamp: c.timestamp, message: c.message, text, span })
}

/// Open `change` of the live file `live`.
pub fn open(live: &Path, change: Hash, anchor: Option<NodeId>) -> Result<Travel, String> {
    let (repo, rel) = open_repo(live)?;
    let entries = match (anchor, repo.head().map_err(|e| e.to_string())?) {
        (Some(id), Some(head)) => repo
            .history(&head, id, HistoryOptions::default())
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|e| e.change)
            .collect(),
        _ => Vec::new(),
    };
    let idx = entries.iter().position(|h| *h == change).unwrap_or(0);
    let entries = if entries.is_empty() { vec![change] } else { entries };
    let rev = load_revision(&repo, &rel, change, anchor)?;
    Ok(Travel { live: live.to_path_buf(), rel, anchor, entries, idx, rev })
}

impl Travel {
    /// Move `delta` entries (positive: older). False at either end.
    pub fn step(&mut self, delta: isize) -> Result<bool, String> {
        let next = self.idx as isize + delta;
        if next < 0 || next as usize >= self.entries.len() {
            return Ok(false);
        }
        let (repo, rel) = open_repo(&self.live)?;
        self.rev = load_revision(&repo, &rel, self.entries[next as usize], self.anchor)?;
        self.idx = next as usize;
        Ok(true)
    }
}

/// The edit that puts `old_text` in place of the anchor `id` of the live
/// file (`working` = its anchors for `text`, ids carried from HEAD).
pub fn restore_edit(working: &FileAnchors, text: &str, id: NodeId, old_text: &str) -> Option<(Range<usize>, String)> {
    let a = working.anchors.iter().find(|a| a.id == id)?;
    let (s, e) = (a.span.0 as usize, a.span.1 as usize);
    (e <= text.len() && text.is_char_boundary(s) && text.is_char_boundary(e)).then(|| (s..e, old_text.to_string()))
}

/// The edit that inserts `old_text` as its own line(s) at the line boundary
/// nearest `offset` of the live file.
pub fn insert_edit(text: &str, offset: usize, old_text: &str) -> (Range<usize>, String) {
    let mut at = offset.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let line_start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[at..].find('\n').map_or(text.len(), |i| at + i + 1);
    let pos = if at - line_start <= line_end - at { line_start } else { line_end };
    let mut ins = old_text.to_string();
    if pos == text.len() && !text.is_empty() && !text.ends_with('\n') {
        ins.insert(0, '\n');
    } else {
        ins.push('\n');
    }
    (pos..pos, ins)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blame;
    use crate::buffer::Buffer;
    use nimt_store::working_anchors_from;
    use std::fs;

    /// A repo with `f` committed three times; returns (dir, file, changes).
    fn repo3() -> (tempfile::TempDir, PathBuf, Vec<Hash>) {
        let d = tempfile::tempdir().unwrap();
        let repo = Repo::init(d.path()).unwrap();
        let file = d.path().join("a.ts");
        let mut hs = Vec::new();
        for (i, (body, author)) in [("1", "ann"), ("2", "bob"), ("3", "cat lee")].iter().enumerate() {
            fs::write(&file, format!("function f() {{\n  return {body};\n}}\nfunction g() {{\n  return 0;\n}}\n")).unwrap();
            hs.push(repo.commit(&format!("c{i}"), author).unwrap());
        }
        (d, file, hs)
    }

    #[test]
    fn restore_replaces_anchor_by_id() {
        let (_d, file, hs) = repo3();
        let (repo, rel) = open_repo(&file).unwrap();
        // The `return` statement's id and its text at the first change.
        let head_fa = repo.head_anchors(&rel).unwrap().unwrap();
        let ret = head_fa.0.anchors.iter().find(|a| a.kind == "return_statement" && a.span.0 < 40).unwrap();
        let id = ret.id;
        let old = load_revision(&repo, &rel, hs[0], Some(id)).unwrap();
        let (s, e) = old.span.expect("exists at c0");
        let old_text = &old.text[s..e];
        assert_eq!(old_text, "return 1;");

        // Live buffer: unsaved edits shift everything and change the body.
        let live = "// header\nfunction f() {\n  log();\n  return 99;\n}\nfunction g() {\n  return 0;\n}\n";
        let (fa, committed) = working_anchors_from(&rel, live.as_bytes(), Some(&head_fa)).unwrap();
        assert!(committed.contains(&id));
        let (range, new) = restore_edit(&fa, live, id, old_text).unwrap();
        assert_eq!(&live[range.clone()], "return 99;");
        let mut b = Buffer::from_text(live);
        b.replace(range, &new);
        assert_eq!(b.text(), "// header\nfunction f() {\n  log();\n  return 1;\n}\nfunction g() {\n  return 0;\n}\n");
        assert!(b.undo().is_some(), "one undo record");
        assert_eq!(b.text(), live);
        assert!(!b.is_read_only());

        // A statement that no longer exists is not found.
        let gone = "function f() {\n  log();\n}\nfunction g() {\n  return 0;\n}\n";
        let (fa2, _) = working_anchors_from(&rel, gone.as_bytes(), Some(&head_fa)).unwrap();
        assert!(restore_edit(&fa2, gone, id, old_text).is_none());
        let (r, ins) = insert_edit(gone, old.text[..s].len(), "return 1;");
        assert!(r.is_empty());
        assert_eq!(ins, "return 1;\n");
        assert!(gone.is_char_boundary(r.start));
    }

    #[test]
    fn steps_through_history() {
        let (_d, file, hs) = repo3();
        let (repo, rel) = open_repo(&file).unwrap();
        let head_fa = repo.head_anchors(&rel).unwrap().unwrap();
        let id = head_fa.0.anchors.iter().find(|a| a.kind == "return_statement").unwrap().id;
        let mut t = open(&file, hs[2], Some(id)).unwrap();
        assert_eq!(t.entries, vec![hs[2], hs[1], hs[0]]);
        assert_eq!(t.idx, 0);
        assert!(t.rev.text.contains("return 3;"));
        assert!(!t.step(-1).unwrap(), "already newest");
        assert!(t.step(1).unwrap());
        assert_eq!(t.rev.change, hs[1]);
        assert!(t.rev.text.contains("return 2;") && t.rev.author == "bob");
        assert!(t.step(1).unwrap());
        assert!(!t.step(1).unwrap(), "already oldest");
        assert!(t.rev.text.contains("return 1;"));
    }

    #[test]
    fn insert_snaps_to_line_boundaries() {
        assert_eq!(insert_edit("a\nb\nc", 3, "X"), (2..2, "X\n".to_string()));
        assert_eq!(insert_edit("a\nb\nc", 100, "X"), (5..5, "\nX".to_string()));
        assert_eq!(insert_edit("", 0, "X"), (0..0, "X\n".to_string()));
    }

    #[test]
    fn blame_cells_map_lines_and_mark_uncommitted() {
        let (_d, file, hs) = repo3();
        let data = blame::compute(&file, None).unwrap().unwrap();
        assert_eq!(data.head, hs[2]);
        let (repo, rel) = open_repo(&file).unwrap();
        let head = repo.head_anchors(&rel).unwrap().unwrap();
        let now = data.changes[&hs[2]].timestamp + 3 * 86_400;

        // Working copy = HEAD plus an edited g body and a new line in f.
        let text = "function f() {\n  new();\n  return 3;\n}\nfunction g() {\n  return 5;\n}\n";
        let (fa, committed) = working_anchors_from(&rel, text.as_bytes(), Some(&head)).unwrap();
        let cells = blame::line_cells(&data, &fa, &committed, text, now);
        assert_eq!(cells.len(), 7.min(fa.lines.len()));
        let label = |i: usize| cells[i].as_ref().map(|c| c.label.clone());
        assert_eq!(label(1).as_deref(), Some("uncommitted"), "new statement");
        assert_eq!(label(2).as_deref(), Some("cat 3d"), "return 3 was last touched by c2");
        assert_eq!(cells[2].as_ref().unwrap().change, Some(hs[2]));
        assert_eq!(label(5).as_deref(), Some("uncommitted"), "edited statement");
        // g's header is unchanged: blamed on the commit that created it.
        assert_eq!(cells[4].as_ref().unwrap().change, Some(hs[0]));

        // Same HEAD: nothing to recompute.
        assert!(blame::compute(&file, Some(data.head)).unwrap().is_none());
    }
}
