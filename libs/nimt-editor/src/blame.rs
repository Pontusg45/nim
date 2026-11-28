//! Inline blame: per working-copy line, who last changed its statement.
//! Everything here is plain data and pure functions (the repo reads run on
//! a background thread; labels are derived from the result).

use nimt_diff::anchor::NodeId;
use nimt_store::{FileAnchors, Hash, HistoryOptions, Repo};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeInfo {
    pub author: String,
    pub timestamp: i64,
    pub message: String,
}

/// Blame of one file at one HEAD: shared with the UI, cached per (path, HEAD).
pub struct BlameData {
    pub head: Hash,
    /// Anchor id -> (distance from HEAD, change that last touched it).
    pub touched: HashMap<NodeId, (usize, Hash)>,
    pub changes: HashMap<Hash, ChangeInfo>,
    pub head_anchors: FileAnchors,
    pub head_text: String,
    /// Hash of each HEAD anchor's own text (see `own_hashes`).
    pub head_own: HashMap<NodeId, u64>,
}

/// At most one blame compute in flight; requests that arrive meanwhile mark
/// it stale and rerun once when it finishes. Errors are logged once per HEAD.
#[derive(Debug, Default)]
pub struct BlameSched {
    inflight: bool,
    stale: bool,
    logged: Option<Option<Hash>>,
}

impl BlameSched {
    /// A compute is wanted: true when the caller should start one now.
    pub fn request(&mut self) -> bool {
        if self.inflight {
            self.stale = true;
            false
        } else {
            self.inflight = true;
            true
        }
    }

    /// The compute finished; `head_moved` when HEAD changed meanwhile.
    /// True when another one must start right away (it is already marked in flight).
    pub fn finish(&mut self, head_moved: bool) -> bool {
        let again = std::mem::take(&mut self.stale) || head_moved;
        self.inflight = again;
        again
    }

    /// True the first time an error is reported for `head`.
    pub fn should_log(&mut self, head: Option<Hash>) -> bool {
        let first = self.logged != Some(head);
        self.logged = Some(head);
        first
    }

    pub fn reset_log(&mut self) {
        self.logged = None;
    }
}

/// What the blame column shows for one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameCell {
    /// The change to open when clicked (`None`: uncommitted).
    pub change: Option<Hash>,
    pub anchor: Option<NodeId>,
    pub label: String,
}

/// Current HEAD of the repo around `file`, if any.
pub fn head_of(file: &Path) -> Option<Hash> {
    let dir = match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => std::path::PathBuf::from("."),
    };
    Repo::open(&dir).ok()?.head().ok()?
}

/// Blame of `file` at HEAD. `Ok(None)`: not in a repo, no commits, or the
/// file is not in HEAD. `skip_if`: HEAD hash the caller already has data
/// for (returns `Ok(None)` without work).
pub fn compute(file: &Path, skip_if: Option<Hash>) -> Result<Option<BlameData>, String> {
    let dir = match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => std::path::PathBuf::from("."),
    };
    let Ok(repo) = Repo::open(&dir) else { return Ok(None) };
    let Ok(rel) = repo.rel_path(file) else { return Ok(None) };
    let Some(head) = repo.head().map_err(|e| e.to_string())? else { return Ok(None) };
    if skip_if == Some(head) {
        return Ok(None);
    }
    let Some(bytes) = repo.read_file(Some(head), &rel).map_err(|e| e.to_string())? else { return Ok(None) };
    let head_text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    let head_anchors = repo.anchors(&head, &rel).map_err(|e| e.to_string())?;
    let touched = repo
        .last_touched(&head, head_anchors.anchors.iter().map(|a| a.id), HistoryOptions::default())
        .map_err(|e| e.to_string())?;
    let mut changes = HashMap::new();
    for (_, h) in touched.values() {
        if !changes.contains_key(h) {
            let c = repo.change(h).map_err(|e| e.to_string())?;
            changes.insert(*h, ChangeInfo { author: c.author, timestamp: c.timestamp, message: c.message });
        }
    }
    let head_own = own_hashes(&head_anchors, &head_text);
    let head_own = head_anchors.anchors.iter().zip(head_own).map(|(a, h)| (a.id, h)).collect();
    Ok(Some(BlameData { head, touched, changes, head_anchors, head_text, head_own }))
}

