//! Fuzzy file matching for the cmd-p switcher.

use std::path::Path;

/// Subsequence score of `q` in `s` (both lowercased by the caller).
/// Rewards contiguous runs and matches at word starts.
fn subseq(q: &[char], s: &[char]) -> Option<i32> {
    let mut score = 0;
    let mut si = 0;
    let mut prev: Option<usize> = None;
    for &qc in q {
        let found = (si..s.len()).find(|&i| s[i] == qc)?;
        score += 1;
        if prev.is_some_and(|p| p + 1 == found) {
            score += 5;
        }
        if found == 0 || matches!(s[found - 1], '/' | '_' | '-' | '.' | ' ') {
            score += 3;
        }
        prev = Some(found);
        si = found + 1;
    }
    Some(score)
}

/// `None` when `query` is not a subsequence of `path`. Higher is better.
/// Matches inside the basename beat matches spread over the directory part,
/// and an exact contiguous substring beats a scattered one.
pub fn fuzzy_score(query: &str, path: &str) -> Option<i32> {
    let q: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return Some(0);
    }
    let full: Vec<char> = path.to_lowercase().chars().collect();
    let base_start = path.rfind('/').map_or(0, |i| path[..=i].to_lowercase().chars().count());
    let base = &full[base_start..];
    let mut best = subseq(&q, &full);
    if let Some(b) = subseq(&q, base) {
        let b = b + 60;
        best = Some(best.map_or(b, |f| f.max(b)));
    }
    let mut score = best?;
    let qs: String = q.iter().collect();
    let low: String = full.iter().collect();
    if low.contains(&qs) {
        score += 20;
        let bs: String = base.iter().collect();
        if bs.contains(&qs) {
            score += 20;
        }
        if bs.starts_with(&qs) {
            score += 10;
        }
    }
    // Prefer shorter paths among otherwise equal matches.
    Some(score * 10 - (full.len() as i32).min(200) / 4)
}

/// Indices of `paths` matching `query`, best first (ties by path), at most `limit`.
pub fn rank(query: &str, paths: &[String], limit: usize) -> Vec<usize> {
    let mut hits: Vec<(i32, usize)> = paths
        .iter()
        .enumerate()
        .filter_map(|(i, p)| fuzzy_score(query, p).map(|s| (s, i)))
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| paths[a.1].cmp(&paths[b.1])));
    hits.into_iter().take(limit).map(|(_, i)| i).collect()
}

/// Files under `root` (relative, `/`-separated, sorted), respecting
/// .gitignore and skipping .git / .nimt / target / node_modules. Capped at `cap`.
pub fn list_files(root: &Path, cap: usize) -> Vec<String> {
    let walker = ignore::WalkBuilder::new(root)
        .require_git(false)
        .filter_entry(|e| {
            !matches!(e.file_name().to_str(), Some(".git" | ".nimt" | "target" | "node_modules"))
        })
        .build();
    let mut out = Vec::new();
    for entry in walker.flatten() {
        if entry.file_type().is_some_and(|t| t.is_file()) {
            if let Ok(rel) = entry.path().strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
                if out.len() >= cap {
                    break;
                }
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(q: &str, v: &[&str]) -> Vec<String> {
        let p: Vec<String> = v.iter().map(|s| s.to_string()).collect();
        rank(q, &p, 10).into_iter().map(|i| p[i].clone()).collect()
    }

    #[test]
    fn subsequence_only() {
        assert!(fuzzy_score("vw", "src/view.rs").is_some());
        assert!(fuzzy_score("wv", "src/view.rs").is_none());
        assert!(fuzzy_score("zz", "src/view.rs").is_none());
    }

    #[test]
    fn prefers_basename_and_contiguous() {
        let v = ["libs/view/other.rs", "src/view.rs", "src/v_i_e_w.rs"];
        assert_eq!(r("view", &v)[0], "src/view.rs");
        assert_eq!(r("view", &v).len(), 3);
        let v = ["a/b/main_x.rs", "main.rs"];
        assert_eq!(r("main", &v)[0], "main.rs");
    }

    #[test]
    fn empty_query_matches_all() {
        assert_eq!(r("", &["b", "a"]), ["a", "b"]);
    }

    #[test]
    fn walk_respects_gitignore_and_skips_dirs() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::create_dir_all(p.join("target")).unwrap();
        std::fs::create_dir_all(p.join(".git")).unwrap();
        std::fs::write(p.join("src/a.rs"), "").unwrap();
        std::fs::write(p.join("target/x.rs"), "").unwrap();
        std::fs::write(p.join(".git/HEAD"), "").unwrap();
        std::fs::write(p.join("skip.log"), "").unwrap();
        std::fs::write(p.join(".gitignore"), "*.log\n").unwrap();
        let f = list_files(p, 100);
        assert_eq!(f, ["src/a.rs"]); // hidden files skipped too
    }
}
