//! Change-wide structural edits (spec §3.4), shared by `commit` and `diff`.

use nimt_core::anchor::AnchorTree;
use nimt_diff::anchor::{edits, pair_edits, Edit, NodeId};
use std::collections::{HashMap, HashSet};

/// One side of a file: its anchor tree and NodeIds.
pub type Side<'a> = Option<(&'a AnchorTree, &'a [NodeId])>;

/// Edits of every changed file of one change, in input order.
///
/// Per-file edits from `nimt_diff::anchor::edits`, then:
/// - the top of each subtree that arrived from another file is a `Move` with
///   `new_path` (even when the destination file is new), its source `Delete`
///   is dropped, and every arriving anchor gets its Rename/Update edits
///   against its old version;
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

    let mut moved_away: HashSet<NodeId> = HashSet::new();
    for (f, (path, o, n)) in files.iter().enumerate() {
        let Some((nt, ni)) = n else { continue };
        let own_old: HashSet<NodeId> = o.map(|(_, ids)| ids.iter().copied().collect()).unwrap_or_default();
        let arrived = |id: &NodeId| !own_old.contains(id) && old_at.contains_key(id);
        let inserted: HashSet<NodeId> =
            out[f].iter().filter(|e| matches!(e, Edit::Insert { .. })).map(Edit::id).collect();
        let mut extra = Vec::new();
        for (idx, &id) in ni.iter().enumerate() {
            if own_old.contains(&id) {
                continue;
            }
            let parent = nt.anchors[idx].parent.map(|p| ni[p]);
            let after = {
                let siblings = nt.children_of(nt.anchors[idx].parent);
                let pos = siblings.iter().position(|&s| s == idx).unwrap_or(0);
                pos.checked_sub(1).map(|i| ni[siblings[i]])
            };
            match old_at.get(&id) {
                // Arrived from another file. The top of an arriving subtree
                // is a Move; every arriving anchor gets its content edits.
                Some(&(of, oa)) => {
                    let (ot, oids) = files[of].1.expect("old side present");
                    // Top: not carried along by its old parent.
                    let old_parent = ot.anchors[oa].parent.map(|p| oids[p]);
                    let top = !parent.is_some_and(|p| arrived(&p)) || old_parent != parent;
                    if top {
                        let mv = Edit::Move { id, new_parent: parent, after, new_path: Some(path.to_string()) };
                        match out[f].iter_mut().find(|e| matches!(e, Edit::Insert { id: x, .. } if *x == id)) {
                            Some(e) => *e = mv,
                            None => extra.push(mv),
                        }
                        moved_away.insert(id);
                    }
                    extra.extend(pair_edits(id, &ot.anchors[oa], nt, idx, top));
                }
                // New. `edits()` misses the top of a subtree inserted under an
                // anchor that arrived from another file.
                None if !inserted.contains(&id) && (all_inserts || parent.is_some_and(|p| arrived(&p))) => {
                    extra.push(Edit::Insert { id, parent, after })
                }
                None => {}
            }
        }
        out[f].extend(extra);
    }
    for edits in out.iter_mut() {
        edits.retain(|e| !matches!(e, Edit::Delete { id } if moved_away.contains(id)));
    }
    out
}
