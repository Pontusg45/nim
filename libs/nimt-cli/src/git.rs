use std::path::Path;

use anyhow::{Context, Result};
use git2::Repository;

pub fn discover_repo() -> Result<Repository> {
    Repository::discover(".").context("not a git repository (or any parent)")
}

pub fn resolve_file(repo: &Repository, rev: &str, path: &Path) -> Result<String> {
    let obj = repo
        .revparse_single(rev)
        .with_context(|| format!("revision '{rev}' not found"))?;
    let commit = obj
        .peel_to_commit()
        .with_context(|| format!("'{rev}' is not a commit"))?;
    let tree = commit.tree().context("cannot read tree")?;
    let entry = tree
        .get_path(path)
        .with_context(|| format!("'{}' not found at '{rev}'", path.display()))?;
    let blob = entry
        .to_object(repo)
        .context("cannot read object")?
        .into_blob()
        .map_err(|_| anyhow::anyhow!("'{}' is not a file", path.display()))?;
    let content = std::str::from_utf8(blob.content())
        .with_context(|| format!("'{}' is not valid UTF-8", path.display()))?;
    Ok(content.to_string())
}

pub fn changed_files(
    repo: &Repository,
    old_rev: &str,
    new_rev: &str,
) -> Result<Vec<std::path::PathBuf>> {
    let old_obj = repo
        .revparse_single(old_rev)
        .with_context(|| format!("revision '{old_rev}' not found"))?;
    let new_obj = repo
        .revparse_single(new_rev)
        .with_context(|| format!("revision '{new_rev}' not found"))?;
    let old_tree = old_obj.peel_to_commit()?.tree()?;
    let new_tree = new_obj.peel_to_commit()?.tree()?;
    let diff = repo.diff_tree_to_tree(Some(&old_tree), Some(&new_tree), None)?;
    let mut paths = Vec::new();
    for delta in diff.deltas() {
        if let Some(path) = delta.new_file().path() {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if matches!(ext, "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs") {
                paths.push(path.to_path_buf());
            }
        }
    }
    Ok(paths)
}

pub fn parse_ref_path(arg: &str) -> Option<(&str, &str)> {
    if let Some(colon_pos) = arg.find(':') {
        let rev = &arg[..colon_pos];
        let path = &arg[colon_pos + 1..];
        if !rev.is_empty() && !path.is_empty() && !Path::new(arg).exists() {
            return Some((rev, path));
        }
    }
    None
}
