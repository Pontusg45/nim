//! `nimt vcs import`: replay git history into changes (spec §6).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use git2::{Delta, ObjectType, Oid, Repository, Sort, TreeWalkMode, TreeWalkResult};
use nimt_core::Language;
use nimt_store::{FileInput, Hash, InputFile, Repo};

/// Summary of one import run.
pub struct ImportReport {
    pub imported: usize,
    pub skipped: usize,
    pub bookmarks: Vec<(String, Hash)>,
    /// Bookmarks set short of their branch tip (`-n`): commits not imported.
    pub partial: Vec<(String, usize)>,
    /// Per imported commit, microseconds.
    pub timings_us: Vec<u64>,
}

/// Import the history of `branches` (default: the source's current branch)
/// from `src`, oldest first. `max_count` limits it to the oldest N commits.
pub fn import(repo: &Repo, src: &Path, branches: &[String], max_count: Option<usize>) -> Result<ImportReport> {
    let git = Repository::open(src).with_context(|| format!("not a git repository: {}", src.display()))?;
    let names: Vec<String> = if branches.is_empty() {
        let head = git.head().context("source repository has no HEAD")?;
        vec![head.shorthand().context("source HEAD is not a branch")?.to_string()]
    } else {
        branches.to_vec()
    };
    let mut tips: Vec<(String, Oid)> = Vec::new();
    for n in &names {
        let r = git.find_branch(n, git2::BranchType::Local).with_context(|| format!("unknown branch: {n}"))?;
        let oid = r.get().peel_to_commit()?.id();
        tips.push((n.clone(), oid));
    }

    let map_path = repo.root().join(".nimt").join("git-import");
    let mut map: HashMap<Oid, Hash> = HashMap::new();
    if let Ok(s) = fs::read_to_string(&map_path) {
        for line in s.lines() {
            let mut it = line.split_whitespace();
            if let (Some(o), Some(h)) = (it.next(), it.next()) {
                if let (Ok(o), Ok(h)) = (Oid::from_str(o), h.parse::<Hash>()) {
                    if repo.store().has(&h) {
                        map.insert(o, h);
                    }
                }
            }
        }
    }

    let mut walk = git.revwalk()?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)?;
    for (_, oid) in &tips {
        walk.push(*oid)?;
    }
    let order: Vec<Oid> = walk.collect::<std::result::Result<_, _>>()?;
    let order: Vec<Oid> = match max_count {
        Some(n) => order.into_iter().take(n).collect(),
        None => order,
    };

    // (blob oid, language of the path) → file object, for this run: the
    // same bytes are a CST file at `x.rs` but opaque at `x.txt`.
    let mut blobs: HashMap<(Oid, Option<Language>), Hash> = HashMap::new();
    let mut report = ImportReport { imported: 0, skipped: 0, bookmarks: Vec::new(), partial: Vec::new(), timings_us: Vec::new() };
    let mut new_lines: Vec<String> = Vec::new();
    // Commits are written in runs of up to 100 per pack (one fsync pair per
    // run, not per commit); the map is appended only after a run is durable.
    // On an error the open run is never written, like its map lines.
    repo.store().begin();
    for oid in order {
        if map.contains_key(&oid) {
            report.skipped += 1;
            continue;
        }
        let started = Instant::now();
        let commit = git.find_commit(oid)?;
        let tree = commit.tree()?;
        let parents: Vec<Oid> = commit.parent_ids().filter(|p| map.contains_key(p)).collect();

        // Changes against the first parent (a git tree diff), or every file
        // for a root commit. Blobs not seen in this run are read.
        let mut blob_of: HashMap<String, Oid> = HashMap::new();
        let input = |blob_of: &mut HashMap<String, Oid>, path: &str, id: Oid, exec: bool| -> Result<InputFile> {
            let input = match blobs.get(&(id, Language::detect(Path::new(path)))) {
                Some(h) => FileInput::Stored(*h),
                None => FileInput::Bytes(git.find_blob(id)?.content().to_vec()),
            };
            blob_of.insert(path.to_string(), id);
            Ok(InputFile { input, exec })
        };

        let author = commit.author();
        let name = author.name().unwrap_or("unknown").to_string();
        let message = strip_trailer(commit.message().unwrap_or(""));
        let mut cid = [0u8; 16];
        cid.copy_from_slice(&blake3::hash(oid.as_bytes()).as_bytes()[..16]);
        let nimt_parents: Vec<Hash> = parents.iter().map(|p| map[p]).collect();
        let time = commit.time().seconds();
        let (h, hashes) = match parents.first() {
            Some(p) => {
                let ptree = git.find_commit(*p)?.tree()?;
                let diff = git.diff_tree_to_tree(Some(&ptree), Some(&tree), None)?;
                let mut changes: Vec<(String, Option<InputFile>)> = Vec::new();
                for d in diff.deltas() {
                    if let Some(old) = d.old_file().path().and_then(|p| p.to_str()) {
                        if matches!(d.status(), Delta::Deleted | Delta::Renamed | Delta::Typechange) {
                            changes.push((old.to_string(), None));
                        }
                    }
                    if d.status() == Delta::Deleted {
                        continue;
                    }
                    let nf = d.new_file();
                    let Some(path) = nf.path().and_then(|p| p.to_str()) else { continue };
                    let mode = u32::from(nf.mode());
                    if !is_regular(mode) {
                        changes.push((path.to_string(), None));
                        continue;
                    }
                    let f = input(&mut blob_of, path, nf.id(), mode == 0o100755)?;
                    changes.push((path.to_string(), Some(f)));
                }
                repo.commit_changes(nimt_parents, changes, &message, &name, time, cid)?
            }
            None => {
                let mut entries: Vec<(String, Oid, u32)> = Vec::new();
                tree.walk(TreeWalkMode::PreOrder, |dir, e| {
                    if e.kind() == Some(ObjectType::Blob) {
                        if let Some(name) = e.name() {
                            entries.push((format!("{dir}{name}"), e.id(), e.filemode() as u32));
                        }
                    }
                    TreeWalkResult::Ok
                })?;
                let mut inputs: BTreeMap<String, InputFile> = BTreeMap::new();
                for (path, id, mode) in entries {
                    if is_regular(mode) {
                        let f = input(&mut blob_of, &path, id, mode == 0o100755)?;
                        inputs.insert(path, f);
                    }
                }
                repo.commit_files(nimt_parents, inputs, &message, &name, time, cid)?
            }
        };
        for (path, b) in &blob_of {
            if let Some(fh) = hashes.get(path) {
                blobs.insert((*b, Language::detect(Path::new(path))), *fh);
            }
        }
        map.insert(oid, h);
        new_lines.push(format!("{oid} {h}"));
        report.imported += 1;
        report.timings_us.push(started.elapsed().as_micros() as u64);
        // Keep the map current so an interrupted import resumes.
        if new_lines.len() >= 100 {
            repo.store().finish()?;
            repo.store().consolidate(32)?;
            append_lines(&map_path, &mut new_lines)?;
            repo.store().begin();
        }
    }
    repo.store().finish()?;
    repo.store().consolidate(32)?;
    append_lines(&map_path, &mut new_lines)?;

    for (name, oid) in tips {
        match map.get(&oid) {
            Some(h) => {
                repo.set_bookmark(&name, h)?;
                report.bookmarks.push((name, *h));
            }
            None if max_count.is_some() => {
                // Partial import: bookmark the newest imported commit on the
                // branch's first-parent chain.
                let mut cur = git.find_commit(oid)?;
                let mut behind = 0usize;
                loop {
                    if let Some(h) = map.get(&cur.id()) {
                        repo.set_bookmark(&name, h)?;
                        report.partial.push((name.clone(), behind));
                        report.bookmarks.push((name, *h));
                        break;
                    }
                    let Ok(p) = cur.parent(0) else { break };
                    cur = p;
                    behind += 1;
                }
            }
            None => bail!("branch {name} was not imported"),
        }
    }
    let stats = report.timings_us.iter().map(|t| t.to_string()).collect::<Vec<_>>().join("\n");
    fs::write(repo.root().join(".nimt").join("import-timings"), stats)?;
    Ok(report)
}

/// Regular file (not a symlink or submodule).
fn is_regular(mode: u32) -> bool {
    mode == 0o100644 || mode == 0o100755
}

/// Drop a `Nimt-Change-Id` trailer added by `nimt vcs export`.
fn strip_trailer(msg: &str) -> String {
    let trimmed = msg.trim_end();
    match trimmed.rsplit_once("\n\nNimt-Change-Id: ") {
        Some((head, id)) if !id.contains('\n') => head.to_string(),
        _ => trimmed.to_string(),
    }
}

fn append_lines(path: &Path, lines: &mut Vec<String>) -> Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    use std::io::Write;
    let mut f = fs::OpenOptions::new().create(true).append(true).open(path)?;
    for l in lines.drain(..) {
        writeln!(f, "{l}")?;
    }
    Ok(())
}
