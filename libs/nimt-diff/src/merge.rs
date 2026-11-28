//! Change-wide three-way merge over anchors (spec §4.3).
//!
//! Anchors are aligned by `NodeId` across base / ours / theirs and across
//! files. Each anchor's own item sequence (tokens and child slots) and each
//! file root's sequence is merged with diff3; the merged files are rendered by
//! concatenating the items, so the output is exact without a printer.

use std::collections::{BTreeMap, HashMap, HashSet};

use nimt_core::anchor::{AnchorTree, OwnItem};
use similar::{capture_diff_slices, Algorithm, DiffOp};

use crate::anchor::NodeId;

/// One side of a file: its anchors and their ids (same order).
#[derive(Clone, Copy)]
pub struct MergeSide<'a> {
    pub tree: &'a AnchorTree,
    pub ids: &'a [NodeId],
}

/// A file changed on at least one side. `None` = absent on that side.
pub struct MergeInput<'a> {
    pub path: &'a str,
    pub base: Option<MergeSide<'a>>,
    pub ours: Option<MergeSide<'a>>,
    pub theirs: Option<MergeSide<'a>>,
}

/// A merged file's text and the ids of its anchors in document order.
#[derive(Debug, Clone, PartialEq)]
pub struct MergedText {
    pub text: String,
    pub ids: Vec<NodeId>,
    /// Anchor kind per entry of `ids`.
    pub kinds: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConflictKind {
    /// Both sides changed the same tokens (or the file root) differently.
    Content,
    /// One side deleted (or moved away) an anchor the other changed.
    DeleteModify,
    /// Both sides moved the anchor to different places.
    MoveMove,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MergeConflict {
    pub path: String,
    /// The anchor in conflict; `None` = the file root.
    pub id: Option<NodeId>,
    pub kind: ConflictKind,
}

#[derive(Debug, Default)]
pub struct MergeResult {
    /// Result per input file; `None` = deleted.
    pub files: Vec<(String, Option<MergedText>)>,
    pub conflicts: Vec<MergeConflict>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    Token { kind: String, leading: String, text: String, trivia: bool },
    Child(NodeId),
}

#[derive(Hash, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
enum Key<'a> {
    Tok(&'a str, &'a str, bool),
    Child(NodeId),
}

fn key(i: &Item) -> Key<'_> {
    match i {
        Item::Token { kind, text, trivia, .. } => Key::Tok(kind, text, *trivia),
        Item::Child(id) => Key::Child(*id),
    }
}

#[derive(Hash, PartialEq, Eq, Clone, Copy, PartialOrd, Ord, Debug)]
enum Container {
    Root(usize),
    Anchor(NodeId),
}

struct AnchorInfo {
    kind: String,
    content: [u8; 32],
    parent: Container,
    path: usize,
}

#[derive(Default)]
struct SideIndex {
    items: HashMap<Container, Vec<Item>>,
    anchors: HashMap<NodeId, AnchorInfo>,
}

fn index<'a>(files: &'a [MergeInput<'a>], pick: impl Fn(&'a MergeInput<'a>) -> Option<MergeSide<'a>>) -> SideIndex {
    let mut out = SideIndex::default();
    for (f, input) in files.iter().enumerate() {
        let Some(side) = pick(input) else { continue };
        let conv = |items: &[OwnItem]| -> Vec<Item> {
            items
                .iter()
                .map(|i| match i {
                    OwnItem::Token { kind, leading, text, trivia } => Item::Token {
                        kind: kind.clone(),
                        leading: leading.clone(),
                        text: text.clone(),
                        trivia: *trivia,
                    },
                    OwnItem::Child(c) => Item::Child(side.ids[*c]),
                })
                .collect()
        };
        out.items.insert(Container::Root(f), conv(&side.tree.root_own));
        for (a, anchor) in side.tree.anchors.iter().enumerate() {
            let id = side.ids[a];
            out.items.insert(Container::Anchor(id), conv(&anchor.own));
            let parent = match anchor.parent {
                Some(p) => Container::Anchor(side.ids[p]),
                None => Container::Root(f),
            };
            out.anchors.insert(id, AnchorInfo { kind: anchor.kind.clone(), content: anchor.content_hash, parent, path: f });
        }
    }
    out
}

