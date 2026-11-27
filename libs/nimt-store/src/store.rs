use crate::error::{Error, Result};
use crate::hash::Hash;
use crate::object::Object;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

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
        if path.exists() {
            return Ok(h);
        }
        let parent = path.parent().expect("object path has parent");
        fs::create_dir_all(parent)?;
        let compressed = zstd::encode_all(&bytes[..], 3)?;
        let tmp = parent.join(format!(".tmp-{}-{}", std::process::id(), &h.to_string()[..16]));
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&compressed)?;
        }
        fs::rename(&tmp, &path)?;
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
        bincode::deserialize(&bytes).map_err(|e| Error::Encode(e.to_string()))
    }

    pub fn has(&self, h: &Hash) -> bool {
        self.path_for(h).exists()
    }
}
