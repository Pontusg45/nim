use crate::cst::{render_file, render_view, store_cst_anchors};
use crate::edits::{change_edits, Side as EditSide};
use crate::error::{Error, Result};
use crate::hash::Hash;
use crate::identity::{apply_delta, apply_pins, attach, carry_change, delta, entries, IdAlloc, IdentityMap};
use crate::object::{
    AnchorEntry, ChangeObject, EditsObject, EntryKind, FileEdits, CHECKPOINT_INTERVAL, FileIdentities, FileObject, IdentityObject, Object, TreeEntry,
    TreeObject,
};
use crate::store::Store;
use nimt_core::anchor::{anchor_tree, AnchorTree};
use nimt_core::{parser, Language};
use nimt_diff::anchor::{Edit, NodeId};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const DIR: &str = ".nimt";
/// Store layout version, kept in `.nimt/format`.
pub const FORMAT_VERSION: u32 = 3;
/// Oldest store layout this version still reads (loose objects only).
pub const MIN_FORMAT_VERSION: u32 = 2;

#[derive(Debug, Clone)]
pub struct Repo {
    root: PathBuf,
    store: Store,
    /// Stats of the last snapshot, saved as the stat cache if it commits.
    pending_stats: std::sync::Arc<std::sync::Mutex<Option<StatCache>>>,
}

/// `.nimt/stat-cache`: path → (mtime ns, size, file object) as of the last
/// commit. Entries modified within 2 s of the cache write are not trusted.
#[derive(serde::Serialize, serde::Deserialize, Debug, Default)]
struct StatCache {
    entries: HashMap<String, (i128, u64, Hash)>,
    written_ns: i128,
}

fn file_stat(p: &Path) -> Option<(i128, u64)> {
    let m = fs::metadata(p).ok()?;
    let t = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos() as i128;
    Some((t, m.len()))
}

/// Parsed anchors of a stored file and each anchor's object hash.
type CstAnchors = (AnchorTree, HashMap<u32, Hash>);

/// One working-copy file after snapshotting.
pub(crate) struct SnapFile {
    pub(crate) hash: Hash,
    pub(crate) cst: Option<CstAnchors>,
    /// `cst` was not computed (file taken from a cache): parse on demand.
    pub(crate) lazy: bool,
}

/// A file for `Repo::commit_files`.
pub struct InputFile {
    pub input: FileInput,
    pub exec: bool,
}

pub enum FileInput {
    Bytes(Vec<u8>),
    /// A `FileObject` already in the store (from an earlier `commit_files`).
    Stored(Hash),
}

/// How a file changed between two versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
}

/// Kind and name of an anchor, for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchorLabel {
    pub kind: String,
    pub name: Option<String>,
}

/// Structural diff of one file.
#[derive(Debug, Clone)]
pub struct FileDiff {
    pub path: String,
    pub status: FileStatus,
    /// False when either side is not a parseable CST file (text/binary change).
    pub structural: bool,
    pub edits: Vec<Edit>,
    /// Labels for every NodeId in `edits` (new side preferred).
    pub labels: HashMap<NodeId, AnchorLabel>,
}

/// In-memory directory tree built from the working copy.
#[derive(Default)]
struct Dir {
    files: BTreeMap<String, (Hash, bool)>,
    dirs: BTreeMap<String, Dir>,
}

impl Repo {
    pub fn init(root: &Path) -> Result<Repo> {
        let root = fs::canonicalize(root)?;
        let nimt = root.join(DIR);
        if root.ancestors().any(|a| a.join(DIR).exists()) {
            return Err(Error::AlreadyARepo(root));
        }
        fs::create_dir_all(nimt.join("objects"))?;
        fs::write(nimt.join("HEAD"), "")?;
        fs::write(nimt.join("format"), format!("{FORMAT_VERSION}\n"))?;
        let store = Store::open(&nimt)?;
        Ok(Repo { root, store, pending_stats: Default::default() })
    }

