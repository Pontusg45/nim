//! `nimt vcs export`: write changes as git commits (spec §6).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

use anyhow::{bail, Context, Result};
use git2::{Oid, Repository, Signature, Time};
use nimt_store::{Hash, Repo};

/// Placeholder email for exported commits.
const EMAIL: &str = "nimt@nimt.invalid";

/// Summary of one export run.
pub struct ExportReport {
    pub written: usize,
    pub reused: usize,
    pub refs: Vec<(String, Oid)>,
}

/// Export the changes reachable from `bookmarks` (all bookmarks when empty;
/// HEAD as `main` when there are none) into the git repository at `target`,
/// creating a bare one if the path does not exist.
pub fn export(repo: &Repo, target: &Path, bookmarks: &[String]) -> Result<ExportReport> {
    let git = if target.exists() {
        Repository::open(target).with_context(|| format!("not a git repository: {}", target.display()))?
    } else {
        Repository::init_bare(target)?
    };
    let mut tips: Vec<(String, Hash)> = Vec::new();
    if bookmarks.is_empty() {
        tips = repo.bookmarks()?;
        if tips.is_empty() {
            let Some(h) = repo.head()? else { bail!("nothing to export: no changes yet") };
            tips.push(("main".to_string(), h));
        }
    } else {
        for b in bookmarks {
            let h = repo.bookmark(b)?.with_context(|| format!("unknown bookmark: {b}"))?;
            tips.push((b.clone(), h));
        }
    }

    let map_path = repo.root().join(".nimt").join("git-export");
    let mut map: HashMap<Hash, Oid> = HashMap::new();
    // Every known mapping is kept in the file (other targets may use them).
    let mut known: Vec<(Hash, Oid)> = Vec::new();
    if let Ok(s) = fs::read_to_string(&map_path) {
        for line in s.lines() {
            let mut it = line.split_whitespace();
            if let (Some(h), Some(o)) = (it.next(), it.next()) {
                if let (Ok(h), Ok(o)) = (h.parse::<Hash>(), Oid::from_str(o)) {
                    known.push((h, o));
                    // Only mappings whose commit exists in this target count.
                    if git.find_commit(o).is_ok() {
                        map.insert(h, o);
                    }
                }
            }
        }
    }

    let order = topo_order(repo, &tips.iter().map(|t| t.1).collect::<Vec<_>>(), &map)?;
    let mut blobs: HashMap<Hash, Oid> = HashMap::new();
    let mut report = ExportReport { written: 0, reused: 0, refs: Vec::new() };
    for h in order {
        if map.contains_key(&h) {
            report.reused += 1;
            continue;
        }
        let c = repo.change(&h)?;
        let tree = build_tree(repo, &git, &h, &mut blobs)?;
        let tree = git.find_tree(tree)?;
        let parents: Vec<git2::Commit> =
            c.parents.iter().map(|p| git.find_commit(map[p])).collect::<std::result::Result<_, _>>()?;
        let parent_refs: Vec<&git2::Commit> = parents.iter().collect();
        // nimt records no email; git requires one.
        let author = if c.author.trim().is_empty() { "unknown" } else { c.author.as_str() };
        let sig = Signature::new(author, EMAIL, &Time::new(c.timestamp, 0))?;
        let id: String = c.change_id.iter().map(|b| format!("{b:02x}")).collect();
        let msg = format!("{}\n\nNimt-Change-Id: {id}\n", c.message.trim_end());
        let oid = git.commit(None, &sig, &sig, &msg, &tree, &parent_refs)?;
        map.insert(h, oid);
        report.written += 1;
    }

    for (name, h) in &tips {
        let oid = map[h];
        git.reference(&format!("refs/heads/{name}"), oid, true, "nimt vcs export")?;
        report.refs.push((name.clone(), oid));
    }
    // A fresh repository's HEAD points at refs/heads/master; aim it at an exported branch.
    if git.head().is_err() {
        let active = repo.active_bookmark()?.filter(|a| tips.iter().any(|t| &t.0 == a));
        let name = active.unwrap_or_else(|| tips[0].0.clone());
        git.set_head(&format!("refs/heads/{name}"))?;
    }

    let mut lines: Vec<String> =
        known.iter().map(|(h, o)| format!("{h} {o}")).chain(map.iter().map(|(h, o)| format!("{h} {o}"))).collect();
    lines.sort();
    lines.dedup();
    let tmp = map_path.with_file_name(format!("git-export.tmp-{}", std::process::id()));
    fs::write(&tmp, lines.join("\n") + "\n")?;
    fs::rename(&tmp, &map_path)?;
    Ok(report)
}

/// Changes reachable from `tips` that still need exporting come after their
/// parents; already exported ones are not descended into.
fn topo_order(repo: &Repo, tips: &[Hash], done: &HashMap<Hash, Oid>) -> Result<Vec<Hash>> {
    let mut out = Vec::new();
    let mut seen: HashSet<Hash> = HashSet::new();
    // Iterative post-order DFS: (hash, parents pushed?)
    let mut stack: Vec<(Hash, bool)> = tips.iter().rev().map(|h| (*h, false)).collect();
    while let Some((h, expanded)) = stack.pop() {
        if expanded {
            out.push(h);
            continue;
        }
        if !seen.insert(h) {
            continue;
        }
        if done.contains_key(&h) {
            out.push(h);
            continue;
        }
        stack.push((h, true));
        for p in repo.change(&h)?.parents.iter().rev() {
            if !seen.contains(p) {
                stack.push((*p, false));
            }
        }
    }
    Ok(out)
}

#[derive(Default)]
struct Dir {
    files: BTreeMap<String, (Oid, bool)>,
    dirs: BTreeMap<String, Dir>,
}

fn build_tree(repo: &Repo, git: &Repository, rev: &Hash, blobs: &mut HashMap<Hash, Oid>) -> Result<Oid> {
    let mut top = Dir::default();
    for (path, (fh, exec)) in repo.file_entries(rev)? {
        let oid = match blobs.get(&fh) {
            Some(o) => *o,
            None => {
                let bytes = repo.read_file(Some(*rev), &path)?.unwrap_or_default();
                let o = git.blob(&bytes)?;
                blobs.insert(fh, o);
                o
            }
        };
        let parts: Vec<&str> = path.split('/').collect();
        let (name, dirs) = parts.split_last().expect("non-empty path");
        let mut d = &mut top;
        for p in dirs {
            d = d.dirs.entry(p.to_string()).or_default();
        }
        d.files.insert(name.to_string(), (oid, exec));
    }
    write_dir(git, &top)
}

fn write_dir(git: &Repository, d: &Dir) -> Result<Oid> {
    let mut b = git.treebuilder(None)?;
    for (name, sub) in &d.dirs {
        b.insert(name, write_dir(git, sub)?, 0o040000)?;
    }
    for (name, (oid, exec)) in &d.files {
        b.insert(name, *oid, if *exec { 0o100755 } else { 0o100644 })?;
    }
    Ok(b.write()?)
}
