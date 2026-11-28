//! History of the anchor under the cursor, from the repo's stored edits.

use nimt_diff::anchor::{Edit, NodeId};
use nimt_core::anchor::{line_owners, AnchorTree};
use nimt_core::format::AstFile;
use nimt_store::identity::{carry_change, IdAlloc};
use nimt_store::{working_anchors_from, AnchorInfo, FileAnchors, HistoryOptions, Intent, Locate, Repo};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRow {
    pub change: String,
    pub hash: nimt_store::Hash,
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
    Anchor { label: String, id: NodeId, rows: Vec<HistoryRow> },
}

pub type AnchorResult = Result<(FileAnchors, HashSet<NodeId>), String>;

/// Everything needed to anchor a text without touching the source: plain
/// data, safe to move to a background thread.
pub struct AnchorJob {
    rel: String,
    head: Option<Arc<(FileAnchors, Vec<u8>)>>,
}

impl AnchorJob {
    pub fn run(&self, text: &str) -> AnchorResult {
        working_anchors_from(&self.rel, text.as_bytes(), self.head.as_deref()).map_err(|e| e.to_string())
    }

    /// `run` for text already parsed (`ast`, `tree = anchor_tree(ast)`):
    /// the same result without parsing again.
    pub fn run_parsed(&self, text: &str, ast: &AstFile, tree: AnchorTree) -> AnchorResult {
        working_anchors_parsed(&self.rel, text.as_bytes(), ast, tree, self.head.as_deref()).map_err(|e| e.to_string())
    }
}

/// `nimt_store::working_anchors_from` over a parse the caller already has
/// (same ids, same `committed` set).
pub fn working_anchors_parsed(
    rel: &str,
    bytes: &[u8],
    ast: &AstFile,
    tree: AnchorTree,
    head: Option<&(FileAnchors, Vec<u8>)>,
) -> nimt_store::Result<(FileAnchors, HashSet<NodeId>)> {
    if !ast.lossless {
        return Err(nimt_store::Error::NotStructural(rel.to_string()));
    }
    let mut alloc = IdAlloc::new([0xee; 16]);
    let (ids, committed) = match head {
        Some((fa, head_bytes)) => {
            let old_ids: Vec<NodeId> = fa.anchors.iter().map(|a| a.id).collect();
            let committed: HashSet<NodeId> = old_ids.iter().copied().collect();
            let ids = if head_bytes.as_slice() == bytes {
                old_ids
            } else {
                carry_change(&[(Some((&fa.tree, old_ids.as_slice())), Some(&tree))], &mut alloc)
                    .pop()
                    .unwrap_or_default()
            };
            (ids, committed)
        }
        None => ((0..tree.len()).map(|_| alloc.alloc()).collect(), HashSet::new()),
    };
    let spec = nimt_core::spec::by_id(ast.language);
    let anchors = tree
        .anchors
        .iter()
        .zip(ids)
        .map(|(a, id)| AnchorInfo {
            id,
            kind: a.kind.clone(),
            name: a.name.clone(),
            parent: a.parent,
            span: a.span,
            borrowed_name: a.name.is_some() && spec.is_some_and(|sp| sp.names_via_child(&a.kind)),
        })
        .collect();
    let lines = line_owners(ast, &tree);
    Ok((FileAnchors { anchors, lines, tree }, committed))
}

/// Per-file source for the History panel. Holds the working copy's anchors
/// (HEAD ids carried over) for the last text passed to `set_text`.
/// HEAD's anchors and bytes of the file, shared with background jobs.
type HeadAnchors = Arc<(FileAnchors, Vec<u8>)>;

pub struct HistorySource {
    repo: Repo,
    rel: String,
    anchors: Option<(FileAnchors, HashSet<NodeId>)>,
    /// The text `anchors` was computed for.
    anchored_text: Option<Arc<str>>,
    /// HEAD's anchors and bytes of the file (outer `None`: not loaded yet).
    head: Option<Option<HeadAnchors>>,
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
        Some(HistorySource { repo, rel, anchors: None, anchored_text: None, head: None, error: None, cache: HashMap::new() })
    }

    /// The working copy's anchors as of the last `set_text`/`set_result`.
    pub fn working(&self) -> Option<&(FileAnchors, HashSet<NodeId>)> {
        self.anchors.as_ref()
    }

    /// The text the working anchors belong to (use it, not the live buffer,
    /// when mapping anchors to lines).
    pub fn working_text(&self) -> Option<Arc<str>> {
        self.anchors.as_ref().and(self.anchored_text.clone())
    }

    /// Re-anchor after the buffer changed.
    pub fn set_text(&mut self, text: &str) {
        if self.head.is_none() {
            match self.repo.head_anchors(&self.rel) {
                Ok(h) => self.head = Some(h.map(Arc::new)),
                Err(e) => {
                    self.anchors = None;
                    self.error = Some(e.to_string());
                    return;
                }
            }
        }
        let head = self.head.as_ref().and_then(|h| h.as_deref());
        match working_anchors_from(&self.rel, text.as_bytes(), head) {
            Ok(a) => {
                self.anchors = Some(a);
                self.anchored_text = Some(Arc::from(text));
                self.error = None;
            }
            Err(e) => {
                self.anchors = None;
                self.error = Some(e.to_string());
            }
        }
    }

    /// Work to re-anchor `text` off the main thread: loads HEAD's anchors
    /// first if needed (once; reused until `invalidate`). Apply the result of
    /// `AnchorJob::run` with `set_result`. `Err`: HEAD could not be read (the
    /// source is left in its error state).
    pub fn job(&mut self) -> Result<AnchorJob, String> {
        if self.head.is_none() {
            match self.repo.head_anchors(&self.rel) {
                Ok(h) => self.head = Some(h.map(Arc::new)),
                Err(e) => {
                    self.anchors = None;
                    self.error = Some(e.to_string());
                    return Err(e.to_string());
                }
            }
        }
        Ok(AnchorJob { rel: self.rel.clone(), head: self.head.clone().flatten() })
    }

    /// Install the anchors computed by an `AnchorJob`.
    pub fn set_result(&mut self, res: AnchorResult, text: Arc<str>) {
        match res {
            Ok(a) => {
                self.anchors = Some(a);
                self.anchored_text = Some(text);
                self.error = None;
            }
            Err(e) => {
                self.anchors = None;
                self.error = Some(e);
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
        HistoryState::Anchor { label, id, rows: self.cache[&key].clone() }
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
                hash: en.change,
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