/// Hash of each anchor's own text: its span minus its child anchors.
fn own_hashes(fa: &FileAnchors, text: &str) -> Vec<u64> {
    let n = fa.anchors.len();
    let mut kids: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, a) in fa.anchors.iter().enumerate() {
        if let Some(p) = a.parent {
            kids[p].push(i);
        }
    }
    let bytes = text.as_bytes();
    (0..n)
        .map(|i| {
            let (s, e) = (fa.anchors[i].span.0 as usize, fa.anchors[i].span.1 as usize);
            let mut h = std::collections::hash_map::DefaultHasher::new();
            let mut pos = s;
            for &k in &kids[i] {
                let (ks, ke) = (fa.anchors[k].span.0 as usize, fa.anchors[k].span.1 as usize);
                bytes.get(pos..ks.max(pos)).hash(&mut h);
                pos = ke.max(pos);
            }
            bytes.get(pos.min(e)..e).hash(&mut h);
            h.finish()
        })
        .collect()
}

/// Per working-copy line: the blame cell, "uncommitted" for lines whose
/// statement is new or edited since HEAD, `None` for lines outside every
/// statement. `working`/`committed` are the working anchors (HEAD ids
/// carried over) of `text`.
pub fn line_cells(
    data: &BlameData,
    working: &FileAnchors,
    committed: &HashSet<NodeId>,
    text: &str,
    now: i64,
) -> Vec<Option<BlameCell>> {
    let head_by_id = &data.head_own;
    let own = own_hashes(working, text);
    working
        .lines
        .iter()
        .map(|owners| {
            if owners.is_empty() {
                return None;
            }
            let uncommitted = owners.iter().any(|&o| {
                let id = working.anchors[o].id;
                !committed.contains(&id) || head_by_id.get(&id) != Some(&own[o])
            });
            if uncommitted {
                return Some(BlameCell { change: None, anchor: None, label: "uncommitted".into() });
            }
            let (_, h, id) = owners
                .iter()
                .filter_map(|&o| {
                    let id = working.anchors[o].id;
                    data.touched.get(&id).map(|&(step, h)| (step, h, id))
                })
                .min_by_key(|x| x.0)?;
            let label = match data.changes.get(&h) {
                Some(c) => format!("{} {}", short_author(&c.author), relative_age(now, c.timestamp)),
                None => h.short(),
            };
            Some(BlameCell { change: Some(h), anchor: Some(id), label })
        })
        .collect()
}

/// First word of the author (before any `@`), at most 10 characters.
pub fn short_author(author: &str) -> String {
    let first = author.split_whitespace().next().unwrap_or(author);
    let first = first.split('@').next().unwrap_or(first);
    first.chars().take(10).collect()
}

/// "now", "5m", "3h", "2d", "3w", "4mo", "2y".
pub fn relative_age(now: i64, then: i64) -> String {
    let secs = (now - then).max(0);
    let days = secs / 86_400;
    match secs {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86_399 => format!("{}h", secs / 3600),
        _ if days < 7 => format!("{days}d"),
        _ if days < 30 => format!("{}w", days / 7),
        _ if days < 365 => format!("{}mo", days / 30),
        _ => format!("{}y", days / 365),
    }
}

/// `YYYY-MM-DD` (UTC) of a unix timestamp.
pub fn format_date(ts: i64) -> String {
    let z = ts.div_euclid(86_400) + 719_468;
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

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn age_formatting() {
        let n = 1_000_000_000;
        assert_eq!(relative_age(n, n), "now");
        assert_eq!(relative_age(n, n - 300), "5m");
        assert_eq!(relative_age(n, n - 7200), "2h");
        assert_eq!(relative_age(n, n - 3 * 86_400), "3d");
        assert_eq!(relative_age(n, n - 15 * 86_400), "2w");
        assert_eq!(relative_age(n, n - 100 * 86_400), "3mo");
        assert_eq!(relative_age(n, n - 800 * 86_400), "2y");
        assert_eq!(relative_age(n, n + 50), "now");
    }

    #[test]
    fn author_and_date() {
        assert_eq!(short_author("Ann Lee"), "Ann");
        assert_eq!(short_author("ann@example.com"), "ann");
        assert_eq!(short_author("averyveryverylongname"), "averyveryv");
        assert_eq!(format_date(0), "1970-01-01");
        assert_eq!(format_date(1_700_000_000), "2023-11-14");
    }

    #[test]
    fn sched_single_flight_and_stale_rerun() {
        let mut s = BlameSched::default();
        assert!(s.request());
        assert!(!s.request(), "second request while running only marks stale");
        assert!(!s.request());
        assert!(s.finish(false), "stale -> rerun once");
        assert!(!s.finish(false), "no new requests -> idle");
        assert!(s.request(), "idle again");
        assert!(s.finish(true), "HEAD moved during compute -> refresh");
    }

    #[test]
    fn sched_logs_once_per_head() {
        let mut s = BlameSched::default();
        let h = Some(Hash([1; 32]));
        assert!(s.should_log(h));
        assert!(!s.should_log(h));
        assert!(s.should_log(None));
    }
}