/// Three-way merge of every file changed on either side.
pub fn merge_change(files: &[MergeInput]) -> MergeResult {
    let base = index(files, |f| f.base);
    let ours = index(files, |f| f.ours);
    let theirs = index(files, |f| f.theirs);
    let mut conflicts: Vec<(Container, ConflictKind)> = Vec::new();

    // Merged items per container.
    let mut merged: HashMap<Container, Vec<Item>> = HashMap::new();
    let containers: HashSet<Container> =
        base.items.keys().chain(ours.items.keys()).chain(theirs.items.keys()).copied().collect();
    let empty: Vec<Item> = Vec::new();
    for c in containers {
        let (b, o, t) = (base.items.get(&c), ours.items.get(&c), theirs.items.get(&c));
        let is_root = matches!(c, Container::Root(_));
        let items = match (b, o, t) {
            // Roots: an absent file is an empty sequence.
            _ if is_root => diff3(b.unwrap_or(&empty), o.unwrap_or(&empty), t.unwrap_or(&empty)),
            (Some(b), Some(o), Some(t)) => diff3(b, o, t),
            (_, Some(o), _) => Some(o.clone()),
            (_, None, Some(t)) => Some(t.clone()),
            (Some(_), None, None) => continue,
            (None, None, None) => unreachable!(),
        };
        match items {
            Some(items) => {
                merged.insert(c, items);
            }
            None => {
                conflicts.push((c, ConflictKind::Content));
                merged.insert(c, o.cloned().unwrap_or_default());
            }
        }
    }

    // Delete/modify: an anchor gone on one side that the other changed or moved.
    for (id, b) in &base.anchors {
        let (o, t) = (ours.anchors.get(id), theirs.anchors.get(id));
        let kept = match (o, t) {
            (Some(k), None) | (None, Some(k)) => k,
            _ => continue,
        };
        if kept.content != b.content || kept.parent != b.parent {
            conflicts.push((Container::Anchor(*id), ConflictKind::DeleteModify));
        }
    }

    // Render each file from its root; count placements of each id.
    let mut placed: HashMap<NodeId, usize> = HashMap::new();
    let mut out = MergeResult::default();
    for (f, input) in files.iter().enumerate() {
        let root = merged.get(&Container::Root(f)).cloned().unwrap_or_default();
        if root.is_empty() {
            out.files.push((input.path.to_string(), None));
            continue;
        }
        let mut text = MergedText { text: String::new(), ids: Vec::new(), kinds: Vec::new() };
        let kind_of = |id: &NodeId| {
            ours.anchors.get(id).or(theirs.anchors.get(id)).or(base.anchors.get(id)).map(|a| a.kind.clone())
        };
        render(&root, &merged, &kind_of, &mut placed, &mut text);
        out.files.push((input.path.to_string(), Some(text)));
    }
    for (id, n) in placed {
        if n > 1 {
            conflicts.push((Container::Anchor(id), ConflictKind::MoveMove));
        }
    }

    conflicts.sort();
    conflicts.dedup();
    let path_of = |c: &Container| -> String {
        let f = match c {
            Container::Root(f) => *f,
            Container::Anchor(id) => ours
                .anchors
                .get(id)
                .or(theirs.anchors.get(id))
                .or(base.anchors.get(id))
                .map(|a| a.path)
                .unwrap_or(0),
        };
        files[f].path.to_string()
    };
    out.conflicts = conflicts
        .into_iter()
        .map(|(c, kind)| MergeConflict {
            path: path_of(&c),
            id: match c {
                Container::Anchor(id) => Some(id),
                Container::Root(_) => None,
            },
            kind,
        })
        .collect();
    out
}

