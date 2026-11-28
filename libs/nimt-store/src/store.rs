use crate::error::{Error, Result};
use crate::hash::Hash;
use crate::object::Object;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Pack index: magic, count (u32 LE), then per object (sorted by hash):
/// hash (32), block offset (u64), block length (u32), offset in the
/// uncompressed block (u32), entry length (u32).
const IDX_MAGIC: &[u8; 8] = b"NIMTIDX3";
/// `NIMTIDX3` adds a kind byte per entry; `NIMTIDX2` indexes still load.
const IDX_MAGIC_V2: &[u8; 8] = b"NIMTIDX2";
const IDX_ENTRY: usize = 32 + 8 + 4 + 4 + 4 + 1;
const IDX_ENTRY_V2: usize = 32 + 8 + 4 + 4 + 4;
/// Entries are grouped into zstd blocks of about this many bytes, so small
/// objects (CST nodes) compress together.
const BLOCK_TARGET: usize = 256 * 1024;
/// Decompressed blocks kept for reads.
const BLOCK_CACHE: usize = 32;

/// Entry kinds (uncompressed, inside a block): `[0] bincode…`, or
/// `[1, depth, base hash (32), raw len (u32 LE)] patch…` where the patch is a
/// zstd frame compressed with the base object's bytes as prefix.
const ENTRY_PLAIN: u8 = 0;
const ENTRY_DELTA: u8 = 1;
const DELTA_HEADER: usize = 1 + 1 + 32 + 4;
/// Delta entry that also records its object kind (written from now on):
/// `[2, depth, kind, base hash (32), raw len (u32 LE)] patch…`.
const ENTRY_DELTA_K: u8 = 2;
const DELTA_K_HEADER: usize = 1 + 1 + 1 + 32 + 4;

/// Object kinds recorded per pack index entry (0 = unknown).
pub mod kind {
    pub const UNKNOWN: u8 = 0;
    pub const NODE: u8 = 1;
    pub const FILE_CST: u8 = 2;
    pub const FILE_OPAQUE: u8 = 3;
    pub const FILE_CONFLICTED: u8 = 4;
    pub const TREE: u8 = 5;
    pub const CHANGE: u8 = 6;
    pub const IDENTITIES_FULL: u8 = 7;
    pub const IDENTITIES_DELTA: u8 = 8;
    pub const EDITS: u8 = 9;
}

/// Kind of a bincode-encoded `Object` from its enum tags (u32 LE each).
fn kind_of_raw(raw: &[u8]) -> u8 {
    let tag = |o: usize| raw.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")));
    match (tag(0), tag(4)) {
        (Some(0), _) => kind::NODE,
        (Some(1), Some(0)) => kind::FILE_CST,
        (Some(1), Some(1)) => kind::FILE_OPAQUE,
        (Some(1), Some(2)) => kind::FILE_CONFLICTED,
        (Some(2), _) => kind::TREE,
        (Some(3), _) => kind::CHANGE,
        (Some(4), Some(0)) => kind::IDENTITIES_FULL,
        (Some(4), Some(1)) => kind::IDENTITIES_DELTA,
        (Some(5), _) => kind::EDITS,
        _ => kind::UNKNOWN,
    }
}

/// Parts of a delta entry (either header form): depth, kind, base, raw
/// length, patch.
fn delta_parts(e: &[u8]) -> Option<(u8, u8, Hash, usize, &[u8])> {
    let (kind, at) = match *e.first()? {
        ENTRY_DELTA if e.len() >= DELTA_HEADER => (kind::UNKNOWN, 2),
        ENTRY_DELTA_K if e.len() >= DELTA_K_HEADER => (e[2], 3),
        _ => return None,
    };
    let mut b = [0u8; 32];
    b.copy_from_slice(&e[at..at + 32]);
    let len = u32::from_le_bytes(e[at + 32..at + 36].try_into().expect("4 bytes")) as usize;
    Some((e[1], kind, Hash(b), len, &e[at + 36..]))
}

/// Kind of an uncompressed pack entry.
fn entry_kind(e: &[u8]) -> u8 {
    match e.first() {
        Some(&ENTRY_PLAIN) => kind_of_raw(&e[1..]),
        _ => delta_parts(e).map_or(kind::UNKNOWN, |p| p.1),
    }
}
const MAX_DELTA_DEPTH: u8 = 50;

/// Content-addressed object store rooted at a `.nimt` directory.
///
/// Outside a batch, `put` writes a loose file (`objects/ab/cdef…`, zstd,
/// fsynced). Inside a batch (`begin` … `finish`) new objects are buffered and
/// written as one pack (`packs/pack-*.pack` + `.idx`, fsynced once each),
/// which is how commits write. Packs hold zstd blocks of many objects; a
/// file object can be stored as a delta against an earlier version.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    inner: Arc<Mutex<Inner>>,
    /// Whether `objects/` may hold loose files (checked at open, set by loose
    /// writes): pack-only stores skip a `stat` per lookup.
    loose_present: Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Debug, Default)]
struct Inner {
    packs: Vec<Pack>,
    batch: Option<Batch>,
    /// (pack id, block offset) → decompressed block.
    cache: VecDeque<(BlockKey, Arc<Vec<u8>>)>,
    /// Batch size that triggers an early pack (`BATCH_FLUSH` unless set).
    flush_at: Option<usize>,
    /// Recently decoded large objects (delta bases): hash → bytes, newest
    /// first, bounded by `decoded_cap()`.
    decoded: VecDeque<(Hash, Arc<Vec<u8>>)>,
    decoded_bytes: usize,
}

