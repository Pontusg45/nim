//! Repository size statistics (`nimt vcs stats`).

use crate::error::Result;
use crate::object::{IdentityObject, Object};
use crate::repo::Repo;
use crate::store::StoreStats;
use std::collections::BTreeMap;

/// Count and bytes of one kind of object.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bucket {
    pub objects: u64,
    /// Compressed (on disk) bytes.
    pub stored: u64,
    /// Uncompressed bincode bytes.
    pub raw: u64,
}

#[derive(Debug, Clone, Default)]
pub struct RepoStats {
    pub store: StoreStats,
    /// By object kind: node, file, tree, change, identities-full,
    /// identities-delta, edits.
    pub kinds: BTreeMap<&'static str, Bucket>,
    /// Changes reachable from HEAD and the bookmarks.
    pub changes: u64,
    /// Change objects in the store (reachable or not).
    pub stored_changes: u64,
}

impl Repo {
    pub fn stats(&self) -> Result<RepoStats> {
        let mut out = RepoStats { store: self.store().stats()?, ..Default::default() };
        self.store().for_each_object(|_, stored, raw| {
            let kind = match bincode::deserialize::<Object>(raw) {
                Ok(Object::Node(_)) => "node",
                Ok(Object::File(_)) => "file",
                Ok(Object::Tree(_)) => "tree",
                Ok(Object::Change(_)) => "change",
                Ok(Object::Identities(IdentityObject::Full { .. })) => "identities (full)",
                Ok(Object::Identities(IdentityObject::Delta { .. })) => "identities (delta)",
                Ok(Object::Edits(_)) => "edits",
                Err(_) => "unreadable",
            };
            let b = out.kinds.entry(kind).or_default();
            b.objects += 1;
            b.stored += stored as u64;
            b.raw += raw.len() as u64;
        })?;
        out.changes = self.reachable()?.len() as u64;
        out.stored_changes = out.kinds.get("change").map_or(0, |b| b.objects);
        Ok(out)
    }
}

impl Repo {
    /// Every object reachable from HEAD, the bookmarks and the git
    /// import/export maps, plus the delta bases they are stored against.
    pub fn reachable_objects(&self) -> Result<std::collections::HashSet<crate::hash::Hash>> {
        use crate::hash::Hash;
        use crate::object::{CstItem, EntryKind, FileObject};
        use std::collections::HashSet;
        let mut roots: Vec<Hash> = self.head()?.into_iter().collect();
        roots.extend(self.bookmarks()?.into_iter().map(|(_, h)| h));
        for (file, col) in [("git-import", 1), ("git-export", 0)] {
            if let Ok(s) = std::fs::read_to_string(self.root().join(".nimt").join(file)) {
                for line in s.lines() {
                    if let Some(Ok(h)) = line.split_whitespace().nth(col).map(str::parse::<Hash>) {
                        if self.store().has(&h) {
                            roots.push(h);
                        }
                    }
                }
            }
        }
        let mut keep: HashSet<Hash> = HashSet::new();
        let mut stack = roots;
        while let Some(h) = stack.pop() {
            if !keep.insert(h) {
                continue;
            }
            if let Some(b) = self.store().delta_base(&h)? {
                stack.push(b);
            }
            // Leaves (opaque files, full identity maps, edits) have no
            // children: the pack index says so without decoding them.
            use crate::store::kind;
            if matches!(self.store().packed_kind(&h), Some(kind::FILE_OPAQUE | kind::IDENTITIES_FULL | kind::EDITS)) {
                continue;
            }
            match self.store().get(&h)? {
                Object::Change(c) => {
                    stack.extend(c.parents);
                    stack.extend([c.root_tree, c.identities, c.edits]);
                }
                Object::Tree(t) => stack.extend(t.entries.iter().filter(|e| matches!(e.kind, EntryKind::File | EntryKind::Tree)).map(|e| e.hash)),
                Object::File(FileObject::Cst { root, .. }) => stack.push(root),
                Object::File(FileObject::Conflicted { view, .. }) => stack.push(view),
                Object::File(FileObject::Opaque { .. }) => {}
                Object::Node(n) => stack.extend(n.items.iter().filter_map(|i| match i {
                    CstItem::Anchor(a) => Some(*a),
                    _ => None,
                })),
                Object::Identities(IdentityObject::Delta { base, .. }) => stack.push(base),
                Object::Identities(IdentityObject::Full { .. }) | Object::Edits(_) => {}
            }
        }
        Ok(keep)
    }

    /// `gc` that drops everything not reachable (see `reachable_objects`).
    /// Returns (kept, dropped).
    pub fn gc_prune(&self) -> Result<(usize, usize)> {
        let before = self.store().stats()?;
        let keep = self.reachable_objects()?;
        let kept = self.store().gc_retain(&keep)?;
        let total = (before.loose_objects + before.packed_objects) as usize;
        Ok((kept, total.saturating_sub(kept)))
    }
}
