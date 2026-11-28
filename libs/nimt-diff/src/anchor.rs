//! Anchor matcher (spec §4.2), stable `NodeId`s and `Edit` v2 (spec §3.4).

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;

use nimt_core::anchor::{Anchor, AnchorTree, OwnItem};
use serde::{Deserialize, Serialize};

/// Stable identity of a logical anchor across versions.
#[derive(Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct NodeId(pub u64);

impl std::fmt::Display for NodeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

/// Minimum dice similarity for a rename/similar match.
pub const SIMILARITY_THRESHOLD: f64 = 0.8;

/// How a new anchor was paired with an old one.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum MatchKind {
    /// Same `content_hash`.
    Exact,
    /// Same `shape_hash` (trivia-only change).
    Shape,
    /// Same kind and name (or position, for nameless anchors).
    Named,
    /// Same kind, similar body.
    Similar,
}

/// Result of matching two anchor trees. Indices are into `AnchorTree.anchors`.
#[derive(Debug, Clone)]
pub struct Matching {
    pub new_to_old: Vec<Option<(usize, MatchKind)>>,
    pub old_to_new: Vec<Option<usize>>,
}

impl Matching {
    fn new(old: usize, new: usize) -> Self {
        Matching { new_to_old: vec![None; new], old_to_new: vec![None; old] }
    }
    fn pair(&mut self, o: usize, n: usize, kind: MatchKind) {
        self.new_to_old[n] = Some((o, kind));
        self.old_to_new[o] = Some(n);
    }
}

/// Dice coefficient over the anchors' sorted code-token multisets.
pub fn similarity(a: &Anchor, b: &Anchor) -> f64 {
    let (x, y) = (&a.token_bag, &b.token_bag);
    if x.is_empty() && y.is_empty() {
        return if a.own_shape == b.own_shape { 1.0 } else { 0.0 };
    }
    let (mut i, mut j, mut common) = (0, 0, 0usize);
    while i < x.len() && j < y.len() {
        match x[i].cmp(&y[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                common += 1;
                i += 1;
                j += 1;
            }
        }
    }
    2.0 * common as f64 / (x.len() + y.len()) as f64
}

/// Match anchors of `old` against `new`, container by container, top-down.
pub fn match_trees(old: &AnchorTree, new: &AnchorTree) -> Matching {
    let mut m = Matching::new(old.len(), new.len());
    match_container(old, new, None, None, &mut m);
    m
}

