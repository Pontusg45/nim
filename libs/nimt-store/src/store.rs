use crate::error::{Error, Result};
use crate::hash::Hash;
use crate::object::Object;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const IDX_MAGIC: &[u8; 8] = b"NIMTIDX1";
/// Bytes per index entry: hash, offset (u64), length (u32).
const IDX_ENTRY: usize = 32 + 8 + 4;

/// Content-addressed object store rooted at a `.nimt` directory.
///
/// Objects are zstd-compressed bincode. Outside a batch, `put` writes a loose
/// file (`objects/ab/cdef…`, fsynced). Inside a batch (`begin` … `finish`)
/// new objects are buffered and written as one pack (`packs/pack-*.pack` +
/// `.idx`) with one fsync each, which is how commits write.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    inner: Arc<Mutex<Inner>>,
}

#[derive(Debug, Default)]
struct Inner {
    packs: Vec<Pack>,
    batch: Option<Batch>,
}

#[derive(Debug)]
struct Pack {
    file: fs::File,
    /// Sorted by hash: (hash, offset, len).
    index: Vec<(Hash, u64, u32)>,
    pack_path: PathBuf,
    idx_path: PathBuf,
}

impl Pack {
    fn find(&self, h: &Hash) -> Option<(u64, u32)> {
        self.index.binary_search_by(|e| e.0 .0.cmp(&h.0)).ok().map(|i| (self.index[i].1, self.index[i].2))
    }

    fn read(&self, off: u64, len: u32) -> std::io::Result<Vec<u8>> {
        let mut buf = vec![0u8; len as usize];
        read_at(&self.file, &mut buf, off)?;
        Ok(buf)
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

#[derive(Debug, Default)]
struct Batch {
    depth: usize,
    /// Compressed objects in insertion order.
    objects: Vec<(Hash, Vec<u8>)>,
    index: HashMap<Hash, usize>,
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
        Ok(Store { dir: dir.to_path_buf(), inner: Arc::new(Mutex::new(Inner { packs, batch: None })) })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path_for(&self, h: &Hash) -> PathBuf {
        let hex = h.to_string();
        self.dir.join("objects").join(&hex[..2]).join(&hex[2..])
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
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
        let pack = write_pack(&self.dir, b.objects)?;
        inner.packs.push(pack);
        Ok(())
    }

    /// Drop the open batch and its objects (e.g. after an error).
    pub fn abort(&self) {
        self.lock().batch = None;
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
        let bytes = bincode::serialize(obj).map_err(|e| Error::Encode(e.to_string()))?;
        let h = Hash::of(&bytes);
        {
            let mut inner = self.lock();
            let in_pack = inner.packs.iter().any(|p| p.find(&h).is_some());
            if let Some(b) = inner.batch.as_mut() {
                if b.index.contains_key(&h) || in_pack || self.path_for(&h).exists() {
                    return Ok(h);
                }
                let compressed = zstd::encode_all(&bytes[..], 3)?;
                b.index.insert(h, b.objects.len());
                b.objects.push((h, compressed));
                return Ok(h);
            }
            if in_pack {
                return Ok(h);
            }
        }
        let path = self.path_for(&h);
        // An existing file that fails to decode is treated as absent and rewritten.
        if path.exists() && self.get(&h).is_ok() {
            return Ok(h);
        }
        let parent = path.parent().expect("object path has parent");
        fs::create_dir_all(parent)?;
        let compressed = zstd::encode_all(&bytes[..], 3)?;
        let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".tmp-{}-{}", std::process::id(), n));
        let write = || -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&compressed)?;
            f.sync_all()?;
            fs::rename(&tmp, &path)
        };
        if let Err(e) = write() {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(h)
    }

    /// Compressed bytes of `h`, from the batch, a loose file or a pack.
    fn raw(&self, h: &Hash) -> Result<Vec<u8>> {
        {
            let inner = self.lock();
            if let Some(b) = &inner.batch {
                if let Some(&i) = b.index.get(h) {
                    return Ok(b.objects[i].1.clone());
                }
            }
        }
        match fs::read(self.path_for(h)) {
            Ok(b) => return Ok(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let inner = self.lock();
        for p in inner.packs.iter().rev() {
            if let Some((off, len)) = p.find(h) {
                return Ok(p.read(off, len)?);
            }
        }
        Err(Error::MissingObject(*h))
    }

    pub fn get(&self, h: &Hash) -> Result<Object> {
        let compressed = self.raw(h)?;
        let bytes = zstd::decode_all(&compressed[..]).map_err(|_| Error::CorruptObject(*h))?;
        if Hash::of(&bytes) != *h {
            return Err(Error::CorruptObject(*h));
        }
        bincode::deserialize(&bytes).map_err(|e| Error::Encode(e.to_string()))
    }

    pub fn has(&self, h: &Hash) -> bool {
        let inner = self.lock();
        inner.batch.as_ref().is_some_and(|b| b.index.contains_key(h))
            || inner.packs.iter().any(|p| p.find(h).is_some())
            || self.path_for(h).exists()
    }

    /// Hashes of all loose objects.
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
            s.pack_bytes += fs::metadata(&p.pack_path)?.len() + fs::metadata(&p.idx_path)?.len();
        }
        Ok(s)
    }

    /// Repack: every loose object and every pack go into one new pack; the
    /// old files are removed. Nothing is pruned. Returns the object count.
    pub fn gc(&self) -> Result<usize> {
        let mut inner = self.lock();
        if inner.batch.is_some() {
            return Err(Error::Encode("gc during a write batch".into()));
        }
        let mut seen: HashMap<Hash, ()> = HashMap::new();
        let mut objects: Vec<(Hash, Vec<u8>)> = Vec::new();
        let loose = self.loose()?;
        for (h, p) in &loose {
            let bytes = fs::read(p)?;
            // Only intact objects move into the pack.
            let ok = zstd::decode_all(&bytes[..]).is_ok_and(|raw| Hash::of(&raw) == *h);
            if ok && seen.insert(*h, ()).is_none() {
                objects.push((*h, bytes));
            }
        }
        for p in &inner.packs {
            for &(h, off, len) in &p.index {
                if seen.insert(h, ()).is_none() {
                    objects.push((h, p.read(off, len)?));
                }
            }
        }
        let n = objects.len();
        if n == 0 {
            return Ok(0);
        }
        let old: Vec<(PathBuf, PathBuf)> = inner.packs.iter().map(|p| (p.pack_path.clone(), p.idx_path.clone())).collect();
        let pack = write_pack(&self.dir, objects)?;
        let keep = (pack.pack_path.clone(), pack.idx_path.clone());
        inner.packs = vec![pack];
        for (pp, ip) in old {
            if (pp.clone(), ip.clone()) != keep {
                let _ = fs::remove_file(ip);
                let _ = fs::remove_file(pp);
            }
        }
        for (_, p) in loose {
            let _ = fs::remove_file(&p);
            if let Some(d) = p.parent() {
                let _ = fs::remove_dir(d);
            }
        }
        Ok(n)
    }
}

