//! Change-wide three-way merge over anchors (spec §4.3).
//!
//! Anchors are aligned by `NodeId` across base / ours / theirs and across
//! files. Each anchor's own item sequence (tokens and child slots) and each
//! file root's sequence is merged with diff3; the merged files are rendered by
//! concatenating the items, so the output is exact without a printer.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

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
/// With conflicts, `text` holds ours' side in each region (the view).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MergedText {
    pub text: String,
    pub ids: Vec<NodeId>,
    /// Anchor kind per entry of `ids`.
    pub kinds: Vec<String>,
    /// Conflict regions, sorted by position.
    pub regions: Vec<ConflictRegion>,
}

/// One conflict in a merged file.
#[derive(Debug, Clone, PartialEq)]
pub struct ConflictRegion {
    /// The anchor in conflict (`None`: the whole file).
    pub id: Option<NodeId>,
    /// Byte range of ours' side in `MergedText.text` (empty when ours deleted it).
    pub start: u32,
    pub end: u32,
    /// Each side's text; `None` = absent there.
    pub base: Option<String>,
    pub ours: Option<String>,
    pub theirs: Option<String>,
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

#[derive(Clone)]
struct AnchorInfo {
    kind: String,
    content: [u8; 32],
    parent: Container,
    path: usize,
}

#[derive(Default, Clone)]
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
///
/// Conflicts leave ours' side in the merged text (the "view") and are
/// reported as regions of it, with each side's text.
pub fn merge_change(files: &[MergeInput]) -> MergeResult {
    let base = index(files, |f| f.base);
    let ours = index(files, |f| f.ours);
    let theirs = index(files, |f| f.theirs);
    let mut conflicts: BTreeMap<Container, ConflictKind> = BTreeMap::new();
    let mut whole: BTreeSet<usize> = BTreeSet::new();

    // Delete/modify: an anchor gone on one side that the other changed or
    // moved. The deleting side gets the base version back at its base place,
    // so the merge keeps the other side's version; the region shows both.
    let depth = |mut c: Container| {
        let mut d = 0;
        while let Container::Anchor(id) = c {
            d += 1;
            c = base.anchors.get(&id).map_or(Container::Root(0), |a| a.parent);
        }
        d
    };
    let mut dm: Vec<NodeId> = base
        .anchors
        .iter()
        .filter(|(id, b)| match (ours.anchors.get(id), theirs.anchors.get(id)) {
            (Some(k), None) | (None, Some(k)) => k.content != b.content || k.parent != b.parent,
            _ => false,
        })
        .map(|(id, _)| *id)
        .collect();
    dm.sort_by_key(|id| (depth(Container::Anchor(*id)), *id));
    let (mut po, mut pt) = (ours.clone(), theirs.clone());
    let mut ours_deleted: HashSet<NodeId> = HashSet::new();
    for id in dm {
        conflicts.insert(Container::Anchor(id), ConflictKind::DeleteModify);
        let b = &base.anchors[&id];
        let ours_del = !ours.anchors.contains_key(&id);
        if ours_del {
            ours_deleted.insert(id);
        }
        let deleter = if ours_del { &mut po } else { &mut pt };
        if deleter.anchors.contains_key(&id) {
            continue; // restored with an enclosing anchor
        }
        let (Some(bitems), Some(pitems)) = (base.items.get(&b.parent), deleter.items.get(&b.parent)) else {
            whole.insert(b.path);
            continue;
        };
        let k = bitems.iter().position(|i| *i == Item::Child(id)).unwrap_or(0);
        let m = matches(bitems, pitems);
        let at = (0..k).rev().find_map(|j| m[j]).map_or(0, |x| x + 1);
        deleter.items.get_mut(&b.parent).expect("checked").insert(at, Item::Child(id));
        copy_subtree(&base, deleter, id);
    }

    // Move/move: both sides moved the anchor to different containers.
    for (id, b) in &base.anchors {
        if let (Some(o), Some(t)) = (ours.anchors.get(id), theirs.anchors.get(id)) {
            if o.parent != b.parent && t.parent != b.parent && o.parent != t.parent {
                conflicts.insert(Container::Anchor(*id), ConflictKind::MoveMove);
            }
        }
    }

    // Merged items per container.
    let mut merged: HashMap<Container, Vec<Item>> = HashMap::new();
    let containers: BTreeSet<Container> =
        base.items.keys().chain(po.items.keys()).chain(pt.items.keys()).copied().collect();
    let empty: Vec<Item> = Vec::new();
    for c in containers {
        let (b, o, t) = (base.items.get(&c), po.items.get(&c), pt.items.get(&c));
        let items = match (c, b, o, t) {
            // Roots: an absent file is an empty sequence.
            (Container::Root(_), ..) => diff3(b.unwrap_or(&empty), o.unwrap_or(&empty), t.unwrap_or(&empty)),
            (_, Some(b), Some(o), Some(t)) => diff3(b, o, t),
            (_, _, Some(o), _) => Some(o.clone()),
            (_, _, None, Some(t)) => Some(t.clone()),
            (_, _, None, None) => continue,
        };
        match items {
            Some(items) => {
                merged.insert(c, items);
            }
            None => {
                conflicts.entry(c).or_insert(ConflictKind::Content);
                if let Container::Root(f) = c {
                    whole.insert(f);
                }
                merged.insert(c, o.cloned().unwrap_or_default());
            }
        }
    }

    // Anchors shown as ours' version in the view.
    let frozen: HashSet<NodeId> = conflicts
        .keys()
        .filter_map(|c| match c {
            Container::Anchor(id) if !ours_deleted.contains(id) => Some(*id),
            _ => None,
        })
        .collect();

    let sides = Sides { base: &base, ours: &ours, theirs: &theirs };
    let mut rendered: Vec<Option<MergedText>>;
    loop {
        let mut r = Renderer {
            merged: &merged,
            sides,
            frozen: &frozen,
            ours_deleted: &ours_deleted,
            placed: HashMap::new(),
            covered: HashSet::new(),
            dups: BTreeSet::new(),
        };
        rendered = (0..files.len()).map(|f| r.file(f, whole.contains(&f))).collect();
        for id in &r.dups {
            conflicts.entry(Container::Anchor(*id)).or_insert(ConflictKind::MoveMove);
        }
        // A conflict on an anchor that ended up nowhere in the view becomes
        // a whole-file conflict.
        let mut grew = false;
        for c in conflicts.keys() {
            let Container::Anchor(id) = c else { continue };
            if r.placed.contains_key(id) || r.covered.contains(id) {
                continue;
            }
            let f = sides.any(id).map_or(0, |a| a.path);
            grew |= whole.insert(f);
        }

        if !grew {
            // A whole-file region replaces the anchor conflicts folded into it.
            for &f in &whole {
                let kind = conflicts
                    .iter()
                    .find(|(c, _)| matches!(c, Container::Anchor(id) if sides.any(id).is_some_and(|a| a.path == f)))
                    .map_or(ConflictKind::Content, |(_, k)| *k);
                conflicts.entry(Container::Root(f)).or_insert(kind);
            }
            // Conflicts nested in another conflict's region are part of it.
            conflicts.retain(|c, _| match c {
                Container::Anchor(id) => r.placed.contains_key(id) || !r.covered.contains(id),
                Container::Root(_) => true,
            });
            for (f, text) in rendered.iter_mut().enumerate() {
                if let Some(t) = text {
                    if !whole.contains(&f) {
                        t.regions.retain(|reg| reg.id.is_none_or(|id| conflicts.contains_key(&Container::Anchor(id))));
                        for id in &r.dups {
                            if let Some(&(file, start, end)) = r.placed.get(id) {
                                if file == f && !t.regions.iter().any(|x| x.id == Some(*id)) {
                                    t.regions.push(r.region(*id, start, end, &t.text));
                                }
                            }
                        }
                        t.regions.sort_by_key(|x| (x.start, x.end));
                    }
                }
            }
            break;
        }
    }

    let path_of = |c: &Container| -> usize {
        match c {
            Container::Root(f) => *f,
            Container::Anchor(id) => sides.any(id).map_or(0, |a| a.path),
        }
    };
    let conflicts = conflicts
        .into_iter()
        .map(|(c, kind)| MergeConflict {
            path: files[path_of(&c)].path.to_string(),
            id: match c {
                Container::Anchor(id) => Some(id),
                Container::Root(_) => None,
            },
            kind,
        })
        .collect();
    let files = files.iter().zip(rendered).map(|(f, t)| (f.path.to_string(), t)).collect();
    MergeResult { files, conflicts }
}

/// Copy anchor `id` and its subtree from `src` into `dst` where missing.
fn copy_subtree(src: &SideIndex, dst: &mut SideIndex, id: NodeId) {
    let mut stack = vec![id];
    while let Some(x) = stack.pop() {
        if dst.anchors.contains_key(&x) && x != id {
            continue;
        }
        let Some(info) = src.anchors.get(&x) else { continue };
        dst.anchors.insert(x, info.clone());
        let items = src.items.get(&Container::Anchor(x)).cloned().unwrap_or_default();
        stack.extend(items.iter().filter_map(|i| match i {
            Item::Child(c) => Some(*c),
            _ => None,
        }));
        dst.items.insert(Container::Anchor(x), items);
    }
}

#[derive(Clone, Copy)]
struct Sides<'a> {
    base: &'a SideIndex,
    ours: &'a SideIndex,
    theirs: &'a SideIndex,
}