/// Objects at least this big are kept decoded for reuse as delta bases.
const DECODED_MIN: usize = 64 * 1024;
/// Default size of the decoded-object cache; `$NIMT_CACHE_MB` overrides.
const DECODED_CACHE_BYTES: usize = 64 * 1024 * 1024;

fn decoded_cap() -> usize {
    static CAP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        std::env::var("NIMT_CACHE_MB")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .map_or(DECODED_CACHE_BYTES, |mb| mb * 1024 * 1024)
    })
}

impl Inner {
    fn decoded_get(&mut self, h: &Hash) -> Option<Arc<Vec<u8>>> {
        let i = self.decoded.iter().position(|(k, _)| k == h)?;
        let e = self.decoded.remove(i).expect("index");
        let v = e.1.clone();
        self.decoded.push_front(e);
        Some(v)
    }

    fn decoded_put(&mut self, h: Hash, v: Arc<Vec<u8>>) {
        // One object may fill the cache: the newest version of a big file is
        // exactly the base the next version needs.
        if v.len() < DECODED_MIN || v.len() > decoded_cap() || self.decoded.iter().any(|(k, _)| *k == h) {
            return;
        }
        self.decoded_bytes += v.len();
        self.decoded.push_front((h, v));
        while self.decoded_bytes > decoded_cap() {
            let Some((_, old)) = self.decoded.pop_back() else { break };
            self.decoded_bytes -= old.len();
        }
    }
}

/// (pack id, block offset).
type BlockKey = (u64, u64);

#[derive(Debug, Clone, Copy)]
struct Loc {
    block_off: u64,
    block_len: u32,
    inner_off: u32,
    len: u32,
    /// `kind::*` (UNKNOWN in `NIMTIDX2` indexes).
    kind: u8,
}

#[derive(Debug)]
struct Pack {
    id: u64,
    file: Arc<fs::File>,
    /// Sorted by hash.
    index: Vec<(Hash, Loc)>,
    pack_path: PathBuf,
    idx_path: PathBuf,
}

static PACK_IDS: AtomicU64 = AtomicU64::new(0);

impl Pack {
    fn find(&self, h: &Hash) -> Option<Loc> {
        self.index.binary_search_by(|e| e.0 .0.cmp(&h.0)).ok().map(|i| self.index[i].1)
    }
}

#[cfg(unix)]
fn read_at(f: &fs::File, buf: &mut [u8], off: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    f.read_exact_at(buf, off)
}

#[cfg(not(unix))]
fn read_at(f: &fs::File, buf: &mut [u8], off: u64) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = f.try_clone()?;
    f.seek(SeekFrom::Start(off))?;
    f.read_exact(buf)
}

impl Inner {
    /// Decompressed block at `loc` in pack `p`, via the cache.
    fn block(&mut self, p: usize, loc: Loc) -> Result<Arc<Vec<u8>>> {
        let key = (self.packs[p].id, loc.block_off);
        if let Some((_, b)) = self.cache.iter().find(|(k, _)| *k == key) {
            return Ok(b.clone());
        }
        let mut buf = vec![0u8; loc.block_len as usize];
        read_at(&self.packs[p].file, &mut buf, loc.block_off)?;
        let raw = zstd::decode_all(&buf[..]).map_err(|_| Error::Encode("corrupt pack block".into()))?;
        let b = Arc::new(raw);
        self.cache.push_front((key, b.clone()));
        self.cache.truncate(BLOCK_CACHE);
        Ok(b)
    }

    /// Entry bytes at `loc` in pack `p`.
    fn read_entry(&mut self, p: usize, loc: Loc) -> Result<Vec<u8>> {
        let block = self.block(p, loc)?;
        let (s, e) = (loc.inner_off as usize, loc.inner_off as usize + loc.len as usize);
        block.get(s..e).map(<[u8]>::to_vec).ok_or_else(|| Error::Encode("corrupt pack index".into()))
    }

    fn locate(&self, h: &Hash) -> Option<(usize, Loc)> {
        self.packs.iter().enumerate().rev().find_map(|(i, p)| p.find(h).map(|l| (i, l)))
    }
}

#[derive(Debug, Default)]
struct Batch {
    depth: usize,
    /// Uncompressed entries in insertion order.
    objects: Vec<(Hash, Vec<u8>)>,
    index: HashMap<Hash, usize>,
    /// Bytes in `objects`.
    buffered: usize,
    /// Packs already written by this batch (flushed early to bound memory);
    /// removed again if the batch aborts.
    flushed: Vec<(PathBuf, PathBuf)>,
    /// Entries being written to a pack right now (outside the lock), still
    /// visible to lookups until the pack is registered.
    flushing: Option<Flushing>,
}

/// Entries being flushed and their index.
type Flushing = (Arc<Vec<(Hash, Vec<u8>)>>, HashMap<Hash, usize>);

impl Batch {
    fn get(&self, h: &Hash) -> Option<&[u8]> {
        if let Some(&i) = self.index.get(h) {
            return Some(&self.objects[i].1);
        }
        let (objs, idx) = self.flushing.as_ref()?;
        idx.get(h).map(|&i| &objs[i].1[..])
    }

    fn contains(&self, h: &Hash) -> bool {
        self.index.contains_key(h) || self.flushing.as_ref().is_some_and(|(_, i)| i.contains_key(h))
    }
}

/// A batch buffering more than this writes its entries to a pack early.
const BATCH_FLUSH: usize = 128 * 1024 * 1024;

enum Entry {
    /// A loose zstd file.
    Loose(Vec<u8>),
    /// An uncompressed pack entry.
    Packed(Vec<u8>),
}

