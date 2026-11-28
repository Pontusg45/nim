//! Bookmarks, checkout and three-way merge of changes (spec §4.3).

use crate::error::{Error, Result};
use crate::hash::Hash;
use crate::identity::attach;
use crate::cst::render_file;
use crate::object::{Conflict, EntryKind, FileObject, Object};
use crate::repo::{parse_anchors, Repo};
use nimt_core::anchor::AnchorTree;
use nimt_diff::anchor::NodeId;
use nimt_diff::merge::{merge_change, ConflictKind, MergeInput, MergeSide};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// What `Repo::merge` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    /// The revision is already contained in HEAD.
    UpToDate,
    /// HEAD was an ancestor of the revision and now points to it.
    FastForward(Hash),
    /// A merge change with two parents. `conflicts` describes unresolved
    /// conflicts stored in it (and written to the working copy as markers).
    Merged { change: Hash, conflicts: Vec<String> },
}

/// One side of a file in a merge.
struct Side {
    bytes: Option<Vec<u8>>,
    cst: Option<(AnchorTree, Vec<NodeId>)>,
    exec: bool,
}

/// A file in a tree: object hash and executable bit.
pub type Entries = BTreeMap<String, (Hash, bool)>;

impl Repo {
    fn nimt_dir(&self) -> PathBuf {
        self.root().join(".nimt")
    }

    fn bookmark_dir(&self) -> PathBuf {
        self.nimt_dir().join("refs").join("bookmarks")
    }

    /// All bookmarks, sorted by name.
    pub fn bookmarks(&self) -> Result<Vec<(String, Hash)>> {
        let dir = self.bookmark_dir();
        let mut out = Vec::new();
        if !dir.is_dir() {
            return Ok(out);
        }
        let mut stack = vec![(dir.clone(), String::new())];
        while let Some((d, prefix)) = stack.pop() {
            for e in fs::read_dir(&d)? {
                let e = e?;
                let Some(name) = e.file_name().to_str().map(str::to_owned) else { continue };
                let full = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
                if e.file_type()?.is_dir() {
                    stack.push((e.path(), full));
                } else if !name.contains(".tmp-") {
                    let h = fs::read_to_string(e.path())?.trim().parse::<Hash>().map_err(Error::Encode)?;
                    out.push((full, h));
                }
            }
        }
        out.sort();
        Ok(out)
    }

    pub fn bookmark(&self, name: &str) -> Result<Option<Hash>> {
        check_bookmark_name(name)?;
        let p = self.bookmark_dir().join(name);
        if !p.is_file() {
            return Ok(None);
        }
        fs::read_to_string(p)?.trim().parse::<Hash>().map(Some).map_err(Error::Encode)
    }

    /// Create or move bookmark `name` to change `h`.
    pub fn set_bookmark(&self, name: &str, h: &Hash) -> Result<()> {
        check_bookmark_name(name)?;
        self.change(h)?;
        let p = self.bookmark_dir().join(name);
        fs::create_dir_all(p.parent().expect("under refs"))?;
        write_atomic(&p, h.to_string().as_bytes())
    }

    pub fn delete_bookmark(&self, name: &str) -> Result<()> {
        check_bookmark_name(name)?;
        let p = self.bookmark_dir().join(name);
        if !p.is_file() {
            return Err(Error::UnknownRevision(name.to_string()));
        }
        fs::remove_file(p)?;
        if self.active_bookmark()?.as_deref() == Some(name) {
            self.set_active_bookmark(None)?;
        }
        Ok(())
    }

    /// The bookmark that commits and merges advance, if any.
    pub fn active_bookmark(&self) -> Result<Option<String>> {
        let p = self.nimt_dir().join("BOOKMARK");
        if !p.is_file() {
            return Ok(None);
        }
        let s = fs::read_to_string(p)?.trim().to_string();
        Ok((!s.is_empty()).then_some(s))
    }

    pub fn set_active_bookmark(&self, name: Option<&str>) -> Result<()> {
        let p = self.nimt_dir().join("BOOKMARK");
        match name {
            Some(n) => {
                check_bookmark_name(n)?;
                write_atomic(&p, n.as_bytes())
            }
            None => {
                if p.exists() {
                    fs::remove_file(p)?;
                }
                Ok(())
            }
        }
    }

    /// Point HEAD (and the active bookmark) at `h`.
    pub(crate) fn advance_head(&self, h: &Hash) -> Result<()> {
        self.write_head(h)?;
        if let Some(b) = self.active_bookmark()? {
            self.set_bookmark(&b, h)?;
        }
        Ok(())
    }