impl<'a> Sides<'a> {
    fn any(&self, id: &NodeId) -> Option<&'a AnchorInfo> {
        self.ours.anchors.get(id).or(self.theirs.anchors.get(id)).or(self.base.anchors.get(id))
    }
}

/// Text of a container on one side, pushing its anchors' ids and kinds.
fn render_side(side: &SideIndex, c: Container, out: &mut String, ids: &mut Vec<(NodeId, String)>) {
    let Some(items) = side.items.get(&c) else { return };
    for item in items {
        match item {
            Item::Token { leading, text, .. } => {
                out.push_str(leading);
                out.push_str(text);
            }
            Item::Child(id) => {
                ids.push((*id, side.anchors.get(id).map(|a| a.kind.clone()).unwrap_or_default()));
                render_side(side, Container::Anchor(*id), out, ids);
            }
        }
    }
}

fn side_text(side: &SideIndex, c: Container) -> Option<String> {
    let present = match c {
        Container::Anchor(id) => side.anchors.contains_key(&id),
        Container::Root(_) => side.items.contains_key(&c),
    };
    present.then(|| {
        let mut s = String::new();
        if let Container::Anchor(id) = c {
            // An anchor's own text starts with its first token, as in the file.
            render_side(side, Container::Anchor(id), &mut s, &mut Vec::new());
        } else {
            render_side(side, c, &mut s, &mut Vec::new());
        }
        s
    })
}