fn load_pack(idx_path: &Path, pack_path: &Path) -> Result<Option<Pack>> {
    let Ok(idx) = fs::read(idx_path) else { return Ok(None) };
    let Ok(file) = fs::File::open(pack_path) else { return Ok(None) };
    if idx.len() < 12 || &idx[..8] != IDX_MAGIC {
        return Ok(None);
    }
    let n = u32::from_le_bytes(idx[8..12].try_into().expect("4 bytes")) as usize;
    if idx.len() != 12 + n * IDX_ENTRY {
        return Ok(None);
    }
    let mut index = Vec::with_capacity(n);
    for k in 0..n {
        let e = &idx[12 + k * IDX_ENTRY..12 + (k + 1) * IDX_ENTRY];
        let mut h = [0u8; 32];
        h.copy_from_slice(&e[..32]);
        let off = u64::from_le_bytes(e[32..40].try_into().expect("8 bytes"));
        let len = u32::from_le_bytes(e[40..44].try_into().expect("4 bytes"));
        index.push((Hash(h), off, len));
    }
    index.sort_by(|a, b| a.0 .0.cmp(&b.0 .0));
    Ok(Some(Pack { file, index, pack_path: pack_path.to_path_buf(), idx_path: idx_path.to_path_buf() }))
}

/// Write `objects` (compressed) as a pack + index. The index is written last,
/// so a crash leaves at most an unreferenced pack file.
fn write_pack(dir: &Path, objects: Vec<(Hash, Vec<u8>)>) -> Result<Pack> {
    let pdir = dir.join("packs");
    fs::create_dir_all(&pdir)?;
    let mut data = Vec::new();
    let mut index = Vec::with_capacity(objects.len());
    let mut namer = blake3::Hasher::new();
    for (h, bytes) in &objects {
        let len = u32::try_from(bytes.len()).map_err(|_| Error::Encode("object over 4 GiB".into()))?;
        index.push((*h, data.len() as u64, len));
        data.extend_from_slice(bytes);
        namer.update(&h.0);
    }
    index.sort_by(|a, b| a.0 .0.cmp(&b.0 .0));
    let name = namer.finalize().to_hex().to_string();
    let pack_path = pdir.join(format!("pack-{name}.pack"));
    let idx_path = pdir.join(format!("pack-{name}.idx"));
    let mut idx = Vec::with_capacity(12 + index.len() * IDX_ENTRY);
    idx.extend_from_slice(IDX_MAGIC);
    idx.extend_from_slice(&(index.len() as u32).to_le_bytes());
    for (h, off, len) in &index {
        idx.extend_from_slice(&h.0);
        idx.extend_from_slice(&off.to_le_bytes());
        idx.extend_from_slice(&len.to_le_bytes());
    }
    write_synced(&pack_path, &data)?;
    write_synced(&idx_path, &idx)?;
    mark_format_3(dir);
    let file = fs::File::open(&pack_path)?;
    Ok(Pack { file, index, pack_path, idx_path })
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
