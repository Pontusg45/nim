//! Blame and history from stored edits (spec §4.4).

use crate::error::{Error, Result};
use crate::hash::Hash;
use crate::identity::attach;
use crate::object::{EditsObject, Object};
use crate::repo::Repo;
use nimt_core::anchor::{anchor_tree, line_owners, AnchorTree};
use nimt_core::{parser, Language};
use nimt_diff::anchor::{Edit, NodeId};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, Default)]
pub struct HistoryOptions {
    /// Skip trivia-only (whitespace/comment) updates.
    pub ignore_format: bool,
}

/// One anchor of a file version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchorInfo {
    pub id: NodeId,
    pub kind: String,
    pub name: Option<String>,
    /// Index of the enclosing anchor in `FileAnchors::anchors`.
    pub parent: Option<usize>,
    /// Byte range in the file.
    pub span: (u32, u32),
}

/// Anchors of a file version with their NodeIds, and per-line owners.
#[derive(Debug, Clone)]
pub struct FileAnchors {
    /// Document (pre)order.
    pub anchors: Vec<AnchorInfo>,
    /// Per line: indices into `anchors` (see `nimt_core::anchor::line_owners`).
    pub lines: Vec<Vec<usize>>,
    pub tree: AnchorTree,
}

/// Blame of one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlameLine {
    /// Newest change that touched one of the line's anchors (`None`: the line
    /// belongs to no anchor).
    pub change: Option<Hash>,
    /// The anchor that change touched.
    pub anchor: Option<NodeId>,
}

/// Does `e` change the content of its anchor, for blame?
fn touches(e: &Edit, opts: HistoryOptions) -> bool {
    match e {
        Edit::Insert { .. } | Edit::Rename { .. } | Edit::Opaque { .. } => true,
        Edit::Update { trivia_only, .. } => !(opts.ignore_format && *trivia_only),
        Edit::Move { .. } | Edit::Delete { .. } => false,
    }
}

impl Repo {
    /// Stored edits of `change` vs its first parent.
    pub fn edits(&self, change: &Hash) -> Result<EditsObject> {
        let h = self.change(change)?.edits;
        match self.store().get(&h)? {
            Object::Edits(e) => Ok(e),
            _ => Err(Error::WrongObjectType { hash: h, expected: "edits" }),
        }
    }

    /// Anchors of `path` at `rev`, with their stored NodeIds.
    pub fn anchors(&self, rev: &Hash, path: &str) -> Result<FileAnchors> {
        let bytes = self.read_file(Some(*rev), path)?.ok_or_else(|| Error::PathNotFound(path.to_string()))?;
        let not_cst = || Error::NotStructural(path.to_string());
        let lang = Language::detect(Path::new(path)).ok_or_else(not_cst)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| not_cst())?;
        let ast = parser::parse(text, lang).map_err(|_| not_cst())?;
        if !ast.lossless {
            return Err(not_cst());
        }
        let tree = anchor_tree(&ast);
        let map = self.identities(rev)?;
        let entries = map.get(path).ok_or_else(not_cst)?;
        let ids = attach(&tree, entries).ok_or_else(|| Error::IdentityMismatch(path.to_string()))?;
        let anchors = tree
            .anchors
            .iter()
            .zip(ids)
            .map(|(a, id)| AnchorInfo { id, kind: a.kind.clone(), name: a.name.clone(), parent: a.parent, span: a.span })
            .collect();
        let lines = line_owners(&ast, &tree);
        Ok(FileAnchors { anchors, lines, tree })
    }

    /// For each id, the newest change at or before `rev` (first parents) that
    /// changed its content. Ids still unresolved at the root are blamed on it.
    /// The value's `usize` is the change's distance from `rev`.
    pub fn last_touched(
        &self,
        rev: &Hash,
        ids: impl IntoIterator<Item = NodeId>,
        opts: HistoryOptions,
    ) -> Result<HashMap<NodeId, (usize, Hash)>> {
        let mut pending: std::collections::HashSet<NodeId> = ids.into_iter().collect();
        let mut out = HashMap::new();
        let mut cur = *rev;
        let mut step = 0;
        while !pending.is_empty() {
            let c = self.change(&cur)?;
            let Some(&parent) = c.parents.first() else {
                out.extend(pending.drain().map(|id| (id, (step, cur))));
                break;
            };
            for f in self.edits(&cur)?.files {
                for e in &f.edits {
                    if touches(e, opts) && pending.remove(&e.id()) {
                        out.insert(e.id(), (step, cur));
                    }
                }
            }
            cur = parent;
            step += 1;
        }
        Ok(out)
    }

    /// Per-line blame of `path` at `rev`.
    pub fn blame(&self, rev: &Hash, path: &str, opts: HistoryOptions) -> Result<Vec<BlameLine>> {
        let fa = self.anchors(rev, path)?;
        let touched = self.last_touched(rev, fa.anchors.iter().map(|a| a.id), opts)?;
        Ok(fa
            .lines
            .iter()
            .map(|owners| {
                owners
                    .iter()
                    .filter_map(|&a| touched.get(&fa.anchors[a].id).map(|&(step, h)| (step, h, fa.anchors[a].id)))
                    .min_by_key(|x| x.0)
                    .map(|(_, h, id)| BlameLine { change: Some(h), anchor: Some(id) })
                    .unwrap_or(BlameLine { change: None, anchor: None })
            })
            .collect())
    }
}
