//! History of the anchor under the cursor, from the repo's stored edits.

use nimt_diff::anchor::{Edit, NodeId};
use nimt_store::{working_anchors_from, FileAnchors, HistoryOptions, Intent, Locate, Repo};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRow {
    pub change: String,
    pub author: String,
    pub message: String,
    /// One line per edit ("~ return_statement", "R f → g", …).
    pub details: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryState {
    /// Not in a repo, or the file is not structural.
    Unavailable(String),
    /// The cursor is outside every anchor.
    NoAnchor,
    /// The anchor is new in the working copy.
    Uncommitted { label: String },
    Anchor { label: String, rows: Vec<HistoryRow> },
}

/// Per-file source for the History panel. Holds the working copy's anchors
/// (HEAD ids carried over) for the last text passed to `set_text`.
pub struct HistorySource {
    repo: Repo,
    rel: String,
    anchors: Option<(FileAnchors, HashSet<NodeId>)>,
    /// HEAD's anchors and bytes of the file (outer `None`: not loaded yet).
    head: Option<Option<(FileAnchors, Vec<u8>)>>,
    error: Option<String>,
    cache: HashMap<(NodeId, bool), Vec<HistoryRow>>,
}

impl HistorySource {
    /// `None` when `file` is not inside a nimt repo.
    pub fn open(file: &Path) -> Option<HistorySource> {
        let dir = match file.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => std::path::PathBuf::from("."),
        };
        let repo = Repo::open(&dir).ok()?;
        let rel = repo.rel_path(file).ok()?;
        Some(HistorySource { repo, rel, anchors: None, head: None, error: None, cache: HashMap::new() })
    }

    /// Re-anchor after the buffer changed.
    pub fn set_text(&mut self, text: &str) {
        if self.head.is_none() {
            match self.repo.head_anchors(&self.rel) {
                Ok(h) => self.head = Some(h),
                Err(e) => {
                    self.anchors = None;
                    self.error = Some(e.to_string());
                    return;
                }
            }
        }
        let head = self.head.as_ref().and_then(|h| h.as_ref());
        match working_anchors_from(&self.rel, text.as_bytes(), head) {
            Ok(a) => {
                self.anchors = Some(a);
                self.error = None;
            }
            Err(e) => {
                self.anchors = None;
                self.error = Some(e.to_string());
            }
        }
    }

    /// Forget cached HEAD state and history (HEAD may have moved, e.g. after
    /// a commit). Call `set_text` again afterwards.
    pub fn invalidate(&mut self) {
        self.cache.clear();
        self.head = None;
    }

    /// Record an editor intent for the anchor of `kind` starting at
    /// `offset` in `text` (the text before the command). Returns false when
    /// it has no id at HEAD (new anchor) or cannot be found.
    pub fn record_intent(&mut self, text: &str, offset: usize, kind: &str, locate: Locate) -> bool {
        self.set_text(text);
        let Some((fa, committed)) = &self.anchors else { return false };
        let Some(a) = fa.anchors.iter().find(|a| a.span.0 as usize == offset && a.kind == kind) else { return false };
        if !committed.contains(&a.id) {
            return false;
        }
        let intent = Intent { path: self.rel.clone(), id: a.id, kind: kind.to_string(), locate };
        match self.repo.record_intent(intent) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("nimt-editor: could not record intent: {e}");
                false
            }
        }
    }

    /// History of the innermost anchor at byte `offset`.
    pub fn at(&mut self, offset: usize, opts: HistoryOptions) -> HistoryState {
        let Some((fa, committed)) = &self.anchors else {
            return HistoryState::Unavailable(self.error.clone().unwrap_or_else(|| "no history".into()));
        };
        let Some(i) = fa.at_offset(offset) else { return HistoryState::NoAnchor };
        let label = label(fa, i);
        let id = fa.anchors[i].id;
        if !committed.contains(&id) {
            return HistoryState::Uncommitted { label };
        }
        let key = (id, opts.ignore_format);
        if !self.cache.contains_key(&key) {
            match self.rows(fa, id, opts) {
                Ok(rows) => {
                    self.cache.insert(key, rows);
                }
                Err(e) => return HistoryState::Unavailable(e.to_string()),
            }
        }
        HistoryState::Anchor { label, rows: self.cache[&key].clone() }
    }

    fn rows(&self, fa: &FileAnchors, id: NodeId, opts: HistoryOptions) -> nimt_store::Result<Vec<HistoryRow>> {
        let Some(head) = self.repo.head()? else { return Ok(Vec::new()) };
        let labels: HashMap<NodeId, String> =
            (0..fa.anchors.len()).map(|i| (fa.anchors[i].id, label(fa, i))).collect();
        let name = |id: &NodeId| labels.get(id).cloned().unwrap_or_else(|| "statement".into());
        let mut rows = Vec::new();
        for en in self.repo.history(&head, id, opts)? {
            let c = self.repo.change(&en.change)?;
            let mut details: Vec<String> = en.edits.iter().map(|(_, e)| describe(e, &name)).collect();
            if details.is_empty() {
                details.push(format!("+ {}", name(&id)));
            }
            rows.push(HistoryRow {
                change: en.change.short(),
                author: c.author,
                message: c.message.lines().next().unwrap_or("").to_string(),
                details,
            });
        }
        Ok(rows)
    }
}

fn label(fa: &FileAnchors, i: usize) -> String {
    let a = &fa.anchors[i];
    match &a.name {
        Some(n) => format!("{} {n}", a.kind),
        None => a.kind.clone(),
    }
}

/// One-line summary of an edit.
pub fn describe(e: &Edit, name: &dyn Fn(&NodeId) -> String) -> String {
    match e {
        Edit::Insert { id, .. } => format!("+ {}", name(id)),
        Edit::Delete { id } => format!("- {}", name(id)),
        Edit::Update { id, trivia_only: true, .. } => format!("~ {} (format)", name(id)),
        Edit::Update { id, .. } => format!("~ {}", name(id)),
        Edit::Rename { old, new, .. } => format!("R {old} → {new}"),
        Edit::Move { id, new_path: Some(p), .. } => format!("> {} moved to {p}", name(id)),
        Edit::Move { id, .. } => format!("> {} moved", name(id)),
        Edit::Opaque { id, .. } => format!("? {}", name(id)),
    }
}