    /// Every change reachable from HEAD and the bookmarks, breadth first.
    pub fn reachable(&self) -> Result<Vec<Hash>> {
        let mut starts: Vec<Hash> = self.head()?.into_iter().collect();
        starts.extend(self.bookmarks()?.into_iter().map(|(_, h)| h));
        self.ancestors_bfs(&starts)
    }

    /// `starts` and all their ancestors, breadth first (all parents).
    pub fn ancestors_bfs(&self, starts: &[Hash]) -> Result<Vec<Hash>> {
        let mut seen: HashSet<Hash> = HashSet::new();
        let mut queue: VecDeque<Hash> = starts.iter().copied().collect();
        let mut out = Vec::new();
        while let Some(h) = queue.pop_front() {
            if !seen.insert(h) {
                continue;
            }
            out.push(h);
            queue.extend(self.change(&h)?.parents);
        }
        Ok(out)
    }

    /// True when `a` is `b` or one of its ancestors.
    pub fn is_ancestor(&self, a: &Hash, b: &Hash) -> Result<bool> {
        Ok(self.ancestors_bfs(&[*b])?.contains(a))
    }

    /// The best common ancestor of `a` and `b` (one that is not an ancestor
    /// of another common ancestor; the nearest to `b` among several).
    pub fn merge_base(&self, a: &Hash, b: &Hash) -> Result<Option<Hash>> {
        let of_a: HashSet<Hash> = self.ancestors_bfs(&[*a])?.into_iter().collect();
        let common: Vec<Hash> = self.ancestors_bfs(&[*b])?.into_iter().filter(|h| of_a.contains(h)).collect();
        let mut dominated: HashSet<Hash> = HashSet::new();
        for c in &common {
            if dominated.contains(c) {
                continue;
            }
            let parents = self.change(c)?.parents;
            for p in self.ancestors_bfs(&parents)? {
                dominated.insert(p);
            }
        }
        Ok(common.into_iter().find(|c| !dominated.contains(c)))
    }

    /// Every file of `rev` with its executable bit.
    pub fn file_entries(&self, rev: &Hash) -> Result<Entries> {
        fn walk(repo: &Repo, tree: &Hash, prefix: &str, out: &mut Entries) -> Result<()> {
            let Object::Tree(t) = repo.store().get(tree)? else {
                return Err(Error::WrongObjectType { hash: *tree, expected: "tree" });
            };
            for e in t.entries {
                let path = if prefix.is_empty() { e.name.clone() } else { format!("{prefix}/{}", e.name) };
                match e.kind {
                    EntryKind::File => {
                        out.insert(path, (e.hash, e.executable));
                    }
                    EntryKind::Tree => walk(repo, &e.hash, &path, out)?,
                }
            }
            Ok(())
        }
        let mut out = Entries::new();
        walk(self, &self.change(rev)?.root_tree, "", &mut out)?;
        Ok(out)
    }

    /// Error unless the working copy matches HEAD exactly.
    fn ensure_clean(&self) -> Result<Option<Hash>> {
        let head = self.head()?;
        // Compare instead of snapshotting: `diff` trusts the stat cache and
        // stores nothing; exec bits are checked separately.
        let clean = match head {
            Some(h) => {
                self.diff(&h, None)?.is_empty()
                    && self.file_entries(&h)?.iter().all(|(p, (_, exec))| {
                        crate::repo::is_executable(&self.root().join(p)) == *exec
                    })
            }
            None => self.walk_files()?.is_empty(),
        };
        if !clean {
            return Err(Error::DirtyWorkingCopy);
        }
        Ok(head)
    }

    /// Replace the working copy (which matches `from`) with `to`'s files.
    fn materialize(&self, from: &Entries, to: &Entries) -> Result<()> {
        let mut w = StagedWrites::new(self)?;
        for path in from.keys() {
            if !to.contains_key(path) {
                w.remove(path);
            }
        }
        let mut written: HashMap<&str, [u8; 32]> = HashMap::new();
        for (path, (hash, exec)) in to {
            if from.get(path) == Some(&(*hash, *exec)) {
                continue;
            }
            let bytes = self.render_hash(hash, false)?;
            written.insert(path, crate::repo::content_hash(&bytes));
            w.write(path, &bytes, *exec)?;
        }
        w.apply()?;
        // The working copy now matches `to`: record it in the stat cache so the
        // next status / commit does not re-read and re-parse every file.
        let mut cache = crate::repo::StatCache::default();
        for (path, (hash, _)) in to {
            let abs = self.root().join(path);
            let Some((m, n)) = crate::repo::file_stat(&abs) else { continue };
            let content = match written.get(path.as_str()) {
                Some(c) => *c,
                None => match fs::read(&abs) {
                    Ok(b) => crate::repo::content_hash(&b),
                    Err(_) => continue,
                },
            };
            cache.entries.insert(path.clone(), (m, n, *hash, content));
        }
        self.write_stat_cache(cache);
        Ok(())
    }

