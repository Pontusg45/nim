//! Project-wide literal search (cmd-shift-f): a background search over the
//! gitignore-aware file walk, results grouped by file.

use crate::fuzzy::list_files;
use crate::input::{one_line, typed_text};
use crate::theme;
use gpui::{
    actions, div, prelude::*, px, rgb, rgba, Context, EventEmitter, FocusHandle, KeyDownEvent,
    MouseButton, ScrollHandle, SharedString, Task, Window,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

actions!(
    nimt_search,
    [SearchUp, SearchDown, SearchConfirm, SearchClose, SearchBackspace, SearchToggleCase, SearchPaste]
);

pub const MAX_RESULTS: usize = 2000;
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const FILE_CAP: usize = 100_000;
const CONTEXT_BEFORE: usize = 40;
const CONTEXT_AFTER: usize = 160;

/// Open `path` at 1-based `line` / `col` (chars).
pub struct OpenAt {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// 1-based.
    pub line: usize,
    /// 1-based, in chars.
    pub col: usize,
    /// Display text (trimmed, possibly elided around the match).
    pub text: String,
    /// Byte range of the match within `text`.
    pub m_start: usize,
    pub m_end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHits {
    /// Relative to the search root, `/`-separated.
    pub path: String,
    pub hits: Vec<Hit>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchResults {
    pub files: Vec<FileHits>,
    /// The cap was hit; more matches exist.
    pub truncated: bool,
}

impl SearchResults {
    pub fn total(&self) -> usize {
        self.files.iter().map(|f| f.hits.len()).sum()
    }
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(8000)].contains(&0)
}

/// Byte offsets of non-overlapping matches. Case-insensitive search folds
/// ASCII only (so byte offsets stay valid).
fn find_in_line(line: &str, needle: &str, case: bool) -> Option<usize> {
    if case {
        line.find(needle)
    } else {
        line.to_ascii_lowercase().find(&needle.to_ascii_lowercase())
    }
}

/// Build the display text for a match at byte `start..end` of `line`.
fn make_hit(line_no: usize, line: &str, start: usize, end: usize) -> Hit {
    let col = line[..start].chars().count() + 1;
    let line = line.trim_end_matches(['\r', '\n']);
    // The match may reach into the stripped line ending: clamp.
    let start = start.min(line.len());
    let end = end.clamp(start, line.len());
    // Drop leading whitespace, then elide a long prefix / suffix.
    let lead = line.len() - line.trim_start().len();
    let mut from = lead.min(start);
    let before: Vec<(usize, char)> = line[from..start].char_indices().collect();
    if before.len() > CONTEXT_BEFORE {
        from += before[before.len() - CONTEXT_BEFORE].0;
    }
    let after: Vec<(usize, char)> = line[end..].char_indices().collect();
    let to = if after.len() > CONTEXT_AFTER { end + after[CONTEXT_AFTER].0 } else { line.len() };
    let prefix = if from > lead { "\u{2026}" } else { "" };
    let suffix = if to < line.len() { "\u{2026}" } else { "" };
    let text = format!("{prefix}{}{suffix}", &line[from..to]);
    let m_start = prefix.len() + (start - from);
    Hit { line: line_no, col, text, m_start, m_end: m_start + (end - start) }
}

/// Search one file's text.
pub fn search_text(text: &str, needle: &str, case: bool, room: usize) -> (Vec<Hit>, bool) {
    let mut hits = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        let mut offset = 0;
        while let Some(rel) = find_in_line(&line[offset..], needle, case) {
            if hits.len() >= room {
                return (hits, true);
            }
            let start = offset + rel;
            let end = start + needle.len();
            hits.push(make_hit(i + 1, line, start, end));
            offset = end;
        }
    }
    (hits, false)
}

/// Literal search under `root`. Skips binary files and files over
/// `MAX_FILE_BYTES`; stops at `max` matches (setting `truncated`) or when
/// `cancel` is set (returning what was found so far).
pub fn search(root: &Path, needle: &str, case: bool, max: usize, cancel: &AtomicBool) -> SearchResults {
    search_with(root, needle, case, max, cancel, &HashMap::new())
}

/// `search`, reading files found in `overlay` (absolute path -> text of an
/// open buffer with unsaved edits) from there instead of from disk.
pub fn search_with(
    root: &Path,
    needle: &str,
    case: bool,
    max: usize,
    cancel: &AtomicBool,
    overlay: &HashMap<PathBuf, String>,
) -> SearchResults {
    let needle = needle.trim_matches(['\r', '\n']).replace(['\r', '\n'], "");
    let needle = needle.as_str();
    let mut out = SearchResults::default();
    if needle.is_empty() {
        return out;
    }
    let mut total = 0;
    for rel in list_files(root, FILE_CAP) {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let path = root.join(&rel);
        let text = if let Some(t) = overlay.get(&path) {
            t.clone()
        } else {
            match std::fs::metadata(&path) {
                Ok(m) if m.len() <= MAX_FILE_BYTES => {}
                _ => continue,
            }
            let Ok(bytes) = std::fs::read(&path) else { continue };
            if is_binary(&bytes) {
                continue;
            }
            let Ok(text) = String::from_utf8(bytes) else { continue };
            text
        };
        let (hits, more) = search_text(&text, needle, case, max - total);
        total += hits.len();
        if !hits.is_empty() {
            out.files.push(FileHits { path: rel, hits });
        }
        if more {
            out.truncated = true;
            break;
        }
    }
    out
}

pub struct ProjectSearch {
    root: Option<PathBuf>,
    query: String,
    case: bool,
    results: SearchResults,
    /// Flat index over all hits.
    selected: usize,
    searching: bool,
    cancel: Arc<AtomicBool>,
    task: Option<Task<()>>,
    /// Open buffers with unsaved edits: absolute path -> text.
    dirty: HashMap<PathBuf, String>,
    scroll: ScrollHandle,
    pub focus: FocusHandle,
}

impl EventEmitter<OpenAt> for ProjectSearch {}
/// The panel asked to close.
pub struct CloseSearch;
impl EventEmitter<CloseSearch> for ProjectSearch {}

impl ProjectSearch {
    pub fn new(cx: &mut Context<Self>) -> Self {
        ProjectSearch {
            root: None,
            query: String::new(),
            case: false,
            results: SearchResults::default(),
            selected: 0,
            searching: false,
            cancel: Arc::new(AtomicBool::new(false)),
            task: None,
            dirty: HashMap::new(),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    pub fn set_root(&mut self, root: PathBuf) {
        self.root = Some(root);
    }

    pub fn set_dirty(&mut self, dirty: HashMap<PathBuf, String>) {
        self.dirty = dirty;
    }

    /// Cancel any running search and drop its results (panel closed).
    pub fn reset(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.task = None;
        self.searching = false;
        self.results = SearchResults::default();
        self.selected = 0;
        self.dirty.clear();
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        // Cancel the previous search; dropping its task discards its result.
        self.cancel.store(true, Ordering::Relaxed);
        self.task = None;
        self.selected = 0;
        let Some(root) = self.root.clone().filter(|_| !self.query.is_empty()) else {
            self.results = SearchResults::default();
            self.searching = false;
            cx.notify();
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.searching = true;
        let (q, case) = (self.query.clone(), self.case);
        let dirty = self.dirty.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { search_with(&root, &q, case, MAX_RESULTS, &cancel, &dirty) })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.results = res;
                s.searching = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn flat(&self) -> Vec<(usize, usize)> {
        let mut v = Vec::new();
        for (fi, f) in self.results.files.iter().enumerate() {
            for hi in 0..f.hits.len() {
                v.push((fi, hi));
            }
        }
        v
    }

    /// Child index (headers + hits) of the selected hit, for scrolling.
    fn selected_row(&self) -> usize {
        let mut row = 0;
        let mut n = 0;
        for f in &self.results.files {
            row += 1; // file header
            if self.selected < n + f.hits.len() {
                return row + (self.selected - n);
            }
            row += f.hits.len();
            n += f.hits.len();
        }
        0
    }

    fn open(&mut self, flat_ix: usize, cx: &mut Context<Self>) {
        let (Some(root), Some(&(fi, hi))) = (self.root.clone(), self.flat().get(flat_ix)) else { return };
        let f = &self.results.files[fi];
        let h = &f.hits[hi];
        self.selected = flat_ix;
        cx.emit(OpenAt { path: root.join(&f.path), line: h.line, col: h.col });
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(ch) = typed_text(e) {
            self.query.push_str(&ch.replace(['\r', '\n'], ""));
            self.run(cx);
        }
    }
    fn backspace(&mut self, _: &SearchBackspace, _: &mut Window, cx: &mut Context<Self>) {
        self.query.pop();
        self.run(cx);
    }
    fn paste(&mut self, _: &SearchPaste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.query.push_str(&one_line(&t).replace(['\r', '\n'], ""));
            self.run(cx);
        }
    }
    fn toggle_case(&mut self, _: &SearchToggleCase, _: &mut Window, cx: &mut Context<Self>) {
        self.case = !self.case;
        self.run(cx);
    }
    fn up(&mut self, _: &SearchUp, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = self.selected.saturating_sub(1);
        self.scroll.scroll_to_item(self.selected_row());
        cx.notify();
    }
    fn down(&mut self, _: &SearchDown, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = (self.selected + 1).min(self.results.total().saturating_sub(1));
        self.scroll.scroll_to_item(self.selected_row());
        cx.notify();
    }
    fn confirm(&mut self, _: &SearchConfirm, _: &mut Window, cx: &mut Context<Self>) {
        self.open(self.selected, cx);
    }
    fn close(&mut self, _: &SearchClose, _: &mut Window, cx: &mut Context<Self>) {
        self.reset();
        cx.emit(CloseSearch);
    }
}

impl Render for ProjectSearch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::p();
        let mut list = div()
            .id("search-results")
            .flex()
            .flex_col()
            .max_h(px(460.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        let mut flat = 0;
        for f in &self.results.files {
            list = list.child(
                div()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .text_color(rgb(p.dim))
                    .child(SharedString::from(format!("{} ({})", f.path, f.hits.len()))),
            );
            for h in &f.hits {
                let ix = flat;
                flat += 1;
                let (a, m, z) = (
                    h.text[..h.m_start].to_string(),
                    h.text[h.m_start..h.m_end].to_string(),
                    h.text[h.m_end..].to_string(),
                );
                list = list.child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .pl_5()
                        .pr_3()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .when(ix == self.selected, |d| d.bg(rgb(p.hover)))
                        .hover(|s| s.bg(rgb(p.hover)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, _, _, cx| s.open(ix, cx)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .w(px(40.))
                                .text_color(rgb(p.gutter_text))
                                .child(SharedString::from(h.line.to_string())),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .child(SharedString::from(a))
                                .child(div().bg(rgba(p.find_match_a)).child(SharedString::from(m)))
                                .child(SharedString::from(z)),
                        ),
                );
            }
        }
        let status = if self.query.is_empty() {
            String::new()
        } else if self.searching {
            "searching\u{2026}".to_string()
        } else if self.results.total() == 0 {
            "no results".to_string()
        } else {
            let n = self.results.total();
            let mut s = format!("{n} result{} in {} file{}", if n == 1 { "" } else { "s" }, self.results.files.len(), if self.results.files.len() == 1 { "" } else { "s" });
            if self.results.truncated {
                s.push_str(&format!(" \u{b7} more results not shown (first {MAX_RESULTS})"));
            }
            s
        };
        let case_label = if self.case { "Aa" } else { "aa" };
        div()
            .absolute()
            .top(px(40.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .key_context("ProjectSearch")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key))
                    .on_action(cx.listener(Self::up))
                    .on_action(cx.listener(Self::down))
                    .on_action(cx.listener(Self::confirm))
                    .on_action(cx.listener(Self::close))
                    .on_action(cx.listener(Self::backspace))
                    .on_action(cx.listener(Self::paste))
                    .on_action(cx.listener(Self::toggle_case))
                    .w(px(760.))
                    .flex()
                    .flex_col()
                    .bg(rgb(p.panel))
                    .border_1()
                    .border_color(rgb(p.border))
                    .rounded_md()
                    .text_size(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_3()
                            .px_3()
                            .py_2()
                            .border_b_1()
                            .border_color(rgb(p.border))
                            .child(
                                div()
                                    .flex_1()
                                    .text_color(if self.query.is_empty() { rgb(p.dim) } else { rgb(p.fg) })
                                    .child(if self.query.is_empty() {
                                        SharedString::from("Search in project...")
                                    } else {
                                        SharedString::from(self.query.clone())
                                    }),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(rgb(if self.case { p.accent } else { p.dim }))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|s, _, w, cx| {
                                            s.case = !s.case;
                                            s.run(cx);
                                            w.focus(&s.focus);
                                        }),
                                    )
                                    .child(case_label),
                            ),
                    )
                    .child(list)
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .border_t_1()
                            .border_color(rgb(p.border))
                            .text_color(rgb(p.dim))
                            .child(SharedString::from(status)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::write(p.join("src/a.rs"), "fn Foo() {}\n    let foo = 1;\n").unwrap();
        std::fs::write(p.join("b.txt"), "nothing\nFOO bar\n").unwrap();
        std::fs::write(p.join("bin.dat"), b"foo\0foo").unwrap();
        std::fs::create_dir_all(p.join("target")).unwrap();
        std::fs::write(p.join("target/x.txt"), "foo").unwrap();
        d
    }

    fn run(root: &Path, q: &str, case: bool, max: usize) -> SearchResults {
        search(root, q, case, max, &AtomicBool::new(false))
    }

    #[test]
    fn case_insensitive_groups_by_file() {
        let d = tree();
        let r = run(d.path(), "foo", false, 100);
        let names: Vec<_> = r.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(names, ["b.txt", "src/a.rs"]); // binary and target/ skipped
        let a = &r.files[1].hits;
        assert_eq!(a.len(), 2);
        assert_eq!((a[0].line, a[0].col), (1, 4));
        assert_eq!(a[1].text, "let foo = 1;"); // leading whitespace trimmed
        assert_eq!(&a[1].text[a[1].m_start..a[1].m_end], "foo");
        assert_eq!((a[1].line, a[1].col), (2, 9));
        assert!(!r.truncated);
    }

    #[test]
    fn case_sensitive() {
        let d = tree();
        let r = run(d.path(), "foo", true, 100);
        assert_eq!(r.total(), 1);
        assert_eq!(r.files[0].path, "src/a.rs");
    }

    #[test]
    fn cap_truncates() {
        let d = tree();
        let r = run(d.path(), "foo", false, 2);
        assert_eq!(r.total(), 2);
        assert!(r.truncated);
    }

    #[test]
    fn exact_cap_not_truncated() {
        let d = tree();
        let r = run(d.path(), "foo", false, 3);
        assert_eq!(r.total(), 3);
        assert!(!r.truncated);
    }

    #[test]
    fn skips_big_files_and_empty_query() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("big.txt"), "x".repeat(MAX_FILE_BYTES as usize + 1) + "needle").unwrap();
        std::fs::write(d.path().join("ok.txt"), "needle").unwrap();
        assert_eq!(run(d.path(), "needle", true, 10).files.len(), 1);
        assert_eq!(run(d.path(), "", true, 10).total(), 0);
    }

    #[test]
    fn crlf_lines_and_crlf_query_do_not_panic() {
        let (hits, _) = search_text("foo\r\nbar\r\n", "foo\r", true, 10);
        assert!(hits.is_empty() || hits[0].text.starts_with("foo"));
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "needle\r\nneedle").unwrap();
        let r = search(d.path(), "needle\r\n", true, 10, &AtomicBool::new(false));
        assert_eq!(r.total(), 2);
        let hit = &search_text("x needle\r\n", "needle", true, 5).0[0];
        assert_eq!(&hit.text[hit.m_start..hit.m_end], "needle");
    }

    #[test]
    fn overlay_beats_disk_for_dirty_buffers() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "old text\n").unwrap();
        std::fs::write(d.path().join("b.txt"), "unsaved here\n").unwrap();
        let mut ov = HashMap::new();
        ov.insert(d.path().join("a.txt"), "brand new unsaved\n".to_string());
        let c = AtomicBool::new(false);
        assert_eq!(search_with(d.path(), "unsaved", true, 10, &c, &ov).total(), 2);
        assert_eq!(search_with(d.path(), "old", true, 10, &c, &ov).total(), 0);
        assert_eq!(search_with(d.path(), "old", true, 10, &c, &HashMap::new()).total(), 1);
    }

    #[test]
    fn cancel_stops() {
        let d = tree();
        let c = AtomicBool::new(true);
        assert_eq!(search(d.path(), "foo", false, 10, &c).total(), 0);
    }

    #[test]
    fn multiple_matches_per_line_and_unicode_col() {
        let (h, _) = search_text("\u{e9}\u{e9} ab ab", "ab", true, 10);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].col, 4);
        assert_eq!(h[1].col, 7);
    }

    #[test]
    fn long_lines_are_elided_around_match() {
        let line = format!("{}needle{}", "a".repeat(200), "b".repeat(400));
        let (h, _) = search_text(&line, "needle", true, 10);
        let t = &h[0];
        assert!(t.text.starts_with('\u{2026}') && t.text.ends_with('\u{2026}'));
        assert_eq!(&t.text[t.m_start..t.m_end], "needle");
        assert!(t.text.chars().count() < 260);
        assert_eq!(t.col, 201);
    }
}
