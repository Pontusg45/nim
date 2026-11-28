//! History tools backed by a nimt repository: `history`, `blame`, `changes`.
//!
//! Outside a nimt repo they return an error telling the agent to use git.

use std::collections::HashMap;

use nimt_diff::anchor::NodeId;
use nimt_store::fmt::{label_of, write_edit, write_file_diff};
use nimt_store::history::HistoryOptions;
use nimt_store::{Hash, Repo};
use serde::Serialize;

use crate::tools::{Lines, Root};

type Res<T> = Result<T, String>;

const NOT_REPO: &str = "not inside a nimt repository: use git (git log -L, git blame, git diff) instead";

fn open(root: &Root) -> Res<(Repo, Hash)> {
    let repo = Repo::open(root.dir()).map_err(|_| NOT_REPO.to_string())?;
    let head = repo.head().map_err(|e| e.to_string())?.ok_or("nimt repository has no commits yet: use git instead")?;
    Ok((repo, head))
}

fn rel(repo: &Repo, root: &Root, path: &str) -> Res<String> {
    let (abs, _) = root.resolve(path)?;
    repo.rel_path(&abs).map_err(|e| e.to_string())
}

/// `YYYY-MM-DD` (UTC) of a unix timestamp.
pub fn date(ts: i64) -> String {
    let z = ts.div_euclid(86400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// One edit line without the trailing `#xxxxxxxx` anchor tag.
fn edit_line(buf: Vec<u8>) -> String {
    let s = String::from_utf8_lossy(&buf);
    let s = s.trim();
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(" #") {
        let tag = &rest[i + 2..];
        let n = tag.chars().take_while(|c| c.is_ascii_hexdigit()).count();
        if n == 8 {
            out.push_str(&rest[..i]);
            rest = &rest[i + 10..];
        } else {
            out.push_str(&rest[..i + 2]);
            rest = &rest[i + 2..];
        }
    }
    out.push_str(rest);
    out
}

#[derive(Debug, Serialize)]
pub struct HistoryEntryOut {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub message: String,
    pub edits: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct HistoryResult {
    pub path: String,
    pub name: String,
    pub entries: Vec<HistoryEntryOut>,
    pub truncated: bool,
}

pub fn history(root: &Root, path: &str, name: &str, max_entries: usize) -> Res<HistoryResult> {
    let (repo, head) = open(root)?;
    let rel = rel(&repo, root, path)?;
    let fa = repo.anchors(&head, &rel).map_err(|e| format!("{path}: {e} (is it committed?)"))?;
    let target = fa.resolve(name).map_err(|e| e.to_string())?;
    let entries = repo.history(&head, fa.anchors[target].id, HistoryOptions::default()).map_err(|e| e.to_string())?;
    let mut labels: HashMap<NodeId, (String, Option<String>)> =
        fa.anchors.iter().map(|a| (a.id, (a.kind.clone(), a.name.clone()))).collect();
    let mut out = Vec::new();
    let truncated = entries.len() > max_entries;
    for en in entries.iter().take(max_entries) {
        let c = repo.change(&en.change).map_err(|e| e.to_string())?;
        // Deleted or renamed-away anchors: label them from the versions around the change.
        for (p, e) in &en.edits {
            if labels.contains_key(&e.id()) {
                continue;
            }
            for at in c.parents.first().copied().into_iter().chain([en.change]) {
                if let Ok(old) = repo.anchors(&at, p) {
                    for a in old.anchors {
                        labels.entry(a.id).or_insert((a.kind, a.name));
                    }
                }
            }
        }
        let label = |id: NodeId| label_of(labels.get(&id).map(|(k, n)| (k.as_str(), n.as_deref())));
        let kind = |id: NodeId| labels.get(&id).map(|(k, _)| k.clone());
        let mut edits = Vec::new();
        if en.edits.is_empty() {
            edits.push(format!("+ {} (initial)", label(fa.anchors[target].id)));
        }
        for (_, e) in &en.edits {
            let mut buf = Vec::new();
            write_edit(&mut buf, e, &label, &kind).map_err(|e| e.to_string())?;
            edits.push(edit_line(buf));
        }
        out.push(HistoryEntryOut {
            hash: en.change.short(),
            author: c.author,
            date: date(c.timestamp),
            message: c.message.lines().next().unwrap_or("").to_string(),
            edits,
        });
    }
    Ok(HistoryResult { path: rel, name: name.to_string(), entries: out, truncated })
}

#[derive(Debug, Serialize)]
pub struct BlameOut {
    pub line: usize,
    /// Short hash of the change that last touched the line (None: not in any declaration).
    pub change: Option<String>,
    pub author: Option<String>,
    pub date: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct BlameResult {
    pub path: String,
    /// Blame is of the committed (HEAD) version; line numbers refer to it.
    pub rev: String,
    pub lines: Vec<BlameOut>,
}

pub fn blame(root: &Root, path: &str, name: Option<&str>, range: Option<(usize, usize)>) -> Res<BlameResult> {
    let (repo, head) = open(root)?;
    let rel = rel(&repo, root, path)?;
    let blame = repo.blame(&head, &rel, HistoryOptions::default()).map_err(|e| format!("{path}: {e} (is it committed?)"))?;
    let (first, last) = match (name, range) {
        (Some(n), _) => {
            let fa = repo.anchors(&head, &rel).map_err(|e| e.to_string())?;
            let a = &fa.anchors[fa.resolve(n).map_err(|e| e.to_string())?];
            let bytes = repo.read_view(Some(head), &rel).map_err(|e| e.to_string())?.unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            let lines = Lines::new(&text);
            (lines.line(a.span.0 as usize), lines.line((a.span.1 as usize).saturating_sub(1).max(a.span.0 as usize)))
        }
        (None, Some((s, e))) if s >= 1 && e >= s => {
            if e > blame.len() {
                return Err(format!("{rel}: lines {s}-{e} are outside the file (it has {} lines at HEAD)", blame.len()));
            }
            (s, e)
        }
        (None, Some(_)) => return Err("start_line/end_line must satisfy 1 <= start_line <= end_line".into()),
        (None, None) => (1, blame.len()),
    };
    let mut cache: HashMap<Hash, (String, String)> = HashMap::new();
    let mut lines = Vec::new();
    for (i, b) in blame.iter().enumerate() {
        let n = i + 1;
        if n < first || n > last {
            continue;
        }
        let Some(h) = b.change else {
            lines.push(BlameOut { line: n, change: None, author: None, date: None });
            continue;
        };
        if let std::collections::hash_map::Entry::Vacant(v) = cache.entry(h) {
            let c = repo.change(&h).map_err(|e| e.to_string())?;
            v.insert((c.author, date(c.timestamp)));
        }
        let (a, d) = &cache[&h];
        lines.push(BlameOut { line: n, change: Some(h.short()), author: Some(a.clone()), date: Some(d.clone()) });
    }
    Ok(BlameResult { path: rel, rev: head.short(), lines })
}

#[derive(Debug, Serialize)]
pub struct ChangedFile {
    pub path: String,
    /// "added", "deleted" or "modified".
    pub status: String,
    /// False for text/binary changes with no structural edits.
    pub structural: bool,
    pub edits: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct ChangesResult {
    pub files: Vec<ChangedFile>,
}

/// Working copy vs HEAD, per file, as structural edits.
pub fn changes(root: &Root, path: Option<&str>) -> Res<ChangesResult> {
    let (repo, head) = open(root)?;
    let filters = match path {
        Some(p) => vec![rel(&repo, root, p)?],
        None => vec![],
    };
    let diffs = repo.diff_paths(&head, None, &filters).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    for fd in &diffs {
        let mut buf = Vec::new();
        write_file_diff(&mut buf, fd).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&buf).into_owned();
        let edits = text
            .lines()
            .skip(1)
            .map(|l| edit_line(l.as_bytes().to_vec()))
            .collect();
        files.push(ChangedFile {
            path: fd.path.clone(),
            status: format!("{:?}", fd.status).to_lowercase(),
            structural: fd.structural,
            edits,
        });
    }
    Ok(ChangesResult { files })
}

#[cfg(test)]
mod tests {
    use super::*;

    const V1: &str = "export function add(a: number, b: number): number {\n  return a + b;\n}\n\nexport function sub(a: number, b: number): number {\n  return a - b;\n}\n";

    fn setup() -> (tempfile::TempDir, Root) {
        let d = tempfile::tempdir().unwrap();
        let repo = Repo::init(d.path()).unwrap();
        std::fs::write(d.path().join("m.ts"), V1).unwrap();
        repo.commit("initial", "alice").unwrap();
        std::fs::write(d.path().join("m.ts"), V1.replace("a + b", "a + b + 1")).unwrap();
        repo.commit("fix add", "bob").unwrap();
        std::fs::write(d.path().join("m.ts"), V1.replace("a + b", "a + b + 1").replace("a - b", "a - b - 1")).unwrap();
        repo.commit("fix sub", "carol").unwrap();
        let root = Root::detect(Some(d.path())).unwrap();
        (d, root)
    }

    #[test]
    fn date_formats() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_700_000_000), "2023-11-14");
    }

    #[test]
    fn history_lists_changes_for_symbol() {
        let (_d, root) = setup();
        let r = history(&root, "m.ts", "add", 10).unwrap();
        let authors: Vec<&str> = r.entries.iter().map(|e| e.author.as_str()).collect();
        assert_eq!(authors, ["bob", "alice"]);
        assert_eq!(r.entries[0].message, "fix add");
        assert!(r.entries[0].edits.iter().any(|e| e.starts_with('~')), "{:?}", r.entries[0].edits);
        assert!(r.entries[0].edits.iter().all(|e| !e.contains(" #")));
        assert!(r.entries[1].edits[0].starts_with('+'));
        assert!(!r.truncated);
        let r = history(&root, "m.ts", "add", 1).unwrap();
        assert_eq!(r.entries.len(), 1);
        assert!(r.truncated);
    }

    #[test]
    fn blame_by_name_and_range() {
        let (_d, root) = setup();
        let r = blame(&root, "m.ts", Some("sub"), None).unwrap();
        assert_eq!(r.lines.first().unwrap().line, 5);
        assert_eq!(r.lines.last().unwrap().line, 7);
        // Blame is per statement: the edited `return` is carol's, the signature is alice's.
        let who: Vec<&str> = r.lines.iter().map(|l| l.author.as_deref().unwrap()).collect();
        assert_eq!(who, ["alice", "carol", "alice"]);
        let r = blame(&root, "m.ts", None, Some((1, 3))).unwrap();
        assert_eq!(r.lines.len(), 3);
        assert_eq!(r.lines[1].author.as_deref(), Some("bob"));
        let e = blame(&root, "m.ts", None, Some((1, 9999))).unwrap_err();
        assert!(e.contains("outside the file"), "{e}");
    }

    #[test]
    fn changes_summarises_working_copy() {
        let (d, root) = setup();
        assert!(changes(&root, None).unwrap().files.is_empty());
        let now = std::fs::read_to_string(d.path().join("m.ts")).unwrap().replace("a + b + 1", "a * b");
        std::fs::write(d.path().join("m.ts"), now).unwrap();
        let r = changes(&root, Some("m.ts")).unwrap();
        assert_eq!(r.files.len(), 1);
        assert_eq!((r.files[0].path.as_str(), r.files[0].status.as_str()), ("m.ts", "modified"));
        assert!(r.files[0].structural && !r.files[0].edits.is_empty());
    }

    #[test]
    fn outside_repo_points_to_git() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("m.ts"), V1).unwrap();
        let root = Root::exact(d.path()).unwrap();
        for e in [
            history(&root, "m.ts", "add", 5).unwrap_err(),
            blame(&root, "m.ts", None, None).unwrap_err(),
            changes(&root, None).unwrap_err(),
        ] {
            assert!(e.contains("use git"), "{e}");
        }
    }
}
