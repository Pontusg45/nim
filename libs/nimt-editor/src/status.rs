//! Status bar text and the repo summary shown in it.

use crate::editing::IndentUnit;
use nimt_core::Language;
use nimt_store::Repo;
use std::path::Path;

/// `Ln 12, Col 4` (+ ` (3 selected)`); inputs are 0-based, output 1-based.
pub fn cursor_text(line: usize, col: usize, selected_chars: usize) -> String {
    let base = format!("Ln {}, Col {}", line + 1, col + 1);
    if selected_chars > 0 {
        format!("{base} ({selected_chars} selected)")
    } else {
        base
    }
}

pub fn language_name(lang: Option<Language>) -> &'static str {
    match lang {
        Some(Language::TypeScript) => "TypeScript",
        Some(Language::Tsx) => "TSX",
        Some(Language::JavaScript) => "JavaScript",
        Some(Language::Rust) => "Rust",
        None => "Plain Text",
    }
}

pub fn indent_label(unit: IndentUnit) -> String {
    match unit {
        IndentUnit::Tab => "Tabs".to_string(),
        IndentUnit::Spaces(n) => format!("Spaces: {n}"),
    }
}

pub fn conflict_text(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some("1 conflict".to_string()),
        n => Some(format!("{n} conflicts")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoInfo {
    pub bookmark: Option<String>,
    /// Short hash of HEAD (`None`: no commits yet).
    pub head: Option<String>,
}

impl RepoInfo {
    pub fn text(&self) -> String {
        let at = self.head.as_deref().unwrap_or("no commits");
        match &self.bookmark {
            Some(b) => format!("{b} @ {at}"),
            None => format!("(no bookmark) @ {at}"),
        }
    }
}

/// Bookmark and HEAD of the repo containing `path`; `None` outside a repo.
pub fn read_repo_info(path: &Path) -> Option<RepoInfo> {
    let repo = Repo::open(path).ok()?;
    Some(RepoInfo {
        bookmark: repo.active_bookmark().ok().flatten(),
        head: repo.head().ok().flatten().map(|h| h.short()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts() {
        assert_eq!(cursor_text(11, 3, 0), "Ln 12, Col 4");
        assert_eq!(cursor_text(0, 0, 3), "Ln 1, Col 1 (3 selected)");
        assert_eq!(language_name(None), "Plain Text");
        assert_eq!(indent_label(IndentUnit::Spaces(4)), "Spaces: 4");
        assert_eq!(indent_label(IndentUnit::Tab), "Tabs");
        assert_eq!(conflict_text(0), None);
        assert_eq!(conflict_text(2).as_deref(), Some("2 conflicts"));
    }

    #[test]
    fn repo_info_reads_head_and_bookmark() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read_repo_info(d.path()), None);
        let repo = Repo::init(d.path()).unwrap();
        let info = read_repo_info(d.path()).unwrap();
        assert_eq!(info.head, None);
        assert_eq!(info.text(), "(no bookmark) @ no commits");
        std::fs::write(d.path().join("a.rs"), "fn a() {}\n").unwrap();
        let h = repo.commit("m", "me").unwrap();
        repo.set_active_bookmark(Some("main")).unwrap();
        let info = read_repo_info(d.path()).unwrap();
        assert_eq!(info.bookmark.as_deref(), Some("main"));
        assert_eq!(info.head, Some(h.short()));
        assert!(info.text().starts_with("main @ "));
    }
}