fn match_container(
    old: &AnchorTree,
    new: &AnchorTree,
    op: Option<usize>,
    np: Option<usize>,
    m: &mut Matching,
) {
    let free_old = |m: &Matching| -> Vec<usize> {
        old.children_of(op).iter().copied().filter(|&o| m.old_to_new[o].is_none()).collect()
    };
    let free_new = |m: &Matching| -> Vec<usize> {
        new.children_of(np).iter().copied().filter(|&n| m.new_to_old[n].is_none()).collect()
    };
    let mut recurse: Vec<(usize, usize)> = Vec::new();

    // 1. Exact content hash.
    let mut by_hash: HashMap<[u8; 32], VecDeque<usize>> = HashMap::new();
    for o in free_old(m) {
        by_hash.entry(old.anchors[o].content_hash).or_default().push_back(o);
    }
    for n in free_new(m) {
        if let Some(o) = by_hash.get_mut(&new.anchors[n].content_hash).and_then(|q| q.pop_front()) {
            pair_exact(old, new, o, n, m);
        }
    }

    // 2. Same shape (trivia-only change).
    let mut by_shape: HashMap<u64, VecDeque<usize>> = HashMap::new();
    for o in free_old(m) {
        by_shape.entry(old.anchors[o].shape_hash).or_default().push_back(o);
    }
    for n in free_new(m) {
        if let Some(o) = by_shape.get_mut(&new.anchors[n].shape_hash).and_then(|q| q.pop_front()) {
            m.pair(o, n, MatchKind::Shape);
            recurse.push((o, n));
        }
    }

    // 3a. Same kind + name.
    let mut by_name: HashMap<(&str, &str), VecDeque<usize>> = HashMap::new();
    for o in free_old(m) {
        let a = &old.anchors[o];
        if let Some(name) = &a.name {
            by_name.entry((&a.kind, name)).or_default().push_back(o);
        }
    }
    for n in free_new(m) {
        let a = &new.anchors[n];
        let Some(name) = &a.name else { continue };
        if let Some(o) = by_name.get_mut(&(a.kind.as_str(), name.as_str())).and_then(|q| q.pop_front()) {
            m.pair(o, n, MatchKind::Named);
            recurse.push((o, n));
        }
    }

    // 4. Same kind, similar body (renames; nameless statements first try this
    // so a deleted sibling does not shift positional pairing).
    let mut cands: Vec<(f64, usize, usize)> = Vec::new();
    for o in free_old(m) {
        for n in free_new(m) {
            let (a, b) = (&old.anchors[o], &new.anchors[n]);
            if a.kind != b.kind {
                continue;
            }
            let s = similarity(a, b);
            if s >= SIMILARITY_THRESHOLD {
                cands.push((s, o, n));
            }
        }
    }
    cands.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));
    for (_, o, n) in cands {
        if m.old_to_new[o].is_none() && m.new_to_old[n].is_none() {
            m.pair(o, n, MatchKind::Similar);
            recurse.push((o, n));
        }
    }

    // 3b. Nameless anchors: position among unmatched siblings of the same kind.
    let mut by_kind: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for o in free_old(m) {
        let a = &old.anchors[o];
        if a.name.is_none() {
            by_kind.entry(&a.kind).or_default().push_back(o);
        }
    }
    for n in free_new(m) {
        let a = &new.anchors[n];
        if a.name.is_some() {
            continue;
        }
        if let Some(o) = by_kind.get_mut(a.kind.as_str()).and_then(|q| q.pop_front()) {
            m.pair(o, n, MatchKind::Named);
            recurse.push((o, n));
        }
    }

    for (o, n) in recurse {
        match_container(old, new, Some(o), Some(n), m);
    }
}

/// Pair two anchors with equal content and their whole subtrees.
fn pair_exact(old: &AnchorTree, new: &AnchorTree, o: usize, n: usize, m: &mut Matching) {
    m.pair(o, n, MatchKind::Exact);
    let (oc, nc) = (&old.anchors[o].children, &new.anchors[n].children);
    let same_shape = oc.len() == nc.len()
        && oc.iter().zip(nc).all(|(&a, &b)| old.anchors[a].kind == new.anchors[b].kind);
    if same_shape {
        for (&a, &b) in oc.iter().zip(nc) {
            pair_exact(old, new, a, b, m);
        }
    } else {
        match_container(old, new, Some(o), Some(n), m);
    }
}

/// Carry ids from `old` to matched new anchors; allocate the rest.
pub fn assign_ids(
    old_ids: &[NodeId],
    matching: &Matching,
    mut alloc: impl FnMut() -> NodeId,
) -> Vec<NodeId> {
    matching
        .new_to_old
        .iter()
        .map(|m| match m {
            Some((o, _)) => old_ids[*o],
            None => alloc(),
        })
        .collect()
}

/// A change to a run of an anchor's own (non-trivia) tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenChange {
    pub old: Range<u32>,
    pub new: Range<u32>,
    pub old_text: String,
    pub new_text: String,
}

/// A line hunk inside an error (opaque) region.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextHunk {
    pub old: Range<u32>,
    pub new: Range<u32>,
    pub old_text: String,
    pub new_text: String,
}

/// A structural change to one anchor, keyed by `NodeId`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edit {
    Insert { id: NodeId, parent: Option<NodeId>, after: Option<NodeId> },
    Delete { id: NodeId },
    Update { id: NodeId, tokens: Vec<TokenChange>, trivia_only: bool },
    Rename { id: NodeId, old: String, new: String },
    Move { id: NodeId, new_parent: Option<NodeId>, after: Option<NodeId>, new_path: Option<String> },
    Opaque { id: NodeId, text_hunks: Vec<TextHunk> },
}

impl Edit {
    pub fn id(&self) -> NodeId {
        match self {
            Edit::Insert { id, .. }
            | Edit::Delete { id }
            | Edit::Update { id, .. }
            | Edit::Rename { id, .. }
            | Edit::Move { id, .. }
            | Edit::Opaque { id, .. } => *id,
        }
    }
}

