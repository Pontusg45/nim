use crate::cst::{render_file, store_cst};
use crate::error::{Error, Result};
use crate::hash::Hash;
use crate::object::{ChangeObject, EntryKind, FileObject, Object, TreeEntry, TreeObject};
use crate::store::Store;
use nimt_core::{parser, Language};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const DIR: &str = ".nimt";

#[derive(Debug, Clone)]
pub struct Repo {
    root: PathBuf,
    store: Store,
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
        let store = Store::open(&nimt)?;
        Ok(Repo { root, store })
    }

    pub fn open(start: &Path) -> Result<Repo> {
        let abs = fs::canonicalize(start).map_err(|_| Error::NotARepo(start.to_path_buf()))?;
        let mut cur: Option<&Path> = Some(&abs);
        while let Some(dir) = cur {
            let nimt = dir.join(DIR);
            if nimt.is_dir() {
                let store = Store::open(&nimt)?;
                return Ok(Repo { root: dir.to_path_buf(), store });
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

    fn change(&self, h: &Hash) -> Result<ChangeObject> {
        match self.store.get(h)? {
            Object::Change(c) => Ok(c),
            _ => Err(Error::WrongObjectType { hash: *h, expected: "change" }),
        }
    }

    pub fn commit(&self, message: &str, author: &str) -> Result<Hash> {
        let head = self.head()?;
        let root_tree = self.snapshot()?;
        if let Some(h) = head {
            if self.change(&h)?.root_tree == root_tree {
                return Err(Error::NothingToCommit);
            }
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let mut hasher = blake3::Hasher::new();
        hasher.update(&now.as_nanos().to_le_bytes());
        hasher.update(&std::process::id().to_le_bytes());
        hasher.update(&root_tree.0);
        let mut change_id = [0u8; 16];
        change_id.copy_from_slice(&hasher.finalize().as_bytes()[..16]);
        let change = ChangeObject {
            parents: head.into_iter().collect(),
            root_tree,
            change_id,
            author: author.to_string(),
            timestamp: now.as_secs() as i64,
            message: message.to_string(),
        };
        let h = self.store.put(&Object::Change(change))?;
        self.write_head(&h)?;
        Ok(h)
    }

    fn write_head(&self, h: &Hash) -> Result<()> {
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

    /// Snapshot the working copy and return the root tree hash.
    fn snapshot(&self) -> Result<Hash> {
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
        let mut top = Dir::default();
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
            let rel_str = comps.join("/");
            let bytes = fs::read(entry.path())?;
            let fh = self.store_file(&rel_str, &bytes)?;
            let exec = is_executable(entry.path());
            let (name, parents) = comps.split_last().expect("non-empty path");
            let mut dir = &mut top;
            for p in parents {
                dir = dir.dirs.entry(p.clone()).or_default();
            }
            dir.files.insert(name.clone(), (fh, exec));
        }
        self.store_dir(&top)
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

    fn store_file(&self, rel: &str, bytes: &[u8]) -> Result<Hash> {
        let file = match self.try_cst(rel, bytes) {
            Ok(Some(f)) => f,
            Ok(None) => FileObject::Opaque { bytes: bytes.to_vec() },
            Err(reason) => {
                eprintln!("warning: {rel}: {reason}; storing as opaque");
                FileObject::Opaque { bytes: bytes.to_vec() }
            }
        };
        self.store.put(&Object::File(file))
    }

    /// `Ok(None)`: not eligible. `Err(reason)`: eligible but failed the round trip.
    fn try_cst(&self, rel: &str, bytes: &[u8]) -> std::result::Result<Option<FileObject>, String> {
        let Some(lang) = Language::detect(Path::new(rel)) else { return Ok(None) };
        let Ok(text) = std::str::from_utf8(bytes) else { return Ok(None) };
        let Ok(ast) = parser::parse(text, lang) else { return Ok(None) };
        if !ast.lossless {
            return Ok(None);
        }
        let file = store_cst(&self.store, &ast).map_err(|e| e.to_string())?;
        match render_file(&self.store, &file) {
            Ok(out) if out == bytes => Ok(Some(file)),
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

    pub fn resolve(&self, rev: &str) -> Result<Hash> {
        let unknown = || Error::UnknownRevision(rev.to_string());
        if rev == "HEAD" {
            return self.head()?.ok_or_else(unknown);
        }
        if rev.len() < 4 || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(unknown());
        }
        let hashes: Vec<Hash> = self.log()?.into_iter().map(|(h, _)| h).collect();
        match_prefix(&hashes, rev)
    }

    pub fn read_file(&self, rev: Option<Hash>, path: &str) -> Result<Option<Vec<u8>>> {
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
                    return render_file(&self.store, &f).map(Some);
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