fn render(
    items: &[Item],
    merged: &HashMap<Container, Vec<Item>>,
    kind_of: &dyn Fn(&NodeId) -> Option<String>,
    placed: &mut HashMap<NodeId, usize>,
    out: &mut MergedText,
) {
    for item in items {
        match item {
            Item::Token { leading, text, .. } => {
                out.text.push_str(leading);
                out.text.push_str(text);
            }
            Item::Child(id) => {
                let n = placed.entry(*id).or_default();
                *n += 1;
                if *n > 1 {
                    continue;
                }
                out.ids.push(*id);
                out.kinds.push(kind_of(id).unwrap_or_default());
                if let Some(child) = merged.get(&Container::Anchor(*id)) {
                    render(child, merged, kind_of, placed, out);
                }
            }
        }
    }
}

/// Base index → side index of items equal by key (longest common subsequence).
fn matches(base: &[Item], side: &[Item]) -> Vec<Option<usize>> {
    let bk: Vec<Key> = base.iter().map(key).collect();
    let sk: Vec<Key> = side.iter().map(key).collect();
    let mut out = vec![None; base.len()];
    for op in capture_diff_slices(Algorithm::Myers, &bk, &sk) {
        if let DiffOp::Equal { old_index, new_index, len } = op {
            for k in 0..len {
                out[old_index + k] = Some(new_index + k);
            }
        }
    }
    out
}

fn same_keys(a: &[Item], b: &[Item]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| key(x) == key(y))
}

/// Merge `ours` and `theirs` against `base`; `None` on an overlapping change.
fn diff3(base: &[Item], ours: &[Item], theirs: &[Item]) -> Option<Vec<Item>> {
    if ours == theirs || theirs == base {
        return Some(ours.to_vec());
    }
    if ours == base {
        return Some(theirs.to_vec());
    }
    let mo = matches(base, ours);
    let mt = matches(base, theirs);
    let mut out = Vec::new();
    let (mut i, mut o, mut t) = (0, 0, 0);
    loop {
        let stable = (i..base.len()).find_map(|j| Some((j, mo[j]?, mt[j]?)));
        let (bj, oj, tj) = stable.unwrap_or((base.len(), ours.len(), theirs.len()));
        chunk(&base[i..bj], &ours[o..oj], &theirs[t..tj], &mut out)?;
        if stable.is_none() {
            break;
        }
        out.push(pick_trivia(&base[bj], &ours[oj], &theirs[tj]));
        (i, o, t) = (bj + 1, oj + 1, tj + 1);
    }
    Some(out)
}

/// One unstable region between aligned items.
fn chunk(b: &[Item], o: &[Item], t: &[Item], out: &mut Vec<Item>) -> Option<()> {
    let aligned = b.len() == o.len() && b.len() == t.len();
    if same_keys(o, b) || same_keys(t, b) || same_keys(o, t) {
        if aligned {
            // One side changed code, the other maybe trivia: merge token by token.
            out.extend(b.iter().zip(o).zip(t).map(|((b, o), t)| pick_trivia(b, o, t)));
        } else if same_keys(o, b) {
            out.extend_from_slice(t);
        } else {
            out.extend_from_slice(o);
        }
    } else if b.is_empty() && o.iter().chain(t).all(|i| matches!(i, Item::Child(_))) {
        // Both inserted anchors at the same point: keep both, ours first.
        out.extend_from_slice(o);
        out.extend_from_slice(t);
    } else {
        return None;
    }
    Some(())
}

/// Merge one aligned item: code from the side that changed it, leading trivia
/// from the side that changed it (ours on a tie).
fn pick_trivia(b: &Item, o: &Item, t: &Item) -> Item {
    let mut x = if key(o) == key(b) { t.clone() } else { o.clone() };
    if let (Item::Token { leading: bl, .. }, Item::Token { leading: ol, .. }, Item::Token { leading, .. }) =
        (b, o, &mut x)
    {
        if ol != bl {
            leading.clone_from(ol);
        }
    }
    x
}

/// Group a merge's conflicts by path, for messages.
pub fn conflicts_by_path(c: &[MergeConflict]) -> BTreeMap<&str, Vec<&MergeConflict>> {
    let mut m: BTreeMap<&str, Vec<&MergeConflict>> = BTreeMap::new();
    for x in c {
        m.entry(x.path.as_str()).or_default().push(x);
    }
    m
}
