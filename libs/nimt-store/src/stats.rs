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
        Ok(out)
    }
}
