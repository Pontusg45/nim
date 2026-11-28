//! NodeId allocation and identity maps (spec §3.3).

use std::collections::HashMap;

use nimt_core::anchor::AnchorTree;
use nimt_diff::anchor::{assign_change_ids, match_change, NodeId};

use crate::hash::Hash;
use crate::object::AnchorEntry;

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