/// Object counts and on-disk bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StoreStats {
    pub loose_objects: u64,
    pub loose_bytes: u64,
    pub packs: u64,
    pub packed_objects: u64,
    pub pack_bytes: u64,
}

impl Store {
    pub fn open(dir: &Path) -> Result<Store> {
        fs::create_dir_all(dir.join("objects"))?;
        let mut packs = Vec::new();
        let pdir = dir.join("packs");
        if pdir.is_dir() {
            let mut names: Vec<PathBuf> = fs::read_dir(&pdir)?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "idx"))
                .collect();
            names.sort();
            for idx_path in names {
                let pack_path = idx_path.with_extension("pack");
                if let Some(p) = load_pack(&idx_path, &pack_path)? {
                    packs.push(p);
                }
            }
        }
        let inner = Inner { packs, ..Default::default() };
        let loose = fs::read_dir(dir.join("objects"))?.flatten().any(|e| e.file_type().is_ok_and(|t| t.is_dir()));
        Ok(Store {
            dir: dir.to_path_buf(),
            inner: Arc::new(Mutex::new(inner)),
            loose_present: Arc::new(std::sync::atomic::AtomicBool::new(loose)),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn may_be_loose(&self) -> bool {
        self.loose_present.load(Ordering::Relaxed)
    }

    fn path_for(&self, h: &Hash) -> PathBuf {
        let hex = h.to_string();
        self.dir.join("objects").join(&hex[..2]).join(&hex[2..])
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Change the early-flush threshold of batches (tests, low-memory use).
    pub fn set_batch_flush(&self, bytes: usize) {
        self.lock().flush_at = Some(bytes);
    }

    /// Start (or nest into) a write batch.
    pub fn begin(&self) {
        self.lock().batch.get_or_insert_with(Batch::default).depth += 1;
    }

    /// End a batch level; the outermost one writes the pack.
    pub fn finish(&self) -> Result<()> {
        let mut inner = self.lock();
        let Some(b) = inner.batch.as_mut() else { return Ok(()) };
        b.depth -= 1;
        if b.depth > 0 {
            return Ok(());
        }
        let b = inner.batch.take().expect("batch");
        if b.objects.is_empty() {
            return Ok(());
        }
        let pack = write_pack(&self.dir, &b.objects)?;
        inner.packs.push(pack);
        Ok(())
    }

    /// Drop the open batch and its objects (e.g. after an error), including
    /// packs it flushed early.
    pub fn abort(&self) {
        let mut inner = self.lock();
        let Some(b) = inner.batch.take() else { return };
        if b.flushed.is_empty() {
            return;
        }
        inner.packs.retain(|p| !b.flushed.iter().any(|(pp, _)| *pp == p.pack_path));
        inner.cache.clear();
        for (pp, ip) in b.flushed {
            let _ = fs::remove_file(ip);
            let _ = fs::remove_file(pp);
        }
    }

    /// Run `f` in a batch: finish on success, abort on error.
    pub fn batch<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.begin();
        match f() {
            Ok(v) => {
                self.finish()?;
                Ok(v)
            }
            Err(e) => {
                self.abort();
                Err(e)
            }
        }
    }

    pub fn put(&self, obj: &Object) -> Result<Hash> {
        self.put_with_base(obj, None)
    }

    /// `put`, and inside a batch store it as a delta against `base` (a
    /// similar object, e.g. the previous version of the same file) when that
    /// is clearly smaller.
    pub fn put_with_base(&self, obj: &Object, base: Option<Hash>) -> Result<Hash> {
        let bytes = bincode::serialize(obj).map_err(|e| Error::Encode(e.to_string()))?;
        let h = Hash::of(&bytes);
        let in_batch = {
            let inner = self.lock();
            let in_pack = inner.locate(&h).is_some();
            match &inner.batch {
                Some(b) => {
                    if b.contains(&h) || in_pack {
                        return Ok(h);
                    }
                    true
                }
                None if in_pack => return Ok(h),
                None => false,
            }
        };
        // An intact loose copy is enough; a corrupt one is replaced (in the pack).
        if in_batch && self.may_be_loose() && self.path_for(&h).exists() && self.loose_ok(&h) {
            return Ok(h);
        }
        if in_batch {
            let entry = match base.filter(|b| *b != h) {
                Some(base) => self.delta_entry(&bytes, &base)?,
                None => None,
            };
            let entry = entry.unwrap_or_else(|| {
                let mut e = Vec::with_capacity(bytes.len() + 1);
                e.push(ENTRY_PLAIN);
                e.extend_from_slice(&bytes);
                e
            });
            let mut inner = self.lock();
            if bytes.len() >= DECODED_MIN && base.is_some() {
                // Likely the base of the next version of the same file.
                inner.decoded_put(h, Arc::new(bytes.clone()));
            }
            let flush_at = inner.flush_at.unwrap_or(BATCH_FLUSH);
            let b = inner.batch.as_mut().expect("batch still open");
            if !b.index.contains_key(&h) {
                b.buffered += entry.len();
                b.index.insert(h, b.objects.len());
                b.objects.push((h, entry));
            }
            if b.buffered > flush_at && b.flushing.is_none() {
                // Write the pack outside the lock; the entries stay readable
                // through `flushing` until it is registered.
                let objects = Arc::new(std::mem::take(&mut b.objects));
                let index = std::mem::take(&mut b.index);
                b.buffered = 0;
                b.flushing = Some((objects.clone(), index));
                drop(inner);
                let written = write_pack(&self.dir, &objects);
                let mut inner = self.lock();
                let pack = match written {
                    Ok(p) => p,
                    Err(e) => {
                        // Put the entries back so the batch stays complete.
                        if let Some(b) = inner.batch.as_mut() {
                            if let Some((objs, _)) = b.flushing.take() {
                                for (h, e) in objs.iter() {
                                    if !b.index.contains_key(h) {
                                        b.index.insert(*h, b.objects.len());
                                        b.objects.push((*h, e.clone()));
                                    }
                                }
                            }
                        }
                        return Err(e);
                    }
                };
                match inner.batch.as_mut() {
                    Some(b) => {
                        b.flushing = None;
                        b.flushed.push((pack.pack_path.clone(), pack.idx_path.clone()));
                        inner.packs.push(pack);
                    }
                    None => {
                        // Aborted meanwhile: the pack belongs to nothing.
                        let _ = fs::remove_file(&pack.idx_path);
                        let _ = fs::remove_file(&pack.pack_path);
                    }
                }
            }
            return Ok(h);
        }
        let path = self.path_for(&h);
        // An existing file that fails to decode is treated as absent and rewritten.
        if path.exists() && self.get(&h).is_ok() {
            return Ok(h);
        }
        let parent = path.parent().expect("object path has parent");
        self.loose_present.store(true, Ordering::Relaxed);
        fs::create_dir_all(parent)?;
        let compressed = zstd::encode_all(&bytes[..], 3)?;
        write_synced(&path, &compressed)?;
        Ok(h)
    }

    fn loose_ok(&self, h: &Hash) -> bool {
        fs::read(self.path_for(h)).is_ok_and(|b| zstd::decode_all(&b[..]).is_ok_and(|raw| Hash::of(&raw) == *h))
    }

    /// Load packs written by another process since this store was opened.
    fn rescan(&self) -> Result<bool> {
        let pdir = self.dir.join("packs");
        if !pdir.is_dir() {
            return Ok(false);
        }
        let mut inner = self.lock();
        let known: std::collections::HashSet<PathBuf> = inner.packs.iter().map(|p| p.idx_path.clone()).collect();
        let mut added = false;
        for e in fs::read_dir(&pdir)? {
            let idx_path = e?.path();
            if idx_path.extension().is_some_and(|x| x == "idx") && !known.contains(&idx_path) {
                if let Some(p) = load_pack(&idx_path, &idx_path.with_extension("pack"))? {
                    inner.packs.push(p);
                    added = true;
                }
            }
        }
        Ok(added)
    }

    /// Re-store `h` (an object written in the open batch) as a delta against
    /// `base` when that is clearly smaller. For objects whose similar
    /// predecessor is only known after writing (CST nodes of the same anchor).
    pub fn rebase(&self, h: &Hash, base: &Hash, min_len: usize) -> Result<()> {
        let raw = {
            let inner = self.lock();
            let Some(b) = &inner.batch else { return Ok(()) };
            let Some(&i) = b.index.get(h) else { return Ok(()) };
            let e = &b.objects[i].1;
            if e.first() != Some(&ENTRY_PLAIN) || e.len() < min_len {
                return Ok(());
            }
            e[1..].to_vec()
        };
        if let Some(d) = self.delta_entry(&raw, base)? {
            let mut inner = self.lock();
            if let Some(b) = inner.batch.as_mut() {
                if let Some(&i) = b.index.get(h) {
                    b.buffered = b.buffered.saturating_sub(b.objects[i].1.len()) + d.len();
                    b.objects[i].1 = d;
                }
            }
        }
        Ok(())
    }

    /// A delta entry for `bytes` against `base`, when much smaller than
    /// compressing it alone and the chain stays short.
    fn delta_entry(&self, bytes: &[u8], base: &Hash) -> Result<Option<Vec<u8>>> {
        let depth = match self.entry(base) {
            Ok(Entry::Loose(_)) => 0,
            Ok(Entry::Packed(e)) if e.first() != Some(&ENTRY_PLAIN) => delta_parts(&e).map_or(MAX_DELTA_DEPTH, |p| p.0),
            Ok(Entry::Packed(_)) => 0,
            Err(Error::MissingObject(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        if depth >= MAX_DELTA_DEPTH {
            return Ok(None);
        }
        let Ok(dict) = self.raw_shared(base) else { return Ok(None) };
        let Some(patch) = compress_with_prefix(&dict, bytes) else { return Ok(None) };
        // A plain entry is compressed again inside its pack block (often to
        // ~1/8 of raw), so a patch must beat that. Under 1/16 of the raw size
        // it always wins; otherwise compare with compressing the object alone
        // (and require half of it, for the block's extra gain).
        if patch.len() + DELTA_K_HEADER >= bytes.len() / 16 {
            let alone = zstd::bulk::compress(bytes, 1)?.len();
            if patch.len() + DELTA_K_HEADER >= alone / 2 {
                return Ok(None);
            }
        }
        let mut e = Vec::with_capacity(patch.len() + DELTA_K_HEADER);
        e.push(ENTRY_DELTA_K);
        e.push(depth + 1);
        e.push(kind_of_raw(bytes));
        e.extend_from_slice(&base.0);
        e.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        e.extend_from_slice(&patch);
        Ok(Some(e))
    }

    /// Stored form of `h`: from the batch, a loose file, or a pack.
    fn entry(&self, h: &Hash) -> Result<Entry> {
        {
            let inner = self.lock();
            if let Some(e) = inner.batch.as_ref().and_then(|b| b.get(h)) {
                return Ok(Entry::Packed(e.to_vec()));
            }
        }
        // Packs before loose files: a pack copy was verified when written,
        // and replaces a corrupt loose file.
        if let Some(e) = self.packed_entry(h)? {
            return Ok(Entry::Packed(e));
        }
        if self.may_be_loose() {
            match fs::read(self.path_for(h)) {
                Ok(b) => return Ok(Entry::Loose(b)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        if self.rescan()? {
            let mut inner = self.lock();
            if let Some((p, loc)) = inner.locate(h) {
                return Ok(Entry::Packed(inner.read_entry(p, loc)?));
            }
        }
        Err(Error::MissingObject(*h))
    }

    /// A pack entry, reading and decompressing its block outside the lock.
    fn packed_entry(&self, h: &Hash) -> Result<Option<Vec<u8>>> {
        let (key, file, loc) = {
            let inner = self.lock();
            let Some((p, loc)) = inner.locate(h) else { return Ok(None) };
            let key = (inner.packs[p].id, loc.block_off);
            if let Some((_, b)) = inner.cache.iter().find(|(k, _)| *k == key) {
                return Ok(Some(slice_entry(b, loc)?));
            }
            (key, inner.packs[p].file.clone(), loc)
        };
        let mut buf = vec![0u8; loc.block_len as usize];
        read_at(&file, &mut buf, loc.block_off)?;
        let raw = Arc::new(zstd::decode_all(&buf[..]).map_err(|_| Error::Encode("corrupt pack block".into()))?);
        let e = slice_entry(&raw, loc)?;
        let mut inner = self.lock();
        if !inner.cache.iter().any(|(k, _)| *k == key) {
            inner.cache.push_front((key, raw));
            inner.cache.truncate(BLOCK_CACHE);
        }
        Ok(Some(e))
    }

    /// Uncompressed (bincode) bytes of `h`, resolving delta chains.
    fn raw_bytes(&self, h: &Hash) -> Result<Vec<u8>> {
        Ok(self.raw_shared(h)?.as_ref().clone())
    }

    /// `raw_bytes` through the decoded-object cache (delta chains are then
    /// resolved once, not on every read of a later version).
    fn raw_shared(&self, h: &Hash) -> Result<Arc<Vec<u8>>> {
        if let Some(v) = self.lock().decoded_get(h) {
            return Ok(v);
        }
        let bytes = match self.entry(h)? {
            Entry::Loose(b) => zstd::decode_all(&b[..]).map_err(|_| Error::CorruptObject(*h))?,
            Entry::Packed(e) => self.decode_entry(h, &e)?,
        };
        if Hash::of(&bytes) != *h {
            return Err(Error::CorruptObject(*h));
        }
        let v = Arc::new(bytes);
        self.lock().decoded_put(*h, v.clone());
        Ok(v)
    }

    fn decode_entry(&self, h: &Hash, e: &[u8]) -> Result<Vec<u8>> {
        let corrupt = || Error::CorruptObject(*h);
        match e.first() {
            Some(&ENTRY_PLAIN) => Ok(e[1..].to_vec()),
            _ => {
                let (_, _, base, len, patch) = delta_parts(e).ok_or_else(corrupt)?;
                let dict = self.raw_shared(&base)?;
                decompress_with_prefix(&dict, patch, len).ok_or_else(corrupt)
            }
        }
    }

    pub fn get(&self, h: &Hash) -> Result<Object> {
        let bytes = self.raw_bytes(h)?;
        bincode::deserialize(&bytes).map_err(|e| Error::Encode(e.to_string()))
    }

    pub fn has(&self, h: &Hash) -> bool {
        let inner = self.lock();
        inner.batch.as_ref().is_some_and(|b| b.contains(h))
            || inner.locate(h).is_some()
            || (self.may_be_loose() && self.path_for(h).exists())
    }

    /// Every stored object whose hex hash starts with `prefix`
    /// (case-insensitive): pack indexes are binary-searched, and only the
    /// loose directory for the first two hex digits is read.
    pub fn find_prefix(&self, prefix: &str) -> Result<Vec<Hash>> {
        let prefix = prefix.to_ascii_lowercase();
        if prefix.len() < 2 || !prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(Vec::new());
        }
        // Lower bound: the prefix padded with zeros.
        let mut low = [0u8; 32];
        for (i, b) in low.iter_mut().enumerate() {
            let hi = prefix.as_bytes().get(2 * i).map_or(0, |c| (*c as char).to_digit(16).unwrap_or(0) as u8);
            let lo = prefix.as_bytes().get(2 * i + 1).map_or(0, |c| (*c as char).to_digit(16).unwrap_or(0) as u8);
            *b = hi << 4 | lo;
        }
        let matches = |h: &Hash| h.to_string().starts_with(&prefix);
        let mut out: Vec<Hash> = Vec::new();
        self.rescan()?;
        {
            let inner = self.lock();
            if let Some(b) = &inner.batch {
                out.extend(b.index.keys().filter(|h| matches(h)));
            }
            for p in &inner.packs {
                let start = p.index.partition_point(|(h, _)| h.0 < low);
                out.extend(p.index[start..].iter().map(|(h, _)| *h).take_while(|h| matches(h)));
            }
        }
        let dir = self.dir.join("objects").join(&prefix[..2]);
        if let Ok(rd) = fs::read_dir(&dir) {
            for f in rd.flatten() {
                if let Ok(h) = format!("{}{}", &prefix[..2], f.file_name().to_string_lossy()).parse::<Hash>() {
                    if matches(&h) {
                        out.push(h);
                    }
                }
            }
        }
        out.sort_by_key(|h| h.0);
        out.dedup();
        Ok(out)
    }

    /// Hashes and paths of all loose objects.
    fn loose(&self) -> Result<Vec<(Hash, PathBuf)>> {
        let mut out = Vec::new();
        for d in fs::read_dir(self.dir.join("objects"))? {
            let d = d?;
            if !d.file_type()?.is_dir() {
                continue;
            }
            let prefix = d.file_name().to_string_lossy().to_string();
            for f in fs::read_dir(d.path())? {
                let f = f?;
                let name = f.file_name().to_string_lossy().to_string();
                if let Ok(h) = format!("{prefix}{name}").parse::<Hash>() {
                    out.push((h, f.path()));
                }
            }
        }
        Ok(out)
    }

    /// Every pack entry: (hash, uncompressed entry, approximate stored bytes).
    fn pack_entries(&self) -> Result<Vec<(Hash, Vec<u8>, u64)>> {
        let mut inner = self.lock();
        let mut locs: Vec<(usize, Hash, Loc)> = Vec::new();
        for (i, p) in inner.packs.iter().enumerate() {
            locs.extend(p.index.iter().map(|(h, l)| (i, *h, *l)));
        }
        // Block order: each block is decompressed once.
        locs.sort_by_key(|(i, _, l)| (*i, l.block_off, l.inner_off));
        let mut out = Vec::with_capacity(locs.len());
        for (i, h, l) in locs {
            let block = inner.block(i, l)?;
            let (s, e) = (l.inner_off as usize, l.inner_off as usize + l.len as usize);
            let entry = block.get(s..e).ok_or_else(|| Error::Encode("corrupt pack index".into()))?.to_vec();
            let stored = l.len as u64 * l.block_len as u64 / (block.len() as u64).max(1);
            out.push((h, entry, stored));
        }
        Ok(out)
    }

    /// Call `f(hash, stored bytes (approximate for packed objects),
    /// uncompressed bytes)` for every object, once per place it is stored.
    pub fn for_each_object(&self, mut f: impl FnMut(&Hash, usize, &[u8])) -> Result<()> {
        for (h, p) in self.loose()? {
            let b = fs::read(p)?;
            if let Ok(raw) = zstd::decode_all(&b[..]) {
                f(&h, b.len(), &raw);
            }
        }
        for (h, e, stored) in self.pack_entries()? {
            if let Ok(raw) = self.decode_entry(&h, &e) {
                f(&h, stored as usize, &raw);
            }
        }
        Ok(())
    }

    pub fn stats(&self) -> Result<StoreStats> {
        let mut s = StoreStats::default();
        for (_, p) in self.loose()? {
            s.loose_objects += 1;
            s.loose_bytes += fs::metadata(p)?.len();
        }
        let inner = self.lock();
        for p in &inner.packs {
            s.packs += 1;
            s.packed_objects += p.index.len() as u64;
            let size = |q: &Path| fs::metadata(q).map_or(0, |m| m.len());
            s.pack_bytes += size(&p.pack_path) + size(&p.idx_path);
        }
        Ok(s)
    }

    /// When there are more than `max_packs` packs, merge all but the largest
    /// into one. Keeps lookups and open files bounded during long imports
    /// without rewriting the biggest pack.
    pub fn consolidate(&self, max_packs: usize) -> Result<bool> {
        let mut inner = self.lock();
        if inner.batch.is_some() || inner.packs.len() <= max_packs {
            return Ok(false);
        }
        // Tiered: merge the run of smallest packs whose total stays under half
        // of the next size up (like LSM compaction), so big packs are rarely
        // rewritten; without such a run, merge the smaller half.
        let size = |p: &Pack| fs::metadata(&p.pack_path).map_or(p.index.len() as u64, |m| m.len());
        let mut order: Vec<(u64, usize)> = inner.packs.iter().enumerate().map(|(i, p)| (size(p), i)).collect();
        order.sort_unstable();
        let mut k = 0;
        let mut sum = 0u64;
        for j in 0..order.len() - 1 {
            sum += order[j].0;
            if j >= 1 && sum <= order[j + 1].0 / 2 {
                k = j + 1;
            }
        }
        if k < 2 {
            k = (order.len() / 2).max(2);
        }
        let merge: std::collections::HashSet<usize> = order[..k].iter().map(|(_, i)| *i).collect();
        let mut objects = Vec::new();
        let mut seen: HashMap<Hash, ()> = HashMap::new();
        for i in 0..inner.packs.len() {
            if !merge.contains(&i) {
                continue;
            }
            let mut locs: Vec<(Hash, Loc)> = inner.packs[i].index.clone();
            locs.sort_by_key(|(_, l)| (l.block_off, l.inner_off));
            for (h, l) in locs {
                if seen.insert(h, ()).is_none() {
                    objects.push((h, inner.read_entry(i, l)?));
                }
            }
        }
        let pack = write_pack(&self.dir, &objects)?;
        let old: Vec<Pack> = inner.packs.drain(..).collect();
        for (i, p) in old.into_iter().enumerate() {
            if !merge.contains(&i) {
                inner.packs.push(p);
            } else if p.pack_path != pack.pack_path {
                let _ = fs::remove_file(&p.idx_path);
                let _ = fs::remove_file(&p.pack_path);
            }
        }
        inner.packs.push(pack);
        inner.cache.clear();
        Ok(true)
    }

    /// The kind of a packed object, from its pack index (`None`: not packed
    /// or recorded as unknown).
    pub fn packed_kind(&self, h: &Hash) -> Option<u8> {
        let inner = self.lock();
        if let Some(e) = inner.batch.as_ref().and_then(|b| b.get(h)) {
            return Some(entry_kind(e)).filter(|k| *k != kind::UNKNOWN);
        }
        inner.locate(h).map(|(_, l)| l.kind).filter(|k| *k != kind::UNKNOWN)
    }

    /// The base object a packed delta entry depends on.
    pub fn delta_base(&self, h: &Hash) -> Result<Option<Hash>> {
        Ok(match self.entry(h)? {
            Entry::Packed(e) => delta_parts(&e).map(|p| p.2),
            Entry::Loose(_) => None,
        })
    }

    /// Repack: every loose object and every pack go into one new pack; the
    /// old files are removed. Nothing is pruned. Returns the object count.
    pub fn gc(&self) -> Result<usize> {
        self.repack(None)
    }

    /// Repack keeping only `keep` (which must include the delta bases of
    /// kept objects). Returns the number of objects kept.
    pub fn gc_retain(&self, keep: &std::collections::HashSet<Hash>) -> Result<usize> {
        self.repack(Some(keep))
    }

    fn repack(&self, keep: Option<&std::collections::HashSet<Hash>>) -> Result<usize> {
        // Nothing to fold and nothing to drop: leave the single pack alone.
        self.rescan()?;
        {
            let inner = self.lock();
            let one_pack = inner.packs.len() <= 1 && inner.batch.is_none();
            let all_kept = keep.is_none_or(|k| inner.packs.iter().all(|p| p.index.iter().all(|(h, _)| k.contains(h))));
            if one_pack && all_kept && self.loose()?.is_empty() {
                return Ok(inner.packs.iter().map(|p| p.index.len()).sum());
            }
        }
        if self.lock().batch.is_some() {
            return Err(Error::Encode("gc during a write batch".into()));
        }
        self.rescan()?;
        let included: Vec<PathBuf> = self.lock().packs.iter().map(|p| p.pack_path.clone()).collect();
        let mut seen: HashMap<Hash, ()> = HashMap::new();
        let mut objects: Vec<(Hash, Vec<u8>)> = Vec::new();
        let mut loose = self.loose()?;
        // Only intact objects move into the pack; corrupt loose files stay.
        loose.retain(|(h, p)| {
            let Ok(bytes) = fs::read(p) else { return false };
            let Ok(raw) = zstd::decode_all(&bytes[..]) else { return false };
            if Hash::of(&raw) != *h {
                return false;
            }
            if keep.is_some_and(|k| !k.contains(h)) {
                return true; // dropped: the loose file is removed below
            }
            if seen.insert(*h, ()).is_none() {
                let mut e = Vec::with_capacity(raw.len() + 1);
                e.push(ENTRY_PLAIN);
                e.extend_from_slice(&raw);
                objects.push((*h, e));
            }
            true
        });
        for (h, e, _) in self.pack_entries()? {
            if keep.is_some_and(|k| !k.contains(&h)) {
                continue;
            }
            if seen.insert(h, ()).is_none() {
                objects.push((h, e));
            }
        }
        let n = objects.len();
        if n == 0 && keep.is_none() {
            return Ok(0);
        }
        let mut inner = self.lock();
        let pack = if objects.is_empty() { None } else { Some(write_pack(&self.dir, &objects)?) };
        let new_path = pack.as_ref().map(|p| p.pack_path.clone());
        // Only the packs read above are replaced; one written meanwhile stays.
        let old: Vec<Pack> = inner.packs.drain(..).collect();
        for p in old {
            if Some(&p.pack_path) == new_path.as_ref() {
                continue;
            }
            if included.contains(&p.pack_path) {
                let _ = fs::remove_file(&p.idx_path);
                let _ = fs::remove_file(&p.pack_path);
            } else {
                inner.packs.push(p);
            }
        }
        inner.packs.extend(pack);
        inner.cache.clear();
        drop(inner);
        for (_, p) in loose {
            let _ = fs::remove_file(&p);
            if let Some(d) = p.parent() {
                let _ = fs::remove_dir(d);
            }
        }
        Ok(n)
    }
}

fn slice_entry(block: &[u8], loc: Loc) -> Result<Vec<u8>> {
    let (s, e) = (loc.inner_off as usize, loc.inner_off as usize + loc.len as usize);
    block.get(s..e).map(<[u8]>::to_vec).ok_or_else(|| Error::Encode("corrupt pack index".into()))
}

/// zstd "patch-from": compress `data` referencing `prefix` (the base
/// object's bytes) with a window covering both and long-distance matching.
fn compress_with_prefix(prefix: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    use zstd::zstd_safe::{CCtx, CParameter};
    let mut c = CCtx::create();
    c.set_parameter(CParameter::CompressionLevel(3)).ok()?;
    c.set_parameter(CParameter::WindowLog(window_log(prefix.len() + data.len()))).ok()?;
    // Long-distance matching only pays for large inputs.
    c.set_parameter(CParameter::EnableLongDistanceMatching(prefix.len() + data.len() > 1 << 20)).ok()?;
    c.ref_prefix(prefix).ok()?;
    let mut out: Vec<u8> = Vec::with_capacity(zstd::zstd_safe::compress_bound(data.len()));
    c.compress2(&mut out, data).ok()?;
    Some(out)
}

fn decompress_with_prefix(prefix: &[u8], payload: &[u8], len: usize) -> Option<Vec<u8>> {
    use zstd::zstd_safe::{DCtx, DParameter};
    let mut d = DCtx::create();
    d.set_parameter(DParameter::WindowLogMax(31)).ok()?;
    d.ref_prefix(prefix).ok()?;
    let mut out: Vec<u8> = Vec::with_capacity(len);
    d.decompress(&mut out, payload).ok()?;
    (out.len() == len).then_some(out)
}

/// zstd window large enough to reach back into the prefix.
fn window_log(n: usize) -> u32 {
    (usize::BITS - n.max(1 << 10).leading_zeros()).clamp(10, 31)
}

fn load_pack(idx_path: &Path, pack_path: &Path) -> Result<Option<Pack>> {
    let Ok(idx) = fs::read(idx_path) else { return Ok(None) };
    let Ok(file) = fs::File::open(pack_path) else { return Ok(None) };
    if idx.len() < 12 {
        return Ok(None);
    }
    let width = match &idx[..8] {
        m if m == IDX_MAGIC => IDX_ENTRY,
        m if m == IDX_MAGIC_V2 => IDX_ENTRY_V2,
        _ => return Ok(None),
    };
    let n = u32::from_le_bytes(idx[8..12].try_into().expect("4 bytes")) as usize;
    if idx.len() != 12 + n * width {
        return Ok(None);
    }
    let u32_at = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"));
    let mut index = Vec::with_capacity(n);
    for k in 0..n {
        let e = &idx[12 + k * width..12 + (k + 1) * width];
        let mut h = [0u8; 32];
        h.copy_from_slice(&e[..32]);
        let loc = Loc {
            block_off: u64::from_le_bytes(e[32..40].try_into().expect("8 bytes")),
            block_len: u32_at(e, 40),
            inner_off: u32_at(e, 44),
            len: u32_at(e, 48),
            kind: if width == IDX_ENTRY { e[52] } else { kind::UNKNOWN },
        };
        index.push((Hash(h), loc));
    }
    index.sort_by_key(|a| a.0 .0);
    let id = PACK_IDS.fetch_add(1, Ordering::Relaxed);
    Ok(Some(Pack { id, file: Arc::new(file), index, pack_path: pack_path.to_path_buf(), idx_path: idx_path.to_path_buf() }))
}

/// Write `objects` (uncompressed entries) as zstd blocks + index. The index
/// is written last, so a crash leaves at most an unreferenced pack file.
fn write_pack(dir: &Path, objects: &[(Hash, Vec<u8>)]) -> Result<Pack> {
    let pdir = dir.join("packs");
    fs::create_dir_all(&pdir)?;
    let mut data: Vec<u8> = Vec::new();
    let mut index: Vec<(Hash, Loc)> = Vec::with_capacity(objects.len());
    let mut namer = blake3::Hasher::new();
    let mut block: Vec<u8> = Vec::new();
    let mut members: Vec<(Hash, u32, u32, u8)> = Vec::new();
    fn flush(
        block: &mut Vec<u8>,
        members: &mut Vec<(Hash, u32, u32, u8)>,
        data: &mut Vec<u8>,
        index: &mut Vec<(Hash, Loc)>,
    ) -> Result<()> {
        if members.is_empty() {
            return Ok(());
        }
        let z = zstd::bulk::compress(block, 3)?;
        let block_len = u32::try_from(z.len()).map_err(|_| Error::Encode("pack block over 4 GiB".into()))?;
        let block_off = data.len() as u64;
        data.extend_from_slice(&z);
        for (h, off, len, kind) in members.drain(..) {
            index.push((h, Loc { block_off, block_len, inner_off: off, len, kind }));
        }
        block.clear();
        Ok(())
    }
    for (h, e) in objects {
        let len = u32::try_from(e.len()).map_err(|_| Error::Encode("object over 4 GiB".into()))?;
        if !block.is_empty() && block.len() + e.len() > BLOCK_TARGET {
            flush(&mut block, &mut members, &mut data, &mut index)?;
        }
        members.push((*h, block.len() as u32, len, entry_kind(e)));
        block.extend_from_slice(e);
        namer.update(&h.0);
    }
    flush(&mut block, &mut members, &mut data, &mut index)?;
    index.sort_by_key(|a| a.0 .0);
    let name = namer.finalize().to_hex().to_string();
    let pack_path = pdir.join(format!("pack-{name}.pack"));
    let idx_path = pdir.join(format!("pack-{name}.idx"));
    let mut idx = Vec::with_capacity(12 + index.len() * IDX_ENTRY);
    idx.extend_from_slice(IDX_MAGIC);
    idx.extend_from_slice(&(index.len() as u32).to_le_bytes());
    for (h, l) in &index {
        idx.extend_from_slice(&h.0);
        idx.extend_from_slice(&l.block_off.to_le_bytes());
        idx.extend_from_slice(&l.block_len.to_le_bytes());
        idx.extend_from_slice(&l.inner_off.to_le_bytes());
        idx.extend_from_slice(&l.len.to_le_bytes());
        idx.push(l.kind);
    }
    write_synced(&pack_path, &data)?;
    write_synced(&idx_path, &idx)?;
    mark_format_3(dir);
    let file = Arc::new(fs::File::open(&pack_path)?);
    let id = PACK_IDS.fetch_add(1, Ordering::Relaxed);
    Ok(Pack { id, file, index, pack_path, idx_path })
}

fn write_synced(path: &Path, bytes: &[u8]) -> Result<()> {
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".tmp-{}-{}", std::process::id(), n));
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(res?)
}

/// A repository with packs needs a reader that knows them.
fn mark_format_3(dir: &Path) {
    let f = dir.join("format");
    if fs::read_to_string(&f).is_ok_and(|s| s.trim() == "2") {
        let _ = fs::write(&f, "3\n");
    }
}
