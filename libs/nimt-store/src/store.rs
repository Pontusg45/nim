use crate::error::{Error, Result};
use crate::hash::Hash;
use crate::object::Object;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Content-addressed object store rooted at a `.nimt` directory.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn open(dir: &Path) -> Result<Store> {
        fs::create_dir_all(dir.join("objects"))?;
        Ok(Store { dir: dir.to_path_buf() })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path_for(&self, h: &Hash) -> PathBuf {
        let hex = h.to_string();
        self.dir.join("objects").join(&hex[..2]).join(&hex[2..])
    }

    pub fn put(&self, obj: &Object) -> Result<Hash> {
        let bytes = bincode::serialize(obj).map_err(|e| Error::Encode(e.to_string()))?;
        let h = Hash::of(&bytes);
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

    pub fn get(&self, h: &Hash) -> Result<Object> {
        let path = self.path_for(h);
        let compressed = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(Error::MissingObject(*h))
            }
            Err(e) => return Err(e.into()),
        };
        let bytes = zstd::decode_all(&compressed[..])?;
        if Hash::of(&bytes) != *h {
            return Err(Error::CorruptObject(*h));
        }
        bincode::deserialize(&bytes).map_err(|e| Error::Encode(e.to_string()))
    }

    pub fn has(&self, h: &Hash) -> bool {
        self.path_for(h).exists()
    }
}
