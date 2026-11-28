//! Anchor matcher (spec §4.2), stable `NodeId`s and `Edit` v2 (spec §3.4).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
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
    /// Anchors already paired through another file pair of the same change;
    /// the recursion must not pair them again. Empty = none blocked.
    blocked_old: Vec<bool>,
    blocked_new: Vec<bool>,
}

impl Matching {
    fn new(old: usize, new: usize) -> Self {
        Matching {
            new_to_old: vec![None; new],
            old_to_new: vec![None; old],
            blocked_old: Vec::new(),
            blocked_new: Vec::new(),
        }
    }
    fn old_free(&self, o: usize) -> bool {
        self.old_to_new[o].is_none() && !self.blocked_old.get(o).copied().unwrap_or(false)
    }
    fn new_free(&self, n: usize) -> bool {
        self.new_to_old[n].is_none() && !self.blocked_new.get(n).copied().unwrap_or(false)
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

/// Match anchors of `old` against `new`: container by container, top-down,
/// then a whole-file pass for anchors that moved between containers.
pub fn match_trees(old: &AnchorTree, new: &AnchorTree) -> Matching {
    let cm = match_change(&[(Some(old), Some(new))]);
    let mut m = Matching::new(old.len(), new.len());
    for (n, x) in cm.new_to_old[0].iter().enumerate() {
        if let Some((_, o, kind)) = *x {
            m.pair(o, n, kind);
        }
    }
    m
}

/// Matching for a whole change of several files.
#[derive(Debug, Clone)]
pub struct ChangeMatching {
    /// Per new file, per new anchor: `(old file, old anchor, kind)`.
    pub new_to_old: Vec<Vec<Option<(usize, usize, MatchKind)>>>,
}

/// Above this many candidate pairs the move pass skips similarity matching.
const MAX_SIMILARITY_PAIRS: usize = 4_000_000;

/// Match every file pair (`(old, new)`, either side absent for added or
/// deleted files), then pair anchors left over anywhere in the change by
/// content hash, shape, then similarity (spec §4.2 step 5). Cross-container
/// and cross-file moves come out of this second pass.
pub fn match_change(files: &[(Option<&AnchorTree>, Option<&AnchorTree>)]) -> ChangeMatching {
    let empty = AnchorTree::default();
    let olds: Vec<&AnchorTree> = files.iter().map(|f| f.0.unwrap_or(&empty)).collect();
    let news: Vec<&AnchorTree> = files.iter().map(|f| f.1.unwrap_or(&empty)).collect();
    // Matchings keyed by (old file, new file).
    // BTreeMap: deterministic assembly order.
    let mut ms: BTreeMap<(usize, usize), Matching> = BTreeMap::new();
    for (i, f) in files.iter().enumerate() {
        let mut m = Matching::new(olds[i].len(), news[i].len());
        if let (Some(o), Some(n)) = f {
            match_container(o, n, None, None, &mut m);
        }
        ms.insert((i, i), m);
    }

    let mut old_taken: Vec<Vec<bool>> = olds.iter().map(|t| vec![false; t.len()]).collect();
    let mut new_taken: Vec<Vec<bool>> = news.iter().map(|t| vec![false; t.len()]).collect();
    let refresh = |m: &Matching, f: usize, g: usize, ot: &mut Vec<Vec<bool>>, nt: &mut Vec<Vec<bool>>| {
        for (o, x) in m.old_to_new.iter().enumerate() {
            if x.is_some() {
                ot[f][o] = true;
            }
        }
        for (n, x) in m.new_to_old.iter().enumerate() {
            if x.is_some() {
                nt[g][n] = true;
            }
        }
    };
    for (&(f, g), m) in &ms {
        refresh(m, f, g, &mut old_taken, &mut new_taken);
    }

    let pair_moved = |f: usize, o: usize, g: usize, n: usize, kind: MatchKind,
                          ms: &mut BTreeMap<(usize, usize), Matching>,
                          ot: &mut Vec<Vec<bool>>,
                          nt: &mut Vec<Vec<bool>>| {
        let m = ms.entry((f, g)).or_insert_with(|| Matching::new(olds[f].len(), news[g].len()));
        m.blocked_old = ot[f].clone();
        m.blocked_new = nt[g].clone();
        m.blocked_old[o] = false;
        m.blocked_new[n] = false;
        if kind == MatchKind::Exact {
            pair_exact(olds[f], news[g], o, n, m);
        } else {
            m.pair(o, n, kind);
            match_container(olds[f], news[g], Some(o), Some(n), m);
        }
        m.blocked_old.clear();
        m.blocked_new.clear();
        refresh(m, f, g, ot, nt);
    };

    let free_old = |ot: &Vec<Vec<bool>>| -> Vec<(usize, usize)> {
        let mut v = Vec::new();
        for (f, t) in ot.iter().enumerate() {
            v.extend(t.iter().enumerate().filter(|(_, &x)| !x).map(|(o, _)| (f, o)));
        }
        v
    };
    let free_new = |nt: &Vec<Vec<bool>>| -> Vec<(usize, usize)> {
        let mut v = Vec::new();
        for (g, t) in nt.iter().enumerate() {
            v.extend(t.iter().enumerate().filter(|(_, &x)| !x).map(|(n, _)| (g, n)));
        }
        v
    };

    // Content hash, then shape: old anchors in preorder so a moved subtree
    // pairs at its root before its descendants are considered.
    for exact in [true, false] {
        let key = |a: &Anchor| -> Vec<u8> {
            if exact { a.content_hash.to_vec() } else { a.shape_hash.to_le_bytes().to_vec() }
        };
        let mut by_key: HashMap<Vec<u8>, VecDeque<(usize, usize)>> = HashMap::new();
        for (g, n) in free_new(&new_taken) {
            by_key.entry(key(&news[g].anchors[n])).or_default().push_back((g, n));
        }
        for (f, o) in free_old(&old_taken) {
            if old_taken[f][o] {
                continue;
            }
            let Some(q) = by_key.get_mut(&key(&olds[f].anchors[o])) else { continue };
            while let Some((g, n)) = q.pop_front() {
                if new_taken[g][n] {
                    continue;
                }
                let kind = if exact { MatchKind::Exact } else { MatchKind::Shape };
                pair_moved(f, o, g, n, kind, &mut ms, &mut old_taken, &mut new_taken);
                break;
            }
        }
    }

    // Similarity, same kind.
    let (fo, fnw) = (free_old(&old_taken), free_new(&new_taken));
    if fo.len().saturating_mul(fnw.len()) <= MAX_SIMILARITY_PAIRS {
        type Slot = (usize, usize);
        let mut cands: Vec<(f64, Slot, Slot)> = Vec::new();
        for &(f, o) in &fo {
            for &(g, n) in &fnw {
                let (a, b) = (&olds[f].anchors[o], &news[g].anchors[n]);
                if a.kind == b.kind {
                    let sc = similarity(a, b);
                    if sc >= SIMILARITY_THRESHOLD {
                        cands.push((sc, (f, o), (g, n)));
                    }
                }
            }
        }
        cands.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));
        for (_, (f, o), (g, n)) in cands {
            if !old_taken[f][o] && !new_taken[g][n] {
                pair_moved(f, o, g, n, MatchKind::Similar, &mut ms, &mut old_taken, &mut new_taken);
            }
        }
    }