    fn remove_file(&self, path: &str) -> Result<()> {
        let abs = self.root().join(path);
        if abs.exists() {
            fs::remove_file(&abs)?;
        }
        // Prune empty parent directories.
        let mut dir = abs.parent();
        while let Some(d) = dir {
            if d == self.root() || fs::remove_dir(d).is_err() {
                break;
            }
            dir = d.parent();
        }
        Ok(())
    }


    /// Resolve a revision; when it names a bookmark, return that name too.
    pub fn resolve_named(&self, rev: &str) -> Result<(Hash, Option<String>)> {
        if check_bookmark_name(rev).is_ok() {
            if let Some(h) = self.bookmark(rev)? {
                return Ok((h, Some(rev.to_string())));
            }
        }
        Ok((self.resolve(rev)?, None))
    }

    /// Check out `rev`: the working copy becomes its files and HEAD points to
    /// it. A bookmark name becomes the active bookmark. The working copy must
    /// be clean.
    pub fn checkout(&self, rev: &str) -> Result<Hash> {
        let (target, name) = self.resolve_named(rev)?;
        let head = self.store().batch(|| self.ensure_clean())?;
        let from = match head {
            Some(h) => self.file_entries(&h)?,
            None => Entries::new(),
        };
        self.materialize(&from, &self.file_entries(&target)?)?;
        self.write_head(&target)?;
        self.set_active_bookmark(name.as_deref())?;
        Ok(target)
    }

    /// Merge `theirs` into HEAD. The working copy must be clean; it ends up
    /// holding the result.
    pub fn merge(&self, theirs: &Hash, message: &str, author: &str) -> Result<MergeOutcome> {
        self.store().begin();
        let r = self.merge_inner(theirs, message, author);
        // A merge change was committed (its batch finished) or nothing was.
        self.store().abort();
        r
    }