struct Renderer<'a> {
    merged: &'a HashMap<Container, Vec<Item>>,
    sides: Sides<'a>,
    frozen: &'a HashSet<NodeId>,
    ours_deleted: &'a HashSet<NodeId>,
    /// First placement of each id: (file, start, end) in the view.
    placed: HashMap<NodeId, (usize, usize, usize)>,
    /// Ids rendered inside a frozen (ours) region.
    covered: HashSet<NodeId>,
    /// Ids placed more than once (dropped after the first).
    dups: BTreeSet<NodeId>,
}

impl Renderer<'_> {
    fn file(&mut self, f: usize, whole: bool) -> Option<MergedText> {
        let root = Container::Root(f);
        let mut t = MergedText::default();
        if whole {
            let mut ids = Vec::new();
            render_side(self.sides.ours, root, &mut t.text, &mut ids);
            for (id, kind) in ids {
                self.covered.insert(id);
                t.ids.push(id);
                t.kinds.push(kind);
            }
            t.regions.push(ConflictRegion {
                id: None,
                start: 0,
                end: t.text.len() as u32,
                base: side_text(self.sides.base, root),
                ours: side_text(self.sides.ours, root),
                theirs: side_text(self.sides.theirs, root),
            });
            return Some(t);
        }
        let items = self.merged.get(&root).cloned().unwrap_or_default();
        if items.is_empty() {
            return None;
        }
        self.items(f, &items, &mut t);
        Some(t)
    }

    fn items(&mut self, f: usize, items: &[Item], t: &mut MergedText) {
        for item in items {
            match item {
                Item::Token { leading, text, .. } => {
                    t.text.push_str(leading);
                    t.text.push_str(text);
                }
                Item::Child(id) => {
                    if self.placed.contains_key(id) || self.covered.contains(id) {
                        self.dups.insert(*id);
                        continue;
                    }
                    let start = t.text.len();
                    if self.ours_deleted.contains(id) {
                        let mut inner = Vec::new();
                        render_side(self.sides.theirs, Container::Anchor(*id), &mut String::new(), &mut inner);
                        self.covered.extend(inner.into_iter().map(|(x, _)| x));
                        self.placed.insert(*id, (f, start, start));
                        t.regions.push(self.region(*id, start, start, &t.text));
                        continue;
                    }
                    if self.frozen.contains(id) {
                        let mut ids = vec![(*id, self.sides.ours.anchors.get(id).map(|a| a.kind.clone()).unwrap_or_default())];
                        render_side(self.sides.ours, Container::Anchor(*id), &mut t.text, &mut ids);
                        for (x, kind) in ids {
                            if x != *id {
                                self.covered.insert(x);
                            }
                            t.ids.push(x);
                            t.kinds.push(kind);
                        }
                        let end = t.text.len();
                        self.placed.insert(*id, (f, start, end));
                        t.regions.push(self.region(*id, start, end, &t.text));
                        continue;
                    }
                    t.ids.push(*id);
                    t.kinds.push(self.sides.any(id).map(|a| a.kind.clone()).unwrap_or_default());
                    if let Some(child) = self.merged.get(&Container::Anchor(*id)) {
                        let child = child.clone();
                        self.items(f, &child, t);
                    }
                    self.placed.insert(*id, (f, start, t.text.len()));
                }
            }
        }
    }

    fn region(&self, id: NodeId, start: usize, end: usize, text: &str) -> ConflictRegion {
        let c = Container::Anchor(id);
        ConflictRegion {
            id: Some(id),
            start: start as u32,
            end: end as u32,
            base: side_text(self.sides.base, c),
            ours: (!self.ours_deleted.contains(&id)).then(|| text[start..end].to_string()),
            theirs: side_text(self.sides.theirs, c),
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

/// Line-level diff3 of text files. Conflicting hunks keep ours' lines in the
/// text and are reported as regions (with `id: None`).
pub fn merge_lines(base: &str, ours: &str, theirs: &str) -> MergedText {
    fn split(s: &str) -> Vec<&str> {
        s.split_inclusive('\n').collect()
    }
    let (b, o, t) = (split(base), split(ours), split(theirs));
    let lcs = |x: &[&str], y: &[&str]| -> Vec<Option<usize>> {
        let mut out = vec![None; x.len()];
        for op in capture_diff_slices(Algorithm::Myers, x, y) {
            if let DiffOp::Equal { old_index, new_index, len } = op {
                for k in 0..len {
                    out[old_index + k] = Some(new_index + k);
                }
            }
        }
        out
    };
    let (mo, mt) = (lcs(&b, &o), lcs(&b, &t));
    let mut out = MergedText::default();
    let (mut i, mut oi, mut ti) = (0, 0, 0);
    loop {
        let stable = (i..b.len()).find_map(|j| Some((j, mo[j]?, mt[j]?)));
        let (bj, oj, tj) = stable.unwrap_or((b.len(), o.len(), t.len()));
        let (cb, co, ct) = (&b[i..bj], &o[oi..oj], &t[ti..tj]);
        let pick = if co == cb {
            Some(ct)
        } else if ct == cb || co == ct {
            Some(co)
        } else {
            None
        };
        match pick {
            Some(lines) => lines.iter().for_each(|l| out.text.push_str(l)),
            None => {
                let start = out.text.len() as u32;
                co.iter().for_each(|l| out.text.push_str(l));
                out.regions.push(ConflictRegion {
                    id: None,
                    start,
                    end: out.text.len() as u32,
                    base: Some(cb.concat()),
                    ours: Some(co.concat()),
                    theirs: Some(ct.concat()),
                });
            }
        }
        let Some(_) = stable else { break };
        out.text.push_str(b[bj]);
        (i, oi, ti) = (bj + 1, oj + 1, tj + 1);
    }
    out
}
