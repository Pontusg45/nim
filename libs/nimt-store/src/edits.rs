//! Change-wide structural edits (spec §3.4), shared by `commit` and `diff`.

use nimt_core::anchor::AnchorTree;
use nimt_diff::anchor::{edits, pair_edits, Edit, NodeId};
use std::collections::{BTreeSet, HashMap, HashSet};

/// One side of a file: its anchor tree and NodeIds.
pub type Side<'a> = Option<(&'a AnchorTree, &'a [NodeId])>;

/// Edits of every changed file of one change, in input order.
///
/// Per-file edits from `nimt_diff::anchor::edits`, then:
/// - an anchor deleted from one file and inserted into another becomes a
///   `Move` with `new_path` in the destination file, and gets the
///   Rename/Update edits against its old version (so do its descendants);
/// - with `all_inserts`, every new anchor (absent from every old side) gets
///   its own `Insert`, not only the top of an inserted subtree.
pub fn change_edits(files: &[(&str, Side, Side)], all_inserts: bool) -> Vec<Vec<Edit>> {
    let empty = AnchorTree::default();
    let mut out: Vec<Vec<Edit>> = files
        .iter()
        .map(|(_, o, n)| {
            let (ot, oi) = o.unwrap_or((&empty, &[]));
            let (nt, ni) = n.unwrap_or((&empty, &[]));
            edits(ot, oi, nt, ni)
        })
        .collect();

    // Old location of every id on the old side of the change.
    let mut old_at: HashMap<NodeId, (usize, usize)> = HashMap::new();
    for (f, (_, o, _)) in files.iter().enumerate() {
        if let Some((_, ids)) = o {
            for (a, &id) in ids.iter().enumerate() {
                old_at.insert(id, (f, a));
            }
        }
    }

    fold_cross_file_moves(files, &old_at, &mut out);

    for (f, (_, o, n)) in files.iter().enumerate() {
        let Some((nt, ni)) = n else { continue };
        let own_old: HashSet<NodeId> = o.map(|(_, ids)| ids.iter().copied().collect()).unwrap_or_default();
        let inserted: HashSet<NodeId> =
            out[f].iter().filter(|e| matches!(e, Edit::Insert { .. })).map(Edit::id).collect();
        let moved: HashSet<NodeId> =
            out[f].iter().filter(|e| matches!(e, Edit::Move { .. })).map(Edit::id).collect();
        let mut extra = Vec::new();
        for (idx, &id) in ni.iter().enumerate() {
            if own_old.contains(&id) {
                continue;
            }
            match old_at.get(&id) {
                // Arrived from another file: content edits against the old version.
                Some(&(of, oa)) => {
                    let (ot, _) = files[of].1.expect("old side present");
                    extra.extend(pair_edits(id, &ot.anchors[oa], nt, idx, moved.contains(&id)));
                }
                None if all_inserts && !inserted.contains(&id) => {
                    let parent = nt.anchors[idx].parent.map(|p| ni[p]);
                    let siblings = nt.children_of(nt.anchors[idx].parent);
                    let pos = siblings.iter().position(|&s| s == idx).unwrap_or(0);
                    let after = pos.checked_sub(1).map(|i| ni[siblings[i]]);
                    extra.push(Edit::Insert { id, parent, after });
                }
                None => {}
            }
        }
        out[f].extend(extra);
    }
    out
}

/// An `Insert` of an id that lived in another file becomes a `Move` (with
/// `new_path`); the matching `Delete` is dropped.
fn fold_cross_file_moves(files: &[(&str, Side, Side)], old_at: &HashMap<NodeId, (usize, usize)>, out: &mut [Vec<Edit>]) {
    let mut moved: BTreeSet<NodeId> = BTreeSet::new();
    for (i, edits) in out.iter_mut().enumerate() {
        for e in edits.iter_mut() {
            if let Edit::Insert { id, parent, after } = *e {
                if old_at.get(&id).is_some_and(|&(src, _)| src != i) {
                    moved.insert(id);
                    *e = Edit::Move { id, new_parent: parent, after, new_path: Some(files[i].0.to_string()) };
                }
            }
        }
    }
    for edits in out.iter_mut() {
        edits.retain(|e| !matches!(e, Edit::Delete { id } if moved.contains(id)));
    }
}