    fn merge_inner(&self, theirs: &Hash, message: &str, author: &str) -> Result<MergeOutcome> {
        let head = self.ensure_clean()?.ok_or_else(|| Error::UnknownRevision("HEAD".into()))?;
        if self.is_ancestor(theirs, &head)? {
            return Ok(MergeOutcome::UpToDate);
        }
        let ours_files = self.file_entries(&head)?;
        let theirs_files = self.file_entries(theirs)?;
        if self.is_ancestor(&head, theirs)? {
            self.materialize(&ours_files, &theirs_files)?;
            self.advance_head(theirs)?;
            return Ok(MergeOutcome::FastForward(*theirs));
        }
        let base = self.merge_base(&head, theirs)?;
        let base_files = match &base {
            Some(b) => self.file_entries(b)?,
            None => Entries::new(),
        };
        let ids = |rev: &Option<Hash>| -> Result<crate::identity::IdentityMap> {
            match rev {
                Some(r) => self.identities(r),
                None => Ok(BTreeMap::new()),
            }
        };
        let (base_ids, ours_ids, theirs_ids) = (ids(&base)?, ids(&Some(head))?, ids(&Some(*theirs))?);

        let load = |rev: Option<Hash>, files: &Entries, map: &crate::identity::IdentityMap, path: &str| -> Result<Side> {
            let Some((_, exec)) = files.get(path) else { return Ok(Side { bytes: None, cst: None, exec: false }) };
            let bytes = self.read_view(rev, path)?;
            let cst = bytes.as_ref().and_then(|b| parse_anchors(path, b)).and_then(|t| {
                let ids = attach(&t, map.get(path)?)?;
                Some((t, ids))
            });
            Ok(Side { bytes, cst, exec: *exec })
        };

        let paths: BTreeSet<&String> = base_files.keys().chain(ours_files.keys()).chain(theirs_files.keys()).collect();
        // path → (bytes or None for deleted, exec)
        let mut result: BTreeMap<String, (Option<Vec<u8>>, bool)> = BTreeMap::new();
        let mut structural: Vec<(String, [Side; 3])> = Vec::new();
        let mut conflicts: Vec<String> = Vec::new();
        // path → (view bytes, conflicts)
        let mut conflicted: BTreeMap<String, (Vec<u8>, Vec<Conflict>)> = BTreeMap::new();
        for path in paths {
            let (b, o, t) = (base_files.get(path), ours_files.get(path), theirs_files.get(path));
            if o == t {
                continue;
            }
            let sides = [
                load(base, &base_files, &base_ids, path)?,
                load(Some(head), &ours_files, &ours_ids, path)?,
                load(Some(*theirs), &theirs_files, &theirs_ids, path)?,
            ];
            let all_cst = sides.iter().all(|s| s.bytes.is_none() || s.cst.is_some());
            if all_cst && o.map(|x| x.0) != t.map(|x| x.0) {
                structural.push((path.clone(), sides));
                continue;
            }
            // Text or binary file (or only the exec bit changed): one-sided changes win.
            let [sb, so, st] = sides;
            if b == o {
                result.insert(path.clone(), (st.bytes, st.exec));
            } else if b == t || o.map(|x| x.0) == t.map(|x| x.0) {
                result.insert(path.clone(), (so.bytes, so.exec));
            } else if let Some(m) = text_merge(&sb.bytes, &so.bytes, &st.bytes) {
                let exec = if sb.exec == so.exec { st.exec } else { so.exec };
                if !m.regions.is_empty() {
                    let n = m.regions.len();
                    conflicts.push(format!("{path}: {n} conflicting hunk{}", if n == 1 { "" } else { "s" }));
                    let cs = m
                        .regions
                        .into_iter()
                        .map(|r| Conflict {
                            id: None,
                            start: r.start,
                            end: r.end,
                            base: r.base.map(String::into_bytes),
                            ours: r.ours.map(String::into_bytes),
                            theirs: r.theirs.map(String::into_bytes),
                        })
                        .collect();
                    conflicted.insert(path.clone(), (m.text.clone().into_bytes(), cs));
                }
                result.insert(path.clone(), (Some(m.text.into_bytes()), exec));
            } else if is_binary(&so.bytes) || is_binary(&st.bytes) {
                // Markers would corrupt a binary file: keep ours and say so.
                conflicts.push(format!("{path}: binary file changed on both sides; kept ours"));
                result.insert(path.clone(), (so.bytes, so.exec));
            } else {
                conflicts.push(format!("{path}: both sides changed the file"));
                let view = so.bytes.clone().unwrap_or_default();
                let c = Conflict { id: None, start: 0, end: view.len() as u32, base: sb.bytes, ours: so.bytes, theirs: st.bytes };
                conflicted.insert(path.clone(), (view, vec![c]));
                result.insert(path.clone(), (None, so.exec || st.exec && o.is_none()));
            }
        }

        let inputs: Vec<MergeInput> = structural
            .iter()
            .map(|(path, [b, o, t])| {
                fn side(s: &Side) -> Option<MergeSide<'_>> {
                    s.cst.as_ref().map(|(tree, ids)| MergeSide { tree, ids })
                }
                MergeInput { path, base: side(b), ours: side(o), theirs: side(t) }
            })
            .collect();
        let merged = merge_change(&inputs);
        for c in &merged.conflicts {
            let what = match c.kind {
                ConflictKind::Content => "both sides changed the same code",
                ConflictKind::DeleteModify => "deleted on one side, changed on the other",
                ConflictKind::MoveMove => "moved to different places",
            };
            let at = c.id.map(|id| format!(" (anchor #{:x})", id.0)).unwrap_or_default();
            conflicts.push(format!("{}: {what}{at}", c.path));
        }

        let mut preassigned: HashMap<String, Vec<NodeId>> = HashMap::new();
        for ((path, [b, o, t]), (_, text)) in structural.iter().zip(merged.files) {
            let exec = match (b.bytes.is_some(), o.bytes.is_some(), t.bytes.is_some()) {
                (true, true, true) if b.exec == o.exec => t.exec,
                (_, true, _) => o.exec,
                _ => t.exec,
            };
            let Some(text) = text else {
                result.insert(path.clone(), (None, false));
                continue;
            };
            let kinds_match = parse_anchors(path, text.text.as_bytes()).is_some_and(|tree| {
                tree.len() == text.ids.len() && tree.anchors.iter().zip(&text.kinds).all(|(a, k)| &a.kind == k)
            });
            if kinds_match {
                preassigned.insert(path.clone(), text.ids);
            } else {
                eprintln!("warning: {path}: merged anchors do not reparse the same; matching against ours");
            }
            if !text.regions.is_empty() {
                let bytes = |s: Option<String>| s.map(String::into_bytes);
                let cs = text
                    .regions
                    .into_iter()
                    .map(|r| Conflict {
                        id: r.id,
                        start: r.start,
                        end: r.end,
                        base: bytes(r.base),
                        ours: bytes(r.ours),
                        theirs: bytes(r.theirs),
                    })
                    .collect();
                conflicted.insert(path.clone(), (text.text.clone().into_bytes(), cs));
            }
            result.insert(path.clone(), (Some(text.text.into_bytes()), exec));
        }

