//! Left sidebar: gitignore-aware project tree with lazily expanded folders.

use crate::theme;
use gpui::{
    div, prelude::*, px, rgb, Context, EventEmitter, MouseButton, SharedString, Window,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A file was clicked: open this absolute path.
pub struct OpenTreeFile(pub PathBuf);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
}

/// Dirs first, then names (case-insensitive, ties by exact name).
pub fn sort_entries(v: &mut [Entry]) {
    v.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// Children of `dir`, respecting .gitignore; skips .git / .nimt / target / node_modules.
pub fn list_dir(dir: &Path) -> Vec<Entry> {
    let walker = ignore::WalkBuilder::new(dir)
        .require_git(false)
        .hidden(false)
        .max_depth(Some(1))
        .filter_entry(|e| {
            !matches!(e.file_name().to_str(), Some(".git" | ".nimt" | "target" | "node_modules"))
        })
        .build();
    let mut out: Vec<Entry> = walker
        .flatten()
        .filter(|e| e.depth() == 1)
        .map(|e| Entry {
            name: e.file_name().to_string_lossy().into_owned(),
            is_dir: e.file_type().is_some_and(|t| t.is_dir()),
        })
        .collect();
    sort_entries(&mut out);
    out
}

/// Visible rows depth-first from `root`; only expanded dirs with loaded
/// children are descended.
pub fn visible_rows(
    root: &Path,
    expanded: &HashSet<PathBuf>,
    children: &HashMap<PathBuf, Vec<Entry>>,
) -> Vec<Row> {
    fn walk(
        dir: &Path,
        depth: usize,
        expanded: &HashSet<PathBuf>,
        children: &HashMap<PathBuf, Vec<Entry>>,
        out: &mut Vec<Row>,
    ) {
        let Some(es) = children.get(dir) else { return };
        for e in es {
            let path = dir.join(&e.name);
            let open = e.is_dir && expanded.contains(&path);
            out.push(Row { path: path.clone(), name: e.name.clone(), depth, is_dir: e.is_dir, expanded: open });
            if open {
                walk(&path, depth + 1, expanded, children, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, 0, expanded, children, &mut out);
    out
}

/// Directories to expand so `file` is visible (outermost first), excluding `root`.
pub fn reveal_dirs(root: &Path, file: &Path) -> Vec<PathBuf> {
    let Ok(rel) = file.strip_prefix(root) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = rel
        .ancestors()
        .skip(1)
        .filter(|a| !a.as_os_str().is_empty())
        .map(|a| root.join(a))
        .collect();
    dirs.reverse();
    dirs
}

pub struct FileTree {
    root: Option<PathBuf>,
    expanded: HashSet<PathBuf>,
    children: HashMap<PathBuf, Vec<Entry>>,
    active: Option<PathBuf>,
    /// Absolute path -> `A` / `D` / `M`.
    changed: HashMap<PathBuf, char>,
}

impl EventEmitter<OpenTreeFile> for FileTree {}

impl FileTree {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        FileTree {
            root: None,
            expanded: HashSet::new(),
            children: HashMap::new(),
            active: None,
            changed: HashMap::new(),
        }
    }

    /// Expanded directories (for session persistence).
    pub fn expanded(&self) -> &HashSet<PathBuf> {
        &self.expanded
    }

    pub fn set_expanded(&mut self, dirs: impl IntoIterator<Item = PathBuf>, cx: &mut Context<Self>) {
        for d in dirs {
            self.load(&d);
            self.expanded.insert(d);
        }
        cx.notify();
    }

    pub fn set_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if self.root.as_ref() == Some(&root) {
            return;
        }
        self.children.clear();
        self.expanded.clear();
        self.load(&root);
        self.root = Some(root);
        if let Some(a) = self.active.clone() {
            self.reveal(&a, cx);
        }
        cx.notify();
    }

    pub fn set_changed(&mut self, changed: HashMap<PathBuf, char>, cx: &mut Context<Self>) {
        if self.changed != changed {
            self.changed = changed;
            cx.notify();
        }
    }

    fn load(&mut self, dir: &Path) {
        if !self.children.contains_key(dir) {
            self.children.insert(dir.to_path_buf(), list_dir(dir));
        }
    }

    /// Mark `file` active and expand its ancestors.
    pub fn reveal(&mut self, file: &Path, cx: &mut Context<Self>) {
        self.active = Some(file.to_path_buf());
        if let Some(root) = self.root.clone() {
            for d in reveal_dirs(&root, file) {
                self.load(&d);
                self.expanded.insert(d);
            }
        }
        cx.notify();
    }

    fn toggle(&mut self, dir: &Path, cx: &mut Context<Self>) {
        if !self.expanded.remove(dir) {
            self.load(dir);
            self.expanded.insert(dir.to_path_buf());
        }
        cx.notify();
    }
}

impl Render for FileTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = match &self.root {
            Some(r) => visible_rows(r, &self.expanded, &self.children),
            None => Vec::new(),
        };
        let p = theme::p();
        let items = rows.into_iter().map(|row| {
            let is_active = self.active.as_ref() == Some(&row.path);
            let tint = self.changed.get(&row.path).map(|s| match s {
                'A' => p.added,
                'D' => p.deleted,
                _ => p.modified,
            });
            let color = if row.is_dir { p.dim } else { tint.unwrap_or(p.fg) };
            let marker = if !row.is_dir {
                "  "
            } else if row.expanded {
                "\u{25be} "
            } else {
                "\u{25b8} "
            };
            let path = row.path.clone();
            let is_dir = row.is_dir;
            div()
                .flex_none()
                .pl(px(6. + 12. * row.depth as f32))
                .pr_2()
                .h(px(22.))
                .flex()
                .items_center()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_color(rgb(color))
                .when(is_active, |d| d.bg(rgb(p.hover)).text_color(rgb(tint.unwrap_or(p.fg))))
                .hover(|s| s.bg(rgb(p.hover)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |t, _, _, cx| {
                        if is_dir {
                            t.toggle(&path, cx);
                        } else {
                            cx.emit(OpenTreeFile(path.clone()));
                        }
                    }),
                )
                .child(SharedString::from(format!("{marker}{}", row.name)))
        });
        div()
            .id("file-tree")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .py_1()
            .bg(rgb(p.panel))
            .text_size(px(12.))
            .children(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, is_dir: bool) -> Entry {
        Entry { name: name.into(), is_dir }
    }

    #[test]
    fn dirs_first_then_names() {
        let mut v = vec![e("b.rs", false), e("Zed", true), e("a.rs", false), e("alpha", true), e("B.rs", false)];
        sort_entries(&mut v);
        let names: Vec<_> = v.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zed", "a.rs", "B.rs", "b.rs"]);
    }

    #[test]
    fn list_dir_respects_ignore_and_skips() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::create_dir_all(p.join(".git")).unwrap();
        std::fs::create_dir_all(p.join("target")).unwrap();
        std::fs::create_dir_all(p.join("node_modules")).unwrap();
        std::fs::write(p.join(".gitignore"), "ignored.txt\n").unwrap();
        std::fs::write(p.join("ignored.txt"), "").unwrap();
        std::fs::write(p.join("b.txt"), "").unwrap();
        std::fs::write(p.join("src/main.rs"), "").unwrap();
        let got = list_dir(p);
        assert_eq!(got, vec![e("src", true), e(".gitignore", false), e("b.txt", false)]);
    }

    #[test]
    fn rows_follow_expansion() {
        let root = PathBuf::from("/r");
        let mut children = HashMap::new();
        children.insert(root.clone(), vec![e("src", true), e("a.rs", false)]);
        children.insert(root.join("src"), vec![e("m.rs", false)]);
        let mut open = HashSet::new();
        let rows = visible_rows(&root, &open, &children);
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].expanded);
        open.insert(root.join("src"));
        let rows = visible_rows(&root, &open, &children);
        let got: Vec<_> = rows.iter().map(|r| (r.name.as_str(), r.depth)).collect();
        assert_eq!(got, [("src", 0), ("m.rs", 1), ("a.rs", 0)]);
    }

    #[test]
    fn reveal_lists_ancestors_outermost_first() {
        let root = Path::new("/r");
        assert_eq!(
            reveal_dirs(root, Path::new("/r/a/b/c.rs")),
            vec![PathBuf::from("/r/a"), PathBuf::from("/r/a/b")]
        );
        assert!(reveal_dirs(root, Path::new("/r/c.rs")).is_empty());
        assert!(reveal_dirs(root, Path::new("/elsewhere/c.rs")).is_empty());
    }
}
