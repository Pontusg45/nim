//! Blame and history from stored edits (spec §4.4).

use crate::error::{Error, Result};
use crate::hash::Hash;
use crate::identity::{attach, carry_change, IdAlloc};
use crate::object::{EditsObject, Object};
use crate::repo::Repo;
use nimt_core::anchor::{anchor_tree, line_owners, AnchorTree};
use nimt_core::format::AstFile;
use nimt_core::{parser, Language};
use nimt_diff::anchor::{Edit, NodeId};
use std::collections::{HashMap, HashSet};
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
    /// The name is borrowed from a child (a wrapper like `export function f`).
    pub borrowed_name: bool,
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
        let bytes = self.read_view(Some(*rev), path)?.ok_or_else(|| Error::PathNotFound(path.to_string()))?;
        let (ast, tree) = parse_cst(path, &bytes)?;
        let map = self.identities(rev)?;
        let entries = map.get(path).ok_or_else(|| Error::NotStructural(path.to_string()))?;
        let ids = attach(&tree, entries).ok_or_else(|| Error::IdentityMismatch(path.to_string()))?;
        Ok(FileAnchors::new(&ast, tree, ids))
    }

    /// Anchors of unsaved/working-copy `bytes` for `path`, with HEAD's
    /// NodeIds carried over by the matcher. Also returns the ids that exist
    /// at HEAD (the others are uncommitted).
    pub fn working_anchors(&self, path: &str, bytes: &[u8]) -> Result<(FileAnchors, HashSet<NodeId>)> {
        let head = self.head_anchors(path)?;
        working_anchors_from(path, bytes, head.as_ref())
    }

    /// `path`'s anchors and bytes at HEAD; `None` when there is no HEAD or
    /// the file is absent or not structural there.
    pub fn head_anchors(&self, path: &str) -> Result<Option<(FileAnchors, Vec<u8>)>> {
        let Some(h) = self.head()? else { return Ok(None) };
        match self.anchors(&h, path) {
            Ok(fa) => Ok(self.read_view(Some(h), path)?.map(|b| (fa, b))),
            Err(Error::PathNotFound(_) | Error::NotStructural(_) | Error::IdentityMismatch(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// For each id, the newest change at or before `rev` that changed its
    /// content. Ids still unresolved at a root are blamed on it. At a merge,
    /// an id whose anchor object equals the second parent's came from there
    /// and is followed into it; other ids follow the first parent.
    /// The value's `usize` is the change's distance from `rev`.
    pub fn last_touched(
        &self,
        rev: &Hash,
        ids: impl IntoIterator<Item = NodeId>,
        opts: HistoryOptions,
    ) -> Result<HashMap<NodeId, (usize, Hash)>> {
        let mut out = HashMap::new();
        let mut queue: Vec<(Hash, HashSet<NodeId>, usize)> = vec![(*rev, ids.into_iter().collect(), 0)];
        while let Some((cur, mut pending, step)) = queue.pop() {
            if pending.is_empty() {
                continue;
            }
            let c = self.change(&cur)?;
            let Some(&parent) = c.parents.first() else {
                out.extend(pending.drain().map(|id| (id, (step, cur))));
                continue;
            };
            let mut via_second: HashSet<NodeId> = HashSet::new();
            let mut objects: Option<(HashMap<NodeId, Hash>, HashMap<NodeId, Hash>)> = None;
            for f in self.edits(&cur)?.files {
                for e in &f.edits {
                    let id = e.id();
                    if !touches(e, opts) || !pending.remove(&id) {
                        continue;
                    }
                    if let Some(&second) = c.parents.get(1) {
                        if objects.is_none() {
                            objects = Some((self.anchor_objects(&cur)?, self.anchor_objects(&second)?));
                        }
                        let (here, there) = objects.as_ref().expect("set above");
                        if here.get(&id).is_some_and(|o| there.get(&id) == Some(o)) {
                            via_second.insert(id);
                            continue;
                        }
                    }
                    out.insert(id, (step, cur));
                }
            }
            if let Some(&second) = c.parents.get(1) {
                queue.push((second, via_second, step + 1));
            }
            queue.push((parent, pending, step + 1));
        }
        Ok(out)
    }

    /// Anchor id → object hash for every anchor at `rev`.
    pub(crate) fn anchor_objects(&self, rev: &Hash) -> Result<HashMap<NodeId, Hash>> {
        Ok(self.identities(rev)?.values().flat_map(|v| v.iter()).map(|e| (e.id, e.object)).collect())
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

/// One change in an anchor's history.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    pub change: Hash,
    /// Edits on the anchor or its descendants, with the file they apply to.
    /// The change that created the anchor lists only its `Insert` (or, for a
    /// root change, nothing).
    pub edits: Vec<(String, Edit)>,
}

/// Parse `bytes` as a lossless CST file.
pub(crate) fn parse_cst(path: &str, bytes: &[u8]) -> Result<(AstFile, AnchorTree)> {
    let not_cst = || Error::NotStructural(path.to_string());
    let lang = Language::detect(Path::new(path)).ok_or_else(not_cst)?;
    let text = std::str::from_utf8(bytes).map_err(|_| not_cst())?;
    let ast = parser::parse(text, lang).map_err(|_| not_cst())?;
    if !ast.lossless {
        return Err(not_cst());
    }
    let tree = anchor_tree(&ast);
    Ok((ast, tree))
}

/// `Repo::working_anchors` with HEAD's anchors (`Repo::head_anchors`) given.
pub fn working_anchors_from(
    path: &str,
    bytes: &[u8],
    head: Option<&(FileAnchors, Vec<u8>)>,
) -> Result<(FileAnchors, HashSet<NodeId>)> {
    let (ast, tree) = parse_cst(path, bytes)?;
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
    Ok((FileAnchors::new(&ast, tree, ids), committed))
}

impl FileAnchors {
    pub(crate) fn new(ast: &AstFile, tree: AnchorTree, ids: Vec<NodeId>) -> FileAnchors {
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
        FileAnchors { anchors, lines, tree }
    }

    /// Innermost anchor whose span contains byte `offset` (or ends at it).
    pub fn at_offset(&self, offset: usize) -> Option<usize> {
        let o = offset as u32;
        let innermost = |hit: &dyn Fn((u32, u32)) -> bool| {
            (0..self.anchors.len()).filter(|&i| hit(self.anchors[i].span)).max_by_key(|&i| (self.depth(i), i))
        };
        // A cursor right after an anchor's last character still points at it.
        innermost(&|(s, e)| s <= o && o < e).or_else(|| innermost(&|(_, e)| e == o))
    }

    /// Dotted name of anchor `i`: the names of its named ancestors and itself.
    /// A wrapper's borrowed name (`export function f`) is skipped, so the
    /// wrapper and the declaration share one name.
    pub fn qualified_name(&self, i: usize) -> Option<String> {
        let mut parts: Vec<&str> = vec![self.anchors[i].name.as_deref()?];
        let mut cur = self.anchors[i].parent;
        while let Some(a) = cur {
            if let (Some(n), false) = (&self.anchors[a].name, self.anchors[a].borrowed_name) {
                parts.push(n);
            }
            cur = self.anchors[a].parent;
        }
        parts.reverse();
        Some(parts.join("."))
    }

    /// Index of the anchor `symbol` names: a dotted name (`Foo.bar`) or
    /// `:N`, the innermost anchor owning 1-based line N.
    pub fn resolve(&self, symbol: &str) -> Result<usize> {
        let unknown = || Error::UnknownSymbol(symbol.to_string());
        if let Some(n) = symbol.strip_prefix(':') {
            let n: usize = n.parse().map_err(|_| unknown())?;
            let owners = n.checked_sub(1).and_then(|l| self.lines.get(l)).ok_or_else(unknown)?;
            // Preorder: the deepest owner is the innermost.
            return owners.iter().copied().max_by_key(|&a| (self.depth(a), a)).ok_or_else(unknown);
        }
        let hits: Vec<usize> =
            (0..self.anchors.len()).filter(|&i| self.qualified_name(i).as_deref() == Some(symbol)).collect();
        // A wrapper and the declaration it wraps share a name: keep the outermost.
        let outer: Vec<usize> =
            hits.iter().copied().filter(|&i| !self.ancestors(i).any(|a| hits.contains(&a))).collect();
        match outer.as_slice() {
            [] => Err(unknown()),
            [one] => Ok(*one),
            many => Err(Error::AmbiguousSymbol {
                symbol: symbol.to_string(),
                candidates: many
                    .iter()
                    .map(|&i| format!("{} at byte {}", self.anchors[i].kind, self.anchors[i].span.0))
                    .collect::<Vec<_>>()
                    .join(", "),
            }),
        }
    }

    fn ancestors(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.anchors[i].parent, |&a| self.anchors[a].parent)
    }

    fn depth(&self, i: usize) -> usize {
        self.ancestors(i).count()
    }
}

impl Repo {
    /// Changes (newest first) that touched anchor `id` or anything inside
    /// it, from its creation up to `rev`. Along first parents; at a merge
    /// whose edits touch the anchor, the second parent's own changes to it
    /// are listed too (before the merge), and the merge itself is left out
    /// when the anchor came over from the second parent unchanged.
    pub fn history(&self, rev: &Hash, id: NodeId, opts: HistoryOptions) -> Result<Vec<HistoryEntry>> {
        let first = self.history_first_parent(rev, id, opts)?;
        let mut out = Vec::new();
        for entry in first {
            let c = self.change(&entry.change)?;
            let (Some(&p1), Some(&p2)) = (c.parents.first(), c.parents.get(1)) else {
                out.push(entry);
                continue;
            };
            let there = self.anchor_objects(&p2)?;
            let Some(obj2) = there.get(&id) else {
                out.push(entry);
                continue;
            };
            if self.anchor_objects(&entry.change)?.get(&id) != Some(obj2) {
                out.push(entry);
            }
            let theirs_only = self.only_in(&p2, &p1)?;
            out.extend(self.history(&p2, id, opts)?.into_iter().filter(|e| theirs_only.contains(&e.change)));
        }
        Ok(out)
    }

    /// Generation number: 1 + the largest parent generation (roots are 1).
    /// A change's ancestors all have smaller generations. Memoised per repo.
    pub fn generation(&self, h: &Hash) -> Result<u32> {
        if let Some(g) = self.generations.lock().unwrap_or_else(|e| e.into_inner()).get(h) {
            return Ok(*g);
        }
        // Iterative post-order over the unknown part of the DAG.
        let mut stack: Vec<(Hash, bool)> = vec![(*h, false)];
        while let Some((x, expanded)) = stack.pop() {
            let known = |y: &Hash| self.generations.lock().unwrap_or_else(|e| e.into_inner()).get(y).copied();
            if known(&x).is_some() {
                continue;
            }
            let parents = self.change(&x)?.parents;
            if expanded {
                let g = parents.iter().map(|p| known(p).unwrap_or(0)).max().unwrap_or(0) + 1;
                self.generations.lock().unwrap_or_else(|e| e.into_inner()).insert(x, g);
            } else {
                stack.push((x, true));
                stack.extend(parents.into_iter().filter(|p| known(p).is_none()).map(|p| (p, false)));
            }
        }
        Ok(self.generations.lock().unwrap_or_else(|e| e.into_inner())[h])
    }

    /// Changes reachable from `a` but not from `b` (`git rev-list a ^b`):
    /// a highest-generation-first walk from both that stops once only `b`'s side is left,
    /// so the cost is the diverged region, not the whole history.
    pub fn only_in(&self, a: &Hash, b: &Hash) -> Result<HashSet<Hash>> {
        use std::collections::{BinaryHeap, HashMap};
        const A: u8 = 1;
        const B: u8 = 2;
        let mut flags: HashMap<Hash, u8> = HashMap::new();
        let mut heap: BinaryHeap<(i64, Hash)> = BinaryHeap::new();
        for (h, f) in [(*a, A), (*b, B)] {
            *flags.entry(h).or_default() |= f;
            heap.push((self.generation(&h)? as i64, h));
        }
        // Flags each change had when its parents were last updated.
        let mut done: HashMap<Hash, u8> = HashMap::new();
        while let Some((_, h)) = heap.pop() {
            // Done when nothing still queued can reach a change only `a` has.
            if heap.iter().chain(std::iter::once(&(0, h))).all(|(_, q)| flags[q] & B != 0) {
                break;
            }
            let f = flags[&h];
            if done.get(&h) == Some(&f) {
                continue;
            }
            done.insert(h, f);
            for p in self.change(&h)?.parents {
                let pf = flags.entry(p).or_default();
                if *pf | f != *pf {
                    *pf |= f;
                    heap.push((self.generation(&p)? as i64, p));
                }
            }
        }
        Ok(flags.into_iter().filter(|(_, f)| *f == A).map(|(h, _)| h).collect())
    }

    fn history_first_parent(&self, rev: &Hash, id: NodeId, opts: HistoryOptions) -> Result<Vec<HistoryEntry>> {
        // Walk back to the creating change (or the root).
        let mut chain: Vec<(Hash, EditsObject)> = Vec::new();
        let mut cur = *rev;
        let mut created_at_root = false;
        loop {
            let c = self.change(&cur)?;
            let edits = self.edits(&cur)?;
            let created = edits.files.iter().any(|f| f.edits.iter().any(|e| matches!(e, Edit::Insert { id: x, .. } if *x == id)));
            chain.push((cur, edits));
            if created {
                break;
            }
            match c.parents.first() {
                Some(p) => cur = *p,
                None => {
                    created_at_root = true;
                    break;
                }
            }
        }
        chain.reverse();

        // Members: the anchor and its descendants, each with its parent.
        let mut members: HashMap<NodeId, Option<NodeId>> = HashMap::from([(id, None)]);
        if created_at_root {
            members.extend(self.descendants(&chain[0].0, id)?);
        }

        let mut out = Vec::new();
        for (n, (hash, edits)) in chain.iter().enumerate() {
            let creating = n == 0;
            if creating && created_at_root {
                out.push(HistoryEntry { change: *hash, edits: Vec::new() });
                continue;
            }
            let all: Vec<(&str, &Edit)> =
                edits.files.iter().flat_map(|f| f.edits.iter().map(move |e| (f.path.as_str(), e))).collect();
            // Arrivals, to a fixpoint (a child's Insert may follow its parent's).
            let mut inserted_here: HashSet<NodeId> = Default::default();
            loop {
                let mut grew = false;
                for (_, e) in &all {
                    let (x, p) = match e {
                        Edit::Insert { id: x, parent: Some(p), .. } => (*x, *p),
                        Edit::Move { id: x, new_parent: Some(p), .. } => (*x, *p),
                        _ => continue,
                    };
                    if x != id && members.contains_key(&p) && members.get(&x) != Some(&Some(p)) {
                        let was_member = members.contains_key(&x);
                        members.insert(x, Some(p));
                        match e {
                            Edit::Insert { .. } => {
                                inserted_here.insert(x);
                            }
                            // A moved-in subtree brings its descendants, which have no edits of their own.
                            _ if !was_member => members.extend(self.descendants(hash, x)?),
                            _ => {}
                        }
                        grew = true;
                    }
                }
                if !grew {
                    break;
                }
            }
            let mut picked = Vec::new();
            for (path, e) in &all {
                let x = e.id();
                if !members.contains_key(&x) {
                    continue;
                }
                let hidden = match e {
                    Edit::Insert { parent, .. } => {
                        creating && x != id
                            || parent.is_some_and(|p| inserted_here.contains(&p) || (creating && p == id))
                    }
                    Edit::Update { trivia_only: true, .. } => opts.ignore_format,
                    _ => false,
                };
                if !hidden {
                    picked.push((path.to_string(), (*e).clone()));
                }
            }
            // Departures: moved out of the set, or deleted.
            let mut gone: Vec<NodeId> = Vec::new();
            for (_, e) in &all {
                match e {
                    Edit::Move { id: x, new_parent, .. }
                        if *x != id && members.contains_key(x) && !new_parent.is_some_and(|p| members.contains_key(&p)) =>
                    {
                        gone.push(*x)
                    }
                    Edit::Delete { id: x } if *x != id && members.contains_key(x) => gone.push(*x),
                    _ => {}
                }
            }
            for g in gone {
                remove_subtree(&mut members, g);
            }
            if !picked.is_empty() {
                out.push(HistoryEntry { change: *hash, edits: picked });
            }
        }
        out.reverse();
        Ok(out)
    }
}

impl Repo {
    /// Descendants of anchor `x` at `rev`, each with its parent.
    fn descendants(&self, rev: &Hash, x: NodeId) -> Result<Vec<(NodeId, Option<NodeId>)>> {
        let map = self.identities(rev)?;
        let parent_of: HashMap<NodeId, NodeId> =
            map.values().flat_map(|v| v.iter()).filter_map(|e| e.parent.map(|p| (e.id, p))).collect();
        let mut out = Vec::new();
        for (&d, &p) in &parent_of {
            let mut a = d;
            while let Some(&up) = parent_of.get(&a) {
                if up == x {
                    out.push((d, Some(p)));
                    break;
                }
                a = up;
            }
        }
        Ok(out)
    }
}

/// Remove `x` and every member whose parent chain passes through it.
fn remove_subtree(members: &mut HashMap<NodeId, Option<NodeId>>, x: NodeId) {
    let under = |m: &HashMap<NodeId, Option<NodeId>>, start: NodeId| {
        let mut a = start;
        loop {
            if a == x {
                return true;
            }
            match m.get(&a).copied().flatten() {
                Some(p) => a = p,
                None => return false,
            }
        }
    };
    let doomed: Vec<NodeId> = members.keys().copied().filter(|&k| under(members, k)).collect();
    for d in doomed {
        members.remove(&d);
    }
}
