//! NodeId allocation and identity maps (spec §3.3).

use std::collections::HashMap;

use nimt_core::anchor::AnchorTree;
use nimt_diff::anchor::{assign_change_ids, match_change, NodeId};

use crate::hash::Hash;
use crate::object::{AnchorEntry, FileDelta, Splice};
use std::collections::BTreeMap;

/// Allocates NodeIds as the first 8 bytes of `blake3(seed ‖ ordinal)`, so
/// ids minted on different branches do not collide.
pub struct IdAlloc {
    seed: [u8; 16],
    next: u64,
}

impl IdAlloc {
    pub fn new(seed: [u8; 16]) -> Self {
        IdAlloc { seed, next: 0 }
    }

    pub fn alloc(&mut self) -> NodeId {
        let mut h = blake3::Hasher::new();
        h.update(&self.seed);
        h.update(&self.next.to_le_bytes());
        self.next += 1;
        let mut b = [0u8; 8];
        b.copy_from_slice(&h.finalize().as_bytes()[..8]);
        NodeId(u64::from_le_bytes(b))
    }
}

/// Ids of `tree` from stored entries, or `None` when they no longer line up
/// (different anchor count or shapes, e.g. after a `LanguageSpec` change).
pub fn attach(tree: &AnchorTree, entries: &[AnchorEntry]) -> Option<Vec<NodeId>> {
    if tree.len() != entries.len() {
        return None;
    }
    tree.anchors
        .iter()
        .zip(entries)
        .map(|(a, e)| (a.shape_hash == e.shape_hash).then_some(e.id))
        .collect()
}

/// One file of a change: old side (tree + ids) and new side, either absent.
pub type FilePair<'a> = (Option<(&'a AnchorTree, &'a [NodeId])>, Option<&'a AnchorTree>);

/// NodeIds for every new side of a change: matched anchors (also across
/// files) keep their old ids, the rest are fresh. Empty for absent new sides.
pub fn carry_change(pairs: &[FilePair], alloc: &mut IdAlloc) -> Vec<Vec<NodeId>> {
    let trees: Vec<_> = pairs.iter().map(|(o, n)| (o.map(|x| x.0), *n)).collect();
    let ids: Vec<&[NodeId]> = pairs.iter().map(|(o, _)| o.map(|x| x.1).unwrap_or(&[])).collect();
    assign_change_ids(&ids, &match_change(&trees), || alloc.alloc())
}

/// Apply pinned ids (`(file, anchor, id)`, from editor intents) to `ids`.
/// An anchor that had a pinned id from the matcher gets a fresh one.
pub fn apply_pins(ids: &mut [Vec<NodeId>], pins: &[(usize, usize, NodeId)], alloc: &mut IdAlloc) {
    for &(f, a, id) in pins {
        if ids.get(f).is_none_or(|v| a >= v.len()) || ids[f][a] == id {
            continue;
        }
        for (g, v) in ids.iter_mut().enumerate() {
            for (b, x) in v.iter_mut().enumerate() {
                if *x == id && (g, b) != (f, a) {
                    *x = alloc.alloc();
                }
            }
        }
        ids[f][a] = id;
    }
}

/// Identity entries for `tree`, in document order.
pub fn entries(tree: &AnchorTree, ids: &[NodeId], objects: &HashMap<u32, Hash>) -> Vec<AnchorEntry> {
    tree.anchors
        .iter()
        .zip(ids)
        .map(|(a, &id)| AnchorEntry {
            id,
            object: objects.get(&a.node).copied().unwrap_or(Hash([0; 32])),
            shape_hash: a.shape_hash,
            parent: a.parent.map(|p| ids[p]),
        })
        .collect()
}

/// Path → entries, as folded from identity objects. Entry lists are shared
/// (`Arc`) between consecutive changes, so unchanged files cost nothing.
pub type IdentityMap = BTreeMap<String, std::sync::Arc<Vec<AnchorEntry>>>;

/// Splices turning `old` into `new`.
pub fn splices(old: &[AnchorEntry], new: &[AnchorEntry]) -> Vec<Splice> {
    use similar::{capture_diff_slices, Algorithm, DiffOp};
    let mut out: Vec<Splice> = Vec::new();
    // Positions come from running cursors, not the ops' own indices, which
    // are not reliable with repeated elements.
    let (mut op_, mut np) = (0usize, 0usize);
    for op in capture_diff_slices(Algorithm::Myers, old, new) {
        let (old_len, new_len) = match op {
            DiffOp::Equal { len, .. } => {
                op_ += len;
                np += len;
                continue;
            }
            DiffOp::Delete { old_len, .. } => (old_len, 0),
            DiffOp::Insert { new_len, .. } => (0, new_len),
            DiffOp::Replace { old_len, new_len, .. } => (old_len, new_len),
        };
        let (at, remove, ins) = (op_, old_len, np..np + new_len);
        op_ += old_len;
        np += new_len;
        // Merge with a directly preceding splice (Delete followed by Insert).
        if let Some(last) = out.last_mut() {
            if (last.at + last.remove) as usize == at {
                last.remove += remove as u32;
                last.insert.extend_from_slice(&new[ins]);
                continue;
            }
        }
        out.push(Splice { at: at as u32, remove: remove as u32, insert: new[ins].to_vec() });
    }
    out
}

/// Apply `splices` (sorted, non-overlapping, indexed into `list`).
pub fn apply_splices(list: &mut Vec<AnchorEntry>, splices: &[Splice]) {
    for sp in splices.iter().rev() {
        let at = (sp.at as usize).min(list.len());
        let end = (at + sp.remove as usize).min(list.len());
        list.splice(at..end, sp.insert.iter().copied());
    }
}

/// Per-file deltas from `old` to `new`. Files sharing the same entry list
/// (`Arc`) are skipped without comparing.
pub fn delta(old: &IdentityMap, new: &IdentityMap) -> Vec<FileDelta> {
    let mut out = Vec::new();
    for path in old.keys() {
        if !new.contains_key(path) {
            out.push(FileDelta::Removed(path.clone()));
        }
    }
    for (path, anchors) in new {
        let base = old.get(path);
        if base.is_some_and(|b| std::sync::Arc::ptr_eq(b, anchors) || b == anchors) {
            continue;
        }
        let base = base.map(|b| b.as_slice()).unwrap_or(&[]);
        out.push(FileDelta::Splice { path: path.clone(), ops: splices(base, anchors) });
    }
    out
}

/// Apply one delta to a folded map.
pub fn apply_delta(map: &mut IdentityMap, files: &[FileDelta]) {
    for d in files {
        match d {
            FileDelta::Removed(p) => {
                map.remove(p);
            }
            FileDelta::Splice { path, ops } => {
                apply_splices(std::sync::Arc::make_mut(map.entry(path.clone()).or_default()), ops)
            }
        }
    }
}