    let mut new_to_old: Vec<Vec<Option<(usize, usize, MatchKind)>>> =
        news.iter().map(|t| vec![None; t.len()]).collect();
    for (&(f, g), m) in &ms {
        for (n, x) in m.new_to_old.iter().enumerate() {
            if let Some((o, kind)) = *x {
                new_to_old[g][n] = Some((f, o, kind));
            }
        }
    }
    ChangeMatching { new_to_old }
}

/// NodeIds for every new file of a change. `old_ids[f]` are the ids of old
/// file `f` (empty when absent); unmatched anchors get fresh ids.
pub fn assign_change_ids(
    old_ids: &[&[NodeId]],
    cm: &ChangeMatching,
    mut alloc: impl FnMut() -> NodeId,
) -> Vec<Vec<NodeId>> {
    cm.new_to_old
        .iter()
        .map(|file| {
            file.iter()
                .map(|x| match x {
                    Some((f, o, _)) => old_ids[*f][*o],
                    None => alloc(),
                })
                .collect()
        })
        .collect()
}

fn match_container(
    old: &AnchorTree,
    new: &AnchorTree,
    op: Option<usize>,
    np: Option<usize>,
    m: &mut Matching,
) {
    let free_old = |m: &Matching| -> Vec<usize> {
        old.children_of(op).iter().copied().filter(|&o| m.old_free(o)).collect()
    };
    let free_new = |m: &Matching| -> Vec<usize> {
        new.children_of(np).iter().copied().filter(|&n| m.new_free(n)).collect()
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
        if m.old_free(o) && m.new_free(n) {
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
    let all_free = oc.iter().all(|&a| m.old_free(a)) && nc.iter().all(|&b| m.new_free(b));
    if same_shape && all_free {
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

/// The anchor's own text, child anchors shown as `…`.
fn own_text(a: &Anchor) -> String {
    let mut s = String::new();
    for item in &a.own {
        match item {
            OwnItem::Token { leading, text, .. } => {
                s.push_str(leading);
                s.push_str(text);
            }
            OwnItem::Child(_) => s.push('…'),
        }
    }
    s
}

/// Line hunks between two anchors' own text (used for error regions).
pub fn text_hunks(old: &Anchor, new: &Anchor) -> Vec<TextHunk> {
    use similar::{DiffOp, TextDiff};
    let (a, b) = (own_text(old), own_text(new));
    let diff = TextDiff::from_lines(&a, &b);
    let (ol, nl): (Vec<&str>, Vec<&str>) = (diff.old_slices().to_vec(), diff.new_slices().to_vec());
    let mut out = Vec::new();
    for op in diff.ops() {
        let (or, nr) = match *op {
            DiffOp::Equal { .. } => continue,
            DiffOp::Delete { old_index, old_len, new_index } => (old_index..old_index + old_len, new_index..new_index),
            DiffOp::Insert { old_index, new_index, new_len } => (old_index..old_index, new_index..new_index + new_len),
            DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                (old_index..old_index + old_len, new_index..new_index + new_len)
            }
        };
        out.push(TextHunk {
            old_text: ol[or.clone()].concat(),
            new_text: nl[nr.clone()].concat(),
            old: or.start as u32..or.end as u32,
            new: nr.start as u32..nr.end as u32,
        });
    }
    out
}

/// Indices (into `seq`) of a longest strictly increasing subsequence.
fn lis(seq: &[usize]) -> HashSet<usize> {
    let mut tails: Vec<usize> = Vec::new(); // indices into seq
    let mut prev: Vec<Option<usize>> = vec![None; seq.len()];
    for i in 0..seq.len() {
        let pos = tails.partition_point(|&t| seq[t] < seq[i]);
        prev[i] = pos.checked_sub(1).map(|p| tails[p]);
        if pos == tails.len() {
            tails.push(i);
        } else {
            tails[pos] = i;
        }
    }
    let mut out = HashSet::new();
    let mut cur = tails.last().copied();
    while let Some(i) = cur {
        out.insert(i);
        cur = prev[i];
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

    // Previous sibling's id in the new tree.
    let after_of = |n: usize| -> Option<NodeId> {
        let siblings = new.children_of(new.anchors[n].parent);
        let pos = siblings.iter().position(|&s| s == n).unwrap_or(0);
        pos.checked_sub(1).map(|i| new_ids[siblings[i]])
    };

    // Moved: parent changed, or reordered within the same parent (not on the
    // longest run of siblings that kept their relative order). A trivia-only
    // update of a moved anchor is folded into the Move.
    let mut moved: HashSet<NodeId> = HashSet::new();
    let mut containers: Vec<Option<usize>> = vec![None];
    containers.extend((0..new.len()).map(Some));
    for np in containers {
        let parent_id = np.map(|p| new_ids[p]);
        let mut stay: Vec<(NodeId, usize)> = Vec::new();
        for &c in new.children_of(np) {
            let id = new_ids[c];
            let Some(&o) = old_index.get(&id) else { continue };
            let old_parent = old.anchors[o].parent;
            if old_parent.map(|p| old_ids[p]) != parent_id {
                moved.insert(id);
                continue;
            }
            let pos = old.children_of(old_parent).iter().position(|&s| s == o).unwrap_or(0);
            stay.push((id, pos));
        }
        let seq: Vec<usize> = stay.iter().map(|x| x.1).collect();
        let keep = lis(&seq);
        for (i, (id, _)) in stay.iter().enumerate() {
            if !keep.contains(&i) {
                moved.insert(*id);
            }
        }
    }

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
                out.push(Edit::Insert { id, parent: parent_id, after: after_of(n) });
            }
            continue;
        };
        out.extend(pair_edits(id, &old.anchors[o], new, n, moved.contains(&id)));
        if moved.contains(&id) {
            out.push(Edit::Move { id, new_parent: parent_id, after: after_of(n), new_path: None });
        }
    }
    out
}

/// Rename/Update/Opaque edits between an old anchor `a` and new anchor
/// `new.anchors[n]` that share `id`. `moved`: the anchor also gets a `Move`,
/// which absorbs a trivia-only update.
pub fn pair_edits(id: NodeId, a: &Anchor, new: &AnchorTree, n: usize, moved: bool) -> Vec<Edit> {
    let b = &new.anchors[n];
    let mut out = Vec::new();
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
        if a.error || b.error {
            if !trivia_only {
                out.push(Edit::Opaque { id, text_hunks: text_hunks(a, b) });
            } else if !moved {
                out.push(Edit::Update { id, tokens: Vec::new(), trivia_only });
            }
        } else if !(rename_only || trivia_only && moved) {
            out.push(Edit::Update { id, tokens, trivia_only });
        }
    }
    out
}