fn code_tokens(a: &Anchor) -> Vec<&str> {
    a.own
        .iter()
        .filter_map(|i| match i {
            OwnItem::Token { text, trivia: false, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// Token-level diff of two anchors' own code tokens.
pub fn token_changes(old: &Anchor, new: &Anchor) -> Vec<TokenChange> {
    use similar::{capture_diff_slices, Algorithm, DiffOp};
    let (a, b) = (code_tokens(old), code_tokens(new));
    let join = |s: &[&str]| s.join(" ");
    let mut out = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, &a, &b) {
        let (or, nr) = match op {
            DiffOp::Equal { .. } => continue,
            DiffOp::Delete { old_index, old_len, new_index } => {
                (old_index..old_index + old_len, new_index..new_index)
            }
            DiffOp::Insert { old_index, new_index, new_len } => {
                (old_index..old_index, new_index..new_index + new_len)
            }
            DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                (old_index..old_index + old_len, new_index..new_index + new_len)
            }
        };
        out.push(TokenChange {
            old_text: join(&a[or.clone()]),
            new_text: join(&b[nr.clone()]),
            old: or.start as u32..or.end as u32,
            new: nr.start as u32..nr.end as u32,
        });
    }
    out
}

/// Edits from `old` to `new`, pairing anchors by equal `NodeId`.
///
/// Inserts and deletes are reported only at the top of an inserted or
/// deleted subtree. Order: deletes (old document order), then the rest in
/// new document order.
pub fn edits(old: &AnchorTree, old_ids: &[NodeId], new: &AnchorTree, new_ids: &[NodeId]) -> Vec<Edit> {
    let old_index: HashMap<NodeId, usize> = old_ids.iter().enumerate().map(|(i, &id)| (id, i)).collect();
    let new_set: HashSet<NodeId> = new_ids.iter().copied().collect();
    let mut out = Vec::new();

    for (o, &id) in old_ids.iter().enumerate() {
        if new_set.contains(&id) {
            continue;
        }
        let parent_gone = old.anchors[o].parent.is_some_and(|p| !new_set.contains(&old_ids[p]));
        if !parent_gone {
            out.push(Edit::Delete { id });
        }
    }

    for (n, &id) in new_ids.iter().enumerate() {
        let b = &new.anchors[n];
        let parent_id = b.parent.map(|p| new_ids[p]);
        let Some(&o) = old_index.get(&id) else {
            if b.parent.is_none_or(|p| old_index.contains_key(&new_ids[p])) {
                let siblings = new.children_of(b.parent);
                let pos = siblings.iter().position(|&s| s == n).unwrap_or(0);
                let after = pos.checked_sub(1).map(|i| new_ids[siblings[i]]);
                out.push(Edit::Insert { id, parent: parent_id, after });
            }
            continue;
        };
        let a = &old.anchors[o];
        if let (Some(x), Some(y)) = (&a.name, &b.name) {
            // Wrappers (`export function f`) borrow a child's name; the child reports it.
            let borrowed = b.children.iter().any(|&c| new.anchors[c].name.as_ref() == Some(y));
            if x != y && !borrowed {
                out.push(Edit::Rename { id, old: x.clone(), new: y.clone() });
            }
        }
        if a.own_content != b.own_content {
            let trivia_only = a.own_shape == b.own_shape;
            let tokens = if trivia_only { Vec::new() } else { token_changes(a, b) };
            // A rename alone changes only the name token: no separate Update.
            let rename_only = tokens.len() == 1
                && a.name.as_deref() != b.name.as_deref()
                && tokens[0].old_text == a.name.clone().unwrap_or_default()
                && tokens[0].new_text == b.name.clone().unwrap_or_default();
            if !rename_only {
                out.push(Edit::Update { id, tokens, trivia_only });
            }
        }
        let old_parent = a.parent.map(|p| old_ids[p]);
        if old_parent != parent_id {
            out.push(Edit::Move { id, new_parent: parent_id, after: None, new_path: None });
        }
    }
    out
}
