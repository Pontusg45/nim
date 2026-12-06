//! The one file-walking policy: dotfiles are visible except `.git` / `.nimt`,
//! `.gitignore` / `.ignore` are honored, and `target/` and `node_modules/`
//! are always skipped (the walk root itself is never filtered).

use std::path::Path;

use ignore::WalkBuilder;

/// Directory names never descended into or listed.
pub const ALWAYS_SKIP: &[&str] = &[".git", ".nimt", "target", "node_modules"];

pub fn walk(root: &Path) -> WalkBuilder {
    let mut b = WalkBuilder::new(root);
    // Hermetic: the user's global gitignore / .git/info/exclude don't apply.
    b.hidden(false)
        .require_git(false)
        .git_global(false)
        .git_exclude(false)
        .filter_entry(|e| {
            // `.git` may be a file (worktree gitlink); the rest only skip as directories.
            let is_dir = e.file_type().is_some_and(|t| t.is_dir());
            e.depth() == 0
                || !matches!(e.file_name().to_str(),
                    Some(n) if ALWAYS_SKIP.contains(&n) && (is_dir || n == ".git"))
        });
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn policy() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        for f in [
            "a.rs",
            ".env",
            ".gitignore",
            "ignored.txt",
            ".git/HEAD",
            ".nimt/x",
            "target/o",
            "node_modules/m/i.js",
            "src/target/keep.rs",
            "src/b.rs",
        ] {
            let p = r.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        fs::write(r.join(".gitignore"), "ignored.txt\n").unwrap();
        let mut got: Vec<String> = walk(r)
            .build()
            .flatten()
            .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
            .map(|e| {
                e.path()
                    .strip_prefix(r)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        got.sort();
        // `target` is skipped at any depth, so src/target goes too.
        assert_eq!(got, [".env", ".gitignore", "a.rs", "src/b.rs"]);
    }
}