        // Conflicted files: store the view and the conflict object; the
        // working copy gets the marker rendering.
        let mut carried: HashMap<String, (Vec<u8>, Hash)> = HashMap::new();
        for (path, (view, cs)) in conflicted {
            let (view_hash, _) = self.store_file(&path, &view)?;
            let file = FileObject::Conflicted { view: view_hash, conflicts: cs };
            let marked = render_file(self.store(), &file)?;
            let h = self.store().put(&Object::File(file))?;
            let exec = result.get(&path).is_some_and(|r| r.1);
            result.insert(path.clone(), (Some(marked.clone()), exec));
            carried.insert(path, (marked, h));
        }

        let mut w = StagedWrites::new(self)?;
        for (path, (bytes, exec)) in &result {
            match bytes {
                Some(b) => w.write(path, b, *exec)?,
                None => w.remove(path),
            }
        }
        w.apply()?;
        let (root_tree, files) = self.snapshot(&carried)?;
        let h = self.commit_snapshot(vec![head, *theirs], root_tree, &files, &preassigned, message, author)?;
        self.save_conflict_list(&h, carried.into_keys());
        Ok(MergeOutcome::Merged { change: h, conflicts })
    }
}

fn is_binary(x: &Option<Vec<u8>>) -> bool {
    x.as_deref().is_some_and(|b| b.contains(&0) || std::str::from_utf8(b).is_err())
}

/// Line diff3 when all three sides exist and are text.
fn text_merge(b: &Option<Vec<u8>>, o: &Option<Vec<u8>>, t: &Option<Vec<u8>>) -> Option<nimt_diff::merge::MergedText> {
    fn text(x: &Option<Vec<u8>>) -> Option<&str> {
        x.as_deref().filter(|x| !x.contains(&0)).and_then(|x| std::str::from_utf8(x).ok())
    }
    Some(nimt_diff::merge::merge_lines(text(b)?, text(o)?, text(t)?))
}

/// Working-copy updates staged in `.nimt/staging` first: every new file is
/// written (and its exec bit set) before anything in the working copy
/// changes, so a failure while writing leaves the working copy untouched.
/// `apply` then removes files and renames the staged ones into place.
struct StagedWrites<'a> {
    repo: &'a Repo,
    dir: PathBuf,
    writes: Vec<(String, PathBuf)>,
    removes: Vec<String>,
}

impl<'a> StagedWrites<'a> {
    fn new(repo: &'a Repo) -> Result<Self> {
        let dir = repo.root().join(".nimt").join("staging");
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        fs::create_dir_all(&dir)?;
        Ok(StagedWrites { repo, dir, writes: Vec::new(), removes: Vec::new() })
    }

    fn write(&mut self, path: &str, bytes: &[u8], exec: bool) -> Result<()> {
        let tmp = self.dir.join(self.writes.len().to_string());
        fs::write(&tmp, bytes)?;
        set_executable(&tmp, exec)?;
        self.writes.push((path.to_string(), tmp));
        Ok(())
    }

    fn remove(&mut self, path: &str) {
        self.removes.push(path.to_string());
    }

    /// Removals first, so a directory that became a file can be replaced.
    fn apply(self) -> Result<()> {
        for p in &self.removes {
            self.repo.remove_file(p)?;
        }
        for (path, tmp) in &self.writes {
            let abs = self.repo.root().join(path);
            if let Some(parent) = abs.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::rename(tmp, &abs)?;
        }
        Ok(())
    }
}

impl Drop for StagedWrites<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn check_bookmark_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name != "HEAD"
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with('/')
        && !name.contains("..")
        && !name.contains("//")
        && !name.contains("/.")
        && !name.ends_with('.')
        && !name.ends_with(".lock")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b));
    if ok {
        Ok(())
    } else {
        Err(Error::InvalidBookmark(name.to_string()))
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("ref");
    let tmp = path.with_file_name(format!("{name}.tmp-{}", std::process::id()));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(unix)]
fn set_executable(p: &Path, exec: bool) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perm = fs::metadata(p)?.permissions();
    let mode = perm.mode();
    let new = if exec { mode | ((mode & 0o444) >> 2) } else { mode & !0o111 };
    if new != mode {
        perm.set_mode(new);
        fs::set_permissions(p, perm)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn set_executable(_: &Path, _: bool) -> Result<()> {
    Ok(())
}