    pub fn open(start: &Path) -> Result<Repo> {
        let abs = fs::canonicalize(start).map_err(|_| Error::NotARepo(start.to_path_buf()))?;
        let mut cur: Option<&Path> = Some(&abs);
        while let Some(dir) = cur {
            let nimt = dir.join(DIR);
            if nimt.is_dir() {
                let found = fs::read_to_string(nimt.join("format")).unwrap_or_default();
                let ok = found.trim().parse::<u32>().is_ok_and(|v| (MIN_FORMAT_VERSION..=FORMAT_VERSION).contains(&v));
                if !ok {
                    let found = if found.trim().is_empty() { "1".to_string() } else { found.trim().to_string() };
                    return Err(Error::UnsupportedFormat { found, expected: FORMAT_VERSION });
                }
                let store = Store::open(&nimt)?;
                return Ok(Repo { root: dir.to_path_buf(), store, pending_stats: Default::default() });
            }
            cur = dir.parent();
        }
        Err(Error::NotARepo(start.to_path_buf()))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Convert an absolute or cwd-relative path into a repo-relative,
    /// `/`-separated string. `..` is resolved lexically.
    pub fn rel_path(&self, path: &Path) -> Result<String> {
        let outside = || Error::OutsideRepo(path.to_path_buf());
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            fs::canonicalize(std::env::current_dir()?)?.join(path)
        };
        let mut norm = PathBuf::new();
        for c in abs.components() {
            match c {
                std::path::Component::ParentDir => {
                    norm.pop();
                }
                std::path::Component::CurDir => {}
                other => norm.push(other.as_os_str()),
            }
        }
        let rel = match norm.strip_prefix(&self.root) {
            Ok(r) => r.to_path_buf(),
            Err(_) => {
                // Absolute path through a symlinked parent: canonicalize the parent.
                let (Some(parent), Some(name)) = (norm.parent(), norm.file_name()) else {
                    return Err(outside());
                };
                let canon = fs::canonicalize(parent).map_err(|_| outside())?.join(name);
                canon.strip_prefix(&self.root).map_err(|_| outside())?.to_path_buf()
            }
        };
        let mut parts = Vec::new();
        for c in rel.components() {
            parts.push(c.as_os_str().to_str().ok_or_else(|| Error::NonUtf8Path(path.to_path_buf()))?);
        }
        Ok(parts.join("/"))
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    fn head_path(&self) -> PathBuf {
        self.root.join(DIR).join("HEAD")
    }

    pub fn head(&self) -> Result<Option<Hash>> {
        let s = fs::read_to_string(self.head_path())?;
        let s = s.trim();
        if s.is_empty() {
            return Ok(None);
        }
        s.parse::<Hash>().map(Some).map_err(Error::Encode)
    }

    pub fn change(&self, h: &Hash) -> Result<ChangeObject> {
        match self.store.get(h)? {
            Object::Change(c) => Ok(c),
            _ => Err(Error::WrongObjectType { hash: *h, expected: "change" }),
        }
    }

    pub fn commit(&self, message: &str, author: &str) -> Result<Hash> {
        self.store.begin();
        let r = self.commit_inner(message, author);
        if r.is_err() {
            self.store.abort();
        }
        r
    }

    fn commit_inner(&self, message: &str, author: &str) -> Result<Hash> {
        let head = self.head()?;
        let carried = match head {
            Some(h) => self.conflicted_files(&h)?,
            None => HashMap::new(),
        };
        let (root_tree, files) = self.snapshot(&carried)?;
        if let Some(h) = head {
            if self.change(&h)?.root_tree == root_tree {
                return Err(Error::NothingToCommit);
            }
        }
        self.commit_snapshot(head.into_iter().collect(), root_tree, &files, &HashMap::new(), message, author)
    }

    /// Write a change for a snapshot. `preassigned` gives the anchor ids of
    /// files whose ids are already known (merge results); others are matched
    /// against the first parent.
    pub(crate) fn commit_snapshot(
        &self,
        parents: Vec<Hash>,
        root_tree: Hash,
        files: &BTreeMap<String, SnapFile>,
        preassigned: &HashMap<String, Vec<NodeId>>,
        message: &str,
        author: &str,
    ) -> Result<Hash> {
        let h = self.write_change(parents, root_tree, files, preassigned, message, author, None, None)?;
        // Objects reach disk (one pack, fsynced) before HEAD points at them.
        self.store.finish()?;
        self.advance_head(&h)?;
        self.clear_intents()?;
        self.save_stat_cache();
        Ok(h)
    }

    /// Store a change (identities, edits, change object) without moving HEAD.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_change(
        &self,
        parents: Vec<Hash>,
        root_tree: Hash,
        files: &BTreeMap<String, SnapFile>,
        preassigned: &HashMap<String, Vec<NodeId>>,
        message: &str,
        author: &str,
        timestamp: Option<i64>,
        change_id: Option<[u8; 16]>,
    ) -> Result<Hash> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let change_id = change_id.unwrap_or_else(|| {
            let mut hasher = blake3::Hasher::new();
            hasher.update(&now.as_nanos().to_le_bytes());
            hasher.update(&std::process::id().to_le_bytes());
            hasher.update(&root_tree.0);
            let mut id = [0u8; 16];
            id.copy_from_slice(&hasher.finalize().as_bytes()[..16]);
            id
        });
        let (identities, edits) =
            self.store_identities(parents.first().copied(), parents.get(1).copied(), files, preassigned, change_id)?;
        let edits = self.store.put(&Object::Edits(edits))?;
        let change = ChangeObject {
            parents,
            root_tree,
            change_id,
            author: author.to_string(),
            timestamp: timestamp.unwrap_or(now.as_secs() as i64),
            message: message.to_string(),
            identities,
            edits,
        };
        self.store.put(&Object::Change(change))
    }

    /// Commit in-memory files (no working copy, HEAD untouched): for imports.
    /// Returns the change and every file's object hash (reusable as
    /// `FileInput::Stored` in later calls).
    #[allow(clippy::too_many_arguments)]
    pub fn commit_files(
        &self,
        parents: Vec<Hash>,
        files: BTreeMap<String, InputFile>,
        message: &str,
        author: &str,
        timestamp: i64,
        change_id: [u8; 16],
    ) -> Result<(Hash, BTreeMap<String, Hash>)> {
        self.store.batch(|| {
            let parent_files = match parents.first() {
                Some(p) => self.file_hashes(p)?,
                None => BTreeMap::new(),
            };
            let mut top = Dir::default();
            let mut snap = BTreeMap::new();
            for (path, f) in files {
                let (hash, cst, lazy) = match f.input {
                    FileInput::Bytes(b) => {
                        let base = parent_files.get(&path).copied();
                        let (h, c) = self.store_file_based(&path, &b, base)?;
                        (h, c, false)
                    }
                    FileInput::Stored(h) => (h, None, true),
                };
                let comps: Vec<&str> = path.split('/').collect();
                let (name, dirs) = comps.split_last().expect("non-empty path");
                let mut d = &mut top;
                for p in dirs {
                    d = d.dirs.entry(p.to_string()).or_default();
                }
                d.files.insert(name.to_string(), (hash, f.exec));
                snap.insert(path, SnapFile { hash, cst, lazy });
            }
            let root = self.store_dir(&top)?;
            let h = self.write_change(parents, root, &snap, &HashMap::new(), message, author, Some(timestamp), Some(change_id))?;
            Ok((h, snap.into_iter().map(|(p, f)| (p, f.hash)).collect()))
        })
    }

    pub(crate) fn write_head(&self, h: &Hash) -> Result<()> {
        let path = self.head_path();
        let tmp = path.with_file_name(format!("HEAD.tmp-{}", std::process::id()));
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(h.to_string().as_bytes())?;
            f.sync_all()?;
        }
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// Assign NodeIds to every CST file of a snapshot, store the map, and
    /// compute the change's edits vs `parent` (empty for a root change).
    fn store_identities(
        &self,
        parent: Option<Hash>,
        second: Option<Hash>,
        files: &BTreeMap<String, SnapFile>,
        preassigned: &HashMap<String, Vec<NodeId>>,
        change_id: [u8; 16],
    ) -> Result<(Hash, EditsObject)> {
        let (parent_files, parent_ids) = match parent {
            Some(p) => (self.file_hashes(&p)?, self.identities(&p)?),
            None => (BTreeMap::new(), BTreeMap::new()),
        };
        let mut alloc = IdAlloc::new(change_id);
        let mut out: Vec<FileIdentities> = Vec::new();
        // Changed files go through the change-wide matcher together, so
        // anchors moved between files keep their ids.
        // (path, parent side, new side, preassigned ids)
        type Changed<'a> = (String, Option<(AnchorTree, Vec<NodeId>)>, Option<&'a CstAnchors>, Option<&'a Vec<NodeId>>);
        let mut changed: Vec<Changed> = Vec::new();
        // Lazily taken files: unchanged ones copy the parent's entries; the
        // others are parsed here.
        let mut computed: HashMap<String, CstAnchors> = HashMap::new();
        let mut copied: std::collections::HashSet<&str> = Default::default();
        for (path, f) in files {
            if !f.lazy || f.cst.is_some() {
                continue;
            }
            if parent_files.get(path) == Some(&f.hash) {
                if let Some(e) = parent_ids.get(path) {
                    out.push(FileIdentities { path: path.clone(), anchors: e.clone() });
                    copied.insert(path);
                    continue;
                }
            }
            let bytes = render_view(&self.store, &crate::cst::file_object(&self.store, &f.hash)?)?;
            if let Ok(Some((_, c))) = self.try_cst(path, &bytes) {
                computed.insert(path.clone(), c);
            }
        }
        for (path, f) in files {
            if copied.contains(path.as_str()) {
                continue;
            }
            let Some(cst) = f.cst.as_ref().or_else(|| computed.get(path)) else { continue };
            let inherited = (parent_files.get(path) == Some(&f.hash))
                .then(|| parent_ids.get(path))
                .flatten()
                .and_then(|e| attach(&cst.0, e));
            match inherited {
                Some(ids) => out.push(FileIdentities { path: path.clone(), anchors: entries(&cst.0, &ids, &cst.1) }),
                None => {
                    let pre = preassigned.get(path).filter(|ids| ids.len() == cst.0.len());
                    changed.push((path.clone(), None, Some(cst), pre))
                }
            }
        }
        for path in parent_ids.keys() {
            let is_cst = |f: &SnapFile| f.cst.is_some() || computed.contains_key(path) || copied.contains(path.as_str());
            if files.get(path).is_none_or(|f| !is_cst(f)) {
                changed.push((path.clone(), None, None, None));
            }
        }
        if let Some(p) = parent {
            for (path, old, _, _) in &mut changed {
                if let Some(e) = parent_ids.get(path.as_str()) {
                    *old = self.stored_anchors(&p, path, e)?;
                }
            }
        }
        // Files with preassigned ids stay out of the matcher.
        let pairs: Vec<_> = changed
            .iter()
            .map(|(_, o, n, pre)| match pre {
                Some(_) => (None, None),
                None => (o.as_ref().map(|(t, i)| (t, i.as_slice())), n.map(|c| &c.0)),
            })
            .collect();
        let mut new_ids: Vec<Vec<NodeId>> = carry_change(&pairs, &mut alloc)
            .into_iter()
            .zip(&changed)
            .map(|(ids, (_, _, _, pre))| pre.map_or(ids, |p| p.to_vec()))
            .collect();
        // Editor intents pin anchors to the ids they had at the parent.
        if parent.is_some() && parent == self.head()? {
            let known: std::collections::HashSet<NodeId> = parent_ids.values().flatten().map(|e| e.id).collect();
            let mut pins = Vec::new();
            for intent in self.intents()? {
                if !known.contains(&intent.id) {
                    continue;
                }
                let hit = changed.iter().enumerate().find_map(|(f, (path, _, new, pre))| {
                    let tree = &new.filter(|_| pre.is_none() && *path == intent.path)?.0;
                    Some((f, intent.find(tree)?))
                });
                if let Some((f, a)) = hit {
                    pins.push((f, a, intent.id));
                }
            }
            apply_pins(&mut new_ids, &pins, &mut alloc);
        }
        // Merges: anchors still new after matching the first parent may come
        // from the second one (same path) and keep their ids from there.
        if let (Some(p2), Some(_)) = (second, parent) {
            let known: std::collections::HashSet<NodeId> = parent_ids.values().flatten().map(|e| e.id).collect();
            let ids2 = self.identities(&p2)?;
            let mut used: std::collections::HashSet<NodeId> = new_ids.iter().flatten().copied().collect();
            used.extend(out.iter().flat_map(|f| f.anchors.iter().map(|e| e.id)));
            for ((path, _, new, pre), ids) in changed.iter().zip(new_ids.iter_mut()) {
                let (Some((tree, _)), None) = (new, pre) else { continue };
                if ids.iter().all(|id| known.contains(id)) {
                    continue;
                }
                let Some(e2) = ids2.get(path.as_str()) else { continue };
                let Some((t2, i2)) = self.stored_anchors(&p2, path, e2)? else { continue };
                let m = nimt_diff::anchor::match_trees(&t2, tree);
                for (n, hit) in m.new_to_old.iter().enumerate() {
                    if let Some((o, _)) = hit {
                        let cand = i2[*o];
                        if !known.contains(&ids[n]) && !used.contains(&cand) {
                            used.remove(&ids[n]);
                            ids[n] = cand;
                            used.insert(cand);
                        }
                    }
                }
            }
        }
        for ((path, _, new, _), ids) in changed.iter().zip(&new_ids) {
            if let Some((tree, objects)) = new {
                out.push(FileIdentities { path: path.clone(), anchors: entries(tree, ids, objects) });
            }
        }
        let mut edits = EditsObject::default();
        if parent.is_some() {
            let inputs: Vec<(&str, EditSide, EditSide)> = changed
                .iter()
                .zip(&new_ids)
                .map(|((path, old, new, _), ids)| {
                    (
                        path.as_str(),
                        old.as_ref().map(|(t, i)| (t, i.as_slice())),
                        new.map(|c| (&c.0, ids.as_slice())),
                    )
                })
                .collect();
            for ((path, _, _), e) in inputs.iter().zip(change_edits(&inputs, true)) {
                if !e.is_empty() {
                    edits.files.push(FileEdits { path: path.to_string(), edits: e });
                }
            }
            edits.files.sort_by(|a, b| a.path.cmp(&b.path));
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        // A full checkpoint is stored as a pack delta against the previous
        // one (they differ little), keeping lookups bounded and packs small.
        let mut pack_base = None;
        let obj = match parent {
            Some(p) => {
                let base = self.change(&p)?.identities;
                let depth = self.identity_object(&base)?.depth() + 1;
                if depth < CHECKPOINT_INTERVAL {
                    IdentityObject::Delta { base, depth, files: delta(&parent_ids, &out) }
                } else {
                    let mut cur = base;
                    while let IdentityObject::Delta { base: b, .. } = self.identity_object(&cur)? {
                        cur = b;
                    }
                    pack_base = Some(cur);
                    IdentityObject::Full { files: out }
                }
            }
            None => IdentityObject::Full { files: out },
        };
        Ok((self.store.put_with_base(&Object::Identities(obj), pack_base)?, edits))
    }

    /// Anchor tree and stored ids of `path` at `rev`, if they still line up.
    fn stored_anchors(
        &self,
        rev: &Hash,
        path: &str,
        entries: &[AnchorEntry],
    ) -> Result<Option<(AnchorTree, Vec<NodeId>)>> {
        let Some(bytes) = self.read_view(Some(*rev), path)? else { return Ok(None) };
        let Some(tree) = parse_anchors(path, &bytes) else { return Ok(None) };
        match attach(&tree, entries) {
            Some(ids) => Ok(Some((tree, ids))),
            None => {
                eprintln!("warning: {path}: stored identities do not match; assigning new ids");
                Ok(None)
            }
        }
    }

    /// The `IdentityObject` stored at `h`.
    pub fn identity_object(&self, h: &Hash) -> Result<IdentityObject> {
        match self.store.get(h)? {
            Object::Identities(i) => Ok(i),
            _ => Err(Error::WrongObjectType { hash: *h, expected: "identities" }),
        }
    }

    /// Identity map of `rev`: path → anchors in document order, folded from
    /// the last full checkpoint.
    pub fn identities(&self, rev: &Hash) -> Result<IdentityMap> {
        let mut cur = self.change(rev)?.identities;
        let mut deltas = Vec::new();
        let mut map = loop {
            match self.identity_object(&cur)? {
                IdentityObject::Full { files } => {
                    break files.into_iter().map(|f| (f.path, f.anchors)).collect::<IdentityMap>();
                }
                IdentityObject::Delta { base, files, .. } => {
                    if deltas.len() >= CHECKPOINT_INTERVAL as usize {
                        return Err(Error::CorruptObject(cur));
                    }
                    deltas.push(files);
                    cur = base;
                }
            }
        };
        for files in deltas.iter().rev() {
            apply_delta(&mut map, files);
        }
        Ok(map)
    }

    /// Every file of `rev`: path → `FileObject` hash.
    pub fn file_hashes(&self, rev: &Hash) -> Result<BTreeMap<String, Hash>> {
        let mut out = BTreeMap::new();
        self.collect_files(&self.change(rev)?.root_tree, "", &mut out)?;
        Ok(out)
    }

    fn collect_files(&self, tree: &Hash, prefix: &str, out: &mut BTreeMap<String, Hash>) -> Result<()> {
        let Object::Tree(t) = self.store.get(tree)? else {
            return Err(Error::WrongObjectType { hash: *tree, expected: "tree" });
        };
        for e in t.entries {
            let path = if prefix.is_empty() { e.name.clone() } else { format!("{prefix}/{}", e.name) };
            match e.kind {
                EntryKind::File => {
                    out.insert(path, e.hash);
                }
                EntryKind::Tree => self.collect_files(&e.hash, &path, out)?,
            }
        }
        Ok(())
    }

    /// Structural diff from `from` to `to` (`None` = working copy).
    pub fn diff(&self, from: &Hash, to: Option<&Hash>) -> Result<Vec<FileDiff>> {
        let old_files = self.file_hashes(from)?;
        let old_ids = self.identities(from)?;
        let (new_files, new_ids) = match to {
            Some(t) => (Some(self.file_hashes(t)?), self.identities(t)?),
            None => (None, BTreeMap::new()),
        };
        let mut new_bytes: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        if new_files.is_none() {
            for (comps, abs) in self.walk_files()? {
                new_bytes.insert(comps.join("/"), fs::read(abs)?);
            }
        }
        let paths: BTreeSet<String> = match &new_files {
            Some(nf) => old_files.keys().chain(nf.keys()).cloned().collect(),
            None => old_files.keys().chain(new_bytes.keys()).cloned().collect(),
        };
        struct Side {
            bytes: Option<Vec<u8>>,
            tree: Option<AnchorTree>,
            ids: Option<Vec<NodeId>>,
        }
        let side = |path: &str, bytes: Option<Vec<u8>>, ids: &BTreeMap<String, Vec<AnchorEntry>>| {
            let tree = bytes.as_ref().and_then(|b| parse_anchors(path, b));
            let ids = tree.as_ref().and_then(|t| ids.get(path).and_then(|e| attach(t, e)));
            Side { bytes, tree, ids }
        };
        let mut alloc = IdAlloc::new([0xff; 16]);
        let mut changed: Vec<(String, Side, Side)> = Vec::new();
        for path in paths {
            let old_hash = old_files.get(&path);
            if let (Some(nf), Some(oh)) = (&new_files, old_hash) {
                if nf.get(&path) == Some(oh) {
                    continue;
                }
            }
            let old = match old_hash {
                Some(_) => self.read_view(Some(*from), &path)?,
                None => None,
            };
            let new = match (to, &new_files) {
                (Some(t), Some(nf)) if nf.contains_key(&path) => self.read_view(Some(*t), &path)?,
                (None, _) => new_bytes.remove(&path),
                _ => None,
            };
            if old == new {
                continue;
            }
            // A working file still equal to its conflict-marker rendering is unchanged.
            if to.is_none() && old_hash.is_some() && new.is_some() && new == self.read_file(Some(*from), &path)? {
                continue;
            }
            let mut o = side(&path, old, &old_ids);
            if let (Some(t), None) = (&o.tree, &o.ids) {
                o.ids = Some((0..t.len()).map(|_| alloc.alloc()).collect());
            }
            let n = side(&path, new, &new_ids);
            changed.push((path, o, n));
        }

        // New sides without stored ids (working copy) are matched change-wide.
        if changed.iter().any(|(_, _, n)| n.tree.is_some() && n.ids.is_none()) {
            let pairs: Vec<_> = changed
                .iter()
                .map(|(_, o, n)| {
                    (o.tree.as_ref().zip(o.ids.as_deref()), n.tree.as_ref().filter(|_| n.ids.is_none()))
                })
                .collect();
            let carried = carry_change(&pairs, &mut alloc);
            for ((_, _, n), ids) in changed.iter_mut().zip(carried) {
                if n.tree.is_some() && n.ids.is_none() {
                    n.ids = Some(ids);
                }
            }
        }

        let empty = AnchorTree::default();
        let structural_of = |o: &Side, n: &Side| {
            (o.bytes.is_none() || o.tree.is_some()) && (n.bytes.is_none() || n.tree.is_some())
        };
        let inputs: Vec<(&str, EditSide, EditSide)> = changed
            .iter()
            .map(|(path, o, n)| {
                fn side(s: &Side) -> EditSide<'_> {
                    s.tree.as_ref().zip(s.ids.as_deref())
                }
                if structural_of(o, n) {
                    (path.as_str(), side(o), side(n))
                } else {
                    (path.as_str(), None, None)
                }
            })
            .collect();
        let mut all_edits = change_edits(&inputs, false).into_iter();
        let mut out = Vec::new();
        for (path, o, n) in changed {
            let status = match (&o.bytes, &n.bytes) {
                (None, Some(_)) => FileStatus::Added,
                (Some(_), None) => FileStatus::Deleted,
                _ => FileStatus::Modified,
            };
            let structural = structural_of(&o, &n);
            let ot = o.tree.as_ref().unwrap_or(&empty);
            let nt = n.tree.as_ref().unwrap_or(&empty);
            let oi = o.ids.unwrap_or_default();
            let ni = n.ids.unwrap_or_default();
            let mut labels = HashMap::new();
            for (t, ids) in [(ot, &oi), (nt, &ni)] {
                for (a, id) in t.anchors.iter().zip(ids.iter()) {
                    labels.insert(*id, AnchorLabel { kind: a.kind.clone(), name: a.name.clone() });
                }
            }
            let edits = all_edits.next().expect("one per file");
            out.push(FileDiff { path, status, structural, edits, labels });
        }
        Ok(out)
    }

    /// Repo-relative files of the working copy (path components, absolute path).
    pub(crate) fn walk_files(&self) -> Result<Vec<(Vec<String>, PathBuf)>> {
        let walker = ignore::WalkBuilder::new(&self.root)
            .hidden(false)
            .git_ignore(true)
            .git_global(false)
            .git_exclude(false)
            .require_git(false)
            .parents(false)
            .ignore(false)
            .filter_entry(|e| {
                let n = e.file_name();
                n != ".git" && n != ".nimt"
            })
            .build();
        let mut out = Vec::new();
        for entry in walker {
            let entry = entry.map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
            let Some(ft) = entry.file_type() else { continue };
            if !ft.is_file() {
                continue; // dirs are implied by files; symlinks skipped
            }
            let rel = entry.path().strip_prefix(&self.root).expect("under root");
            let comps: Vec<String> = rel
                .components()
                .map(|c| {
                    c.as_os_str()
                        .to_str()
                        .map(str::to_owned)
                        .ok_or_else(|| Error::NonUtf8Path(rel.to_path_buf()))
                })
                .collect::<Result<_>>()?;
            out.push((comps, entry.path().to_path_buf()));
        }
        Ok(out)
    }

    /// Conflicts stored at `rev`, per conflicted file (sorted by path).
    pub fn conflicts(&self, rev: &Hash) -> Result<Vec<(String, Vec<crate::object::Conflict>)>> {
        let mut out = Vec::new();
        for (path, hash) in self.file_hashes(rev)? {
            if let FileObject::Conflicted { conflicts, .. } = crate::cst::file_object(&self.store, &hash)? {
                out.push((path, conflicts));
            }
        }
        Ok(out)
    }

    /// Conflicted files of `rev`: path → (bytes with markers, file hash).
    pub fn conflicted_files(&self, rev: &Hash) -> Result<HashMap<String, (Vec<u8>, Hash)>> {
        let mut out = HashMap::new();
        for (path, hash) in self.file_hashes(rev)? {
            let f = crate::cst::file_object(&self.store, &hash)?;
            if matches!(f, FileObject::Conflicted { .. }) {
                out.insert(path, (render_file(&self.store, &f)?, hash));
            }
        }
        Ok(out)
    }

    /// Snapshot the working copy: root tree hash and every stored file.
    /// A file still byte-identical to a `carried` conflicted file (its marker
    /// rendering) keeps that file object; one that was edited but still holds
    /// conflict markers is an error.
    pub(crate) fn snapshot(
        &self,
        carried: &HashMap<String, (Vec<u8>, Hash)>,
    ) -> Result<(Hash, BTreeMap<String, SnapFile>)> {
        let mut top = Dir::default();
        let mut files = BTreeMap::new();
        let cache = self.stat_cache();
        let parent_files = match self.head()? {
            Some(h) => self.file_hashes(&h)?,
            None => BTreeMap::new(),
        };
        let mut seen = StatCache { entries: HashMap::new(), written_ns: 0 };
        for (comps, abs) in self.walk_files()? {
            let rel_str = comps.join("/");
            let stat = file_stat(&abs);
            // Unchanged since the last commit (and not racily so): reuse its
            // file object without reading or parsing.
            if let (Some(st), Some(&(m, n, h))) = (stat, cache.entries.get(&rel_str)) {
                if st == (m, n) && m + 2_000_000_000 < cache.written_ns && self.store.has(&h) {
                    let exec = is_executable(&abs);
                    let (name, parents) = comps.split_last().expect("non-empty path");
                    let mut dir = &mut top;
                    for p in parents {
                        dir = dir.dirs.entry(p.clone()).or_default();
                    }
                    dir.files.insert(name.clone(), (h, exec));
                    seen.entries.insert(rel_str.clone(), (m, n, h));
                    files.insert(rel_str, SnapFile { hash: h, cst: None, lazy: true });
                    continue;
                }
            }
            let bytes = fs::read(&abs)?;
            let (fh, cst) = match carried.get(&rel_str) {
                Some((marked, hash)) if *marked == bytes => {
                    let view = render_view(&self.store, &crate::cst::file_object(&self.store, hash)?)?;
                    let cst = self.try_cst(&rel_str, &view).ok().flatten().map(|(_, c)| c);
                    (*hash, cst)
                }
                Some(_) if has_conflict_markers(&bytes) => return Err(Error::UnresolvedConflicts(rel_str)),
                _ => self.store_file_based(&rel_str, &bytes, parent_files.get(&rel_str).copied())?,
            };
            let exec = is_executable(&abs);
            let (name, parents) = comps.split_last().expect("non-empty path");
            let mut dir = &mut top;
            for p in parents {
                dir = dir.dirs.entry(p.clone()).or_default();
            }
            dir.files.insert(name.clone(), (fh, exec));
            if let Some((m, n)) = stat {
                seen.entries.insert(rel_str.clone(), (m, n, fh));
            }
            files.insert(rel_str, SnapFile { hash: fh, cst, lazy: false });
        }
        *self.pending_stats.lock().unwrap_or_else(|e| e.into_inner()) = Some(seen);
        Ok((self.store_dir(&top)?, files))
    }

    fn stat_cache(&self) -> StatCache {
        fs::read(self.root.join(DIR).join("stat-cache"))
            .ok()
            .and_then(|b| bincode::deserialize(&b).ok())
            .unwrap_or_default()
    }

    /// After a commit: remember the stats of the snapshot it was made from.
    fn save_stat_cache(&self) {
        let Some(mut c) = self.pending_stats.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        c.written_ns = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i128);
        if let Ok(bytes) = bincode::serialize(&c) {
            let p = self.root.join(DIR).join("stat-cache");
            let tmp = p.with_file_name(format!("stat-cache.tmp-{}", std::process::id()));
            if fs::write(&tmp, bytes).is_ok() {
                let _ = fs::rename(&tmp, &p);
            }
        }
    }

    fn store_dir(&self, dir: &Dir) -> Result<Hash> {
        let mut entries = Vec::new();
        for (name, sub) in &dir.dirs {
            entries.push(TreeEntry {
                name: name.clone(),
                kind: EntryKind::Tree,
                executable: false,
                hash: self.store_dir(sub)?,
            });
        }
        for (name, (hash, exec)) in &dir.files {
            entries.push(TreeEntry {
                name: name.clone(),
                kind: EntryKind::File,
                executable: *exec,
                hash: *hash,
            });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        self.store.put(&Object::Tree(TreeObject { entries }))
    }

    pub(crate) fn store_file(&self, rel: &str, bytes: &[u8]) -> Result<(Hash, Option<CstAnchors>)> {
        self.store_file_based(rel, bytes, None)
    }

    /// `store_file`; a text or binary (opaque) file is delta-compressed
    /// against `base` (the previous version of the same path) in packs.
    pub(crate) fn store_file_based(
        &self,
        rel: &str,
        bytes: &[u8],
        base: Option<Hash>,
    ) -> Result<(Hash, Option<CstAnchors>)> {
        let (file, cst) = match self.try_cst(rel, bytes) {
            Ok(Some((f, a))) => (f, Some(a)),
            Ok(None) => (FileObject::Opaque { bytes: bytes.to_vec() }, None),
            Err(reason) => {
                eprintln!("warning: {rel}: {reason}; storing as opaque");
                (FileObject::Opaque { bytes: bytes.to_vec() }, None)
            }
        };
        let base = if matches!(file, FileObject::Opaque { .. }) { base } else { None };
        Ok((self.store.put_with_base(&Object::File(file), base)?, cst))
    }

    /// `Ok(None)`: not eligible. `Err(reason)`: eligible but failed the round trip.
    pub(crate) fn try_cst(
        &self,
        rel: &str,
        bytes: &[u8],
    ) -> std::result::Result<Option<(FileObject, CstAnchors)>, String> {
        let Some(lang) = Language::detect(Path::new(rel)) else { return Ok(None) };
        let Ok(text) = std::str::from_utf8(bytes) else { return Ok(None) };
        let Ok(ast) = parser::parse(text, lang) else { return Ok(None) };
        if !ast.lossless {
            return Ok(None);
        }
        let (file, objects) = store_cst_anchors(&self.store, &ast).map_err(|e| e.to_string())?;
        match render_file(&self.store, &file) {
            Ok(out) if out == bytes => Ok(Some((file, (anchor_tree(&ast), objects)))),
            Ok(_) => Err("render check failed".into()),
            Err(e) => Err(format!("render check failed: {e}")),
        }
    }

    pub fn log(&self) -> Result<Vec<(Hash, ChangeObject)>> {
        let mut out = Vec::new();
        let mut cur = self.head()?;
        while let Some(h) = cur {
            let c = self.change(&h)?;
            cur = c.parents.first().copied();
            out.push((h, c));
        }
        Ok(out)
    }

    /// Resolve `HEAD`, a bookmark, a hex prefix of a change reachable from
    /// HEAD or a bookmark, or any of these followed by `~N` (N-th first parent).
    pub fn resolve(&self, rev: &str) -> Result<Hash> {
        let unknown = || Error::UnknownRevision(rev.to_string());
        if let Some((base, n)) = rev.rsplit_once('~') {
            let n: usize = if n.is_empty() { 1 } else { n.parse().map_err(|_| unknown())? };
            let mut h = self.resolve(base)?;
            for _ in 0..n {
                h = self.change(&h)?.parents.first().copied().ok_or_else(unknown)?;
            }
            return Ok(h);
        }
        if rev == "HEAD" {
            return self.head()?.ok_or_else(unknown);
        }
        if let Ok(Some(h)) = self.bookmark(rev) {
            return Ok(h);
        }
        if rev.len() < 4 || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(unknown());
        }
        let hashes: Vec<Hash> = self.reachable()?;
        match_prefix(&hashes, rev)
    }

    /// A file's bytes at `rev` (default HEAD), with conflict markers.
    pub fn read_file(&self, rev: Option<Hash>, path: &str) -> Result<Option<Vec<u8>>> {
        self.file_object(rev, path)?.map(|f| render_file(&self.store, &f)).transpose()
    }

    /// A file's bytes at `rev` with ours' side in conflict regions (the text
    /// identities and matching are based on).
    pub fn read_view(&self, rev: Option<Hash>, path: &str) -> Result<Option<Vec<u8>>> {
        self.file_object(rev, path)?.map(|f| render_view(&self.store, &f)).transpose()
    }

    /// The `FileObject` of `path` at `rev` (default HEAD).
    pub fn file_object(&self, rev: Option<Hash>, path: &str) -> Result<Option<FileObject>> {
        let rev = match rev {
            Some(r) => r,
            None => match self.head()? {
                Some(h) => h,
                None => return Ok(None),
            },
        };
        let mut hash = self.change(&rev)?.root_tree;
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        for (i, part) in parts.iter().enumerate() {
            let Object::Tree(t) = self.store.get(&hash)? else {
                return Ok(None);
            };
            let Some(e) = t.entries.iter().find(|e| e.name == *part) else {
                return Ok(None);
            };
            let last = i + 1 == parts.len();
            match (e.kind, last) {
                (EntryKind::File, true) => {
                    let Object::File(f) = self.store.get(&e.hash)? else {
                        return Err(Error::WrongObjectType { hash: e.hash, expected: "file" });
                    };
                    return Ok(Some(f));
                }
                (EntryKind::Tree, false) => hash = e.hash,
                _ => return Ok(None),
            }
        }
        Ok(None)
    }
}

/// Match a lowercase-insensitive hex prefix against candidate hashes.
fn match_prefix(hashes: &[Hash], rev: &str) -> Result<Hash> {
    let rev_lc = rev.to_ascii_lowercase();
    let matches: Vec<Hash> =
        hashes.iter().copied().filter(|h| h.to_string().starts_with(&rev_lc)).collect();
    match matches.len() {
        0 => Err(Error::UnknownRevision(rev.to_string())),
        1 => Ok(matches[0]),
        _ => Err(Error::AmbiguousRevision(rev.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_prefix() {
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        a[0] = 0xab;
        a[1] = 0xcd;
        b[0] = 0xab;
        b[1] = 0xce;
        let hs = [Hash(a), Hash(b)];
        assert!(matches!(match_prefix(&hs, "abc"), Err(Error::AmbiguousRevision(_))));
        assert_eq!(match_prefix(&hs, "abcd").unwrap(), Hash(a));
        assert!(matches!(match_prefix(&hs, "ffff"), Err(Error::UnknownRevision(_))));
    }
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(_: &Path) -> bool {
    false
}

/// True when `bytes` still hold a line starting a conflict region.
pub(crate) fn has_conflict_markers(bytes: &[u8]) -> bool {
    let m = crate::cst::MARKER_OURS.as_bytes();
    bytes.split(|&b| b == b'\n').any(|l| l.strip_suffix(b"\r").unwrap_or(l) == m)
}

/// Anchor tree of a file, when its language is known and it parses losslessly.
pub(crate) fn parse_anchors(path: &str, bytes: &[u8]) -> Option<AnchorTree> {
    let lang = Language::detect(Path::new(path))?;
    let text = std::str::from_utf8(bytes).ok()?;
    let ast = parser::parse(text, lang).ok()?;
    ast.lossless.then(|| anchor_tree(&ast))
}
