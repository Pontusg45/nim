//! The window root: tabs of `EditorView`s plus the cmd-p file switcher.

use crate::buffer::Buffer;
use crate::theme;
use crate::file_tree::{FileTree, OpenTreeFile};
use crate::project_search::{CloseSearch, OpenAt, ProjectSearch};
use crate::fuzzy::{list_files, rank};
use crate::recent;
use crate::changes_panel::{ChangesPanel, Committed, OpenChanged};
use crate::goto::{parse_line_col, qualified_names, rank_symbols};
use crate::input::typed_text;
use crate::status::{conflict_text, read_repo_info, RepoInfo};
use crate::view::{EditorView, FileSynced};
use gpui::{
    actions, div, prelude::*, px, rgb, App, Context, Entity, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, PathPromptOptions, Render, SharedString, Subscription, Window,
};
use nimt_core::Language;
use nimt_store::Repo;
use std::path::{Path, PathBuf};

actions!(
    nimt_workspace,
    [
        OpenFile, CloseTab, NextTab, PrevTab, QuickOpen, SwitcherUp, SwitcherDown,
        SwitcherConfirm, SwitcherCancel, SwitcherBackspace, GotoLine, GotoSymbol,
        ToggleFileTree, FindInProject
    ]
);

const MAX_RESULTS: usize = 12;
const FILE_CAP: usize = 20_000;
/// How often open files are compared with the disk.
const EXTERNAL_POLL: std::time::Duration = std::time::Duration::from_secs(2);

// ---- pure helpers ----

/// Tab index `delta` steps from `active`, wrapping. `len == 0` gives 0.
pub fn cycle_tab(active: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    (active as isize + delta).rem_euclid(len as isize) as usize
}

/// Active index after removing tab `closed` (`len` is the length before removal).
pub fn active_after_close(active: usize, closed: usize, len: usize) -> usize {
    let new_len = len.saturating_sub(1);
    if new_len == 0 {
        return 0;
    }
    let a = if closed < active { active - 1 } else { active };
    a.min(new_len - 1)
}

/// The directory a workspace opened on `file` is rooted at: the nearest
/// ancestor holding `.git`, else the file's directory.
pub fn root_for_file(file: &Path) -> PathBuf {
    let dir = match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let dir = dir.canonicalize().unwrap_or(dir);
    dir.ancestors()
        .find(|a| a.join(".git").exists())
        .map(Path::to_path_buf)
        .unwrap_or(dir)
}

/// `None`: no gutter (no repo, or HEAD lookup failed with a warning).
/// `Some(None)`: in a repo but the file is not in HEAD (every line is Added).
pub fn load_head(file: &Path) -> Option<Option<String>> {
    let parent = match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let repo = Repo::open(&parent).ok()?;
    let warn = |what: &str| eprintln!("nimt-editor: no gutter: {what}");
    let rel = match repo.rel_path(file) {
        Ok(r) => r,
        Err(nimt_store::Error::OutsideRepo(_)) => {
            warn("file is outside the repository root");
            return None;
        }
        Err(e) => {
            warn(&format!("cannot resolve {}: {e}", file.display()));
            return None;
        }
    };
    match repo.read_file(None, &rel) {
        Ok(None) => Some(None),
        Ok(Some(bytes)) => match String::from_utf8(bytes) {
            Ok(s) => Some(Some(s)),
            Err(_) => {
                warn("HEAD version is not valid UTF-8");
                None
            }
        },
        Err(e) => {
            warn(&format!("reading HEAD failed: {e}"));
            None
        }
    }
}

/// Buffer, language and HEAD text for a file; a missing file is an empty
/// buffer that saves to that path.
pub fn load_file(file: &Path) -> std::io::Result<(Buffer, Option<Language>, Option<Option<String>>)> {
    let buffer = if file.exists() {
        Buffer::open(file)?
    } else {
        Buffer::from_text("").with_path(file)
    };
    Ok((buffer, Language::detect(file), load_head(file)))
}

struct Tab {
    view: Entity<EditorView>,
    path: PathBuf,
    _subs: Vec<Subscription>,
}

enum SwitchMode {
    Files,
    Line,
    /// Outline item byte offsets, parallel to `Switcher::labels`.
    Symbol(Vec<usize>),
}

struct Switcher {
    mode: SwitchMode,
    query: String,
    selected: usize,
    results: Vec<usize>,
    /// Candidate labels for `Symbol` mode (files use `Workspace::files`).
    labels: Vec<String>,
}

enum Target {
    File(String),
    Offset(usize),
    Line(usize, Option<usize>),
}

enum FocusTarget {
    None,
    Content,
}

pub struct Workspace {
    root: Option<PathBuf>,
    tabs: Vec<Tab>,
    active: usize,
    focus: FocusHandle,
    switcher_focus: FocusHandle,
    switcher: Option<Switcher>,
    files: Vec<String>,
    want_focus: FocusTarget,
    recent_file: Option<PathBuf>,
    changes: Entity<ChangesPanel>,
    tree: Entity<FileTree>,
    tree_visible: bool,
    search: Entity<ProjectSearch>,
    search_open: bool,
    repo_info: Option<RepoInfo>,
    _subs: Vec<Subscription>,
    _poll: Option<gpui::Task<()>>,
    activation_sub: Option<Subscription>,
}

impl Workspace {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let changes = cx.new(ChangesPanel::new);
        let tree = cx.new(FileTree::new);
        let search = cx.new(ProjectSearch::new);
        let subs = vec![
            cx.subscribe(&tree, |ws: &mut Self, _, ev: &OpenTreeFile, cx| ws.open_path(&ev.0, cx)),
            cx.subscribe(&search, |ws: &mut Self, _, ev: &OpenAt, cx| {
                ws.open_path(&ev.path, cx);
                ws.with_active(cx, |v, cx| v.goto_line_col(ev.line, Some(ev.col), cx));
            }),
            cx.subscribe(&search, |ws: &mut Self, _, _: &CloseSearch, cx| ws.close_search(cx)),
            cx.subscribe(&changes, |ws: &mut Self, _, ev: &OpenChanged, cx| ws.open_path(&ev.0, cx)),
            cx.subscribe(&changes, |ws: &mut Self, _, _: &Committed, cx| ws.after_commit(cx)),
        ];
        // Compare open files with the disk every couple of seconds.
        let poll = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(EXTERNAL_POLL).await;
            if this.update(cx, |ws, cx| ws.check_external(cx)).is_err() {
                break;
            }
        });
        Workspace {
            root: None,
            tabs: Vec::new(),
            active: 0,
            focus: cx.focus_handle(),
            switcher_focus: cx.focus_handle(),
            switcher: None,
            files: Vec::new(),
            want_focus: FocusTarget::Content,
            recent_file: recent::recent_file(),
            changes,
            tree,
            tree_visible: true,
            search,
            search_open: false,
            repo_info: None,
            _subs: subs,
            _poll: Some(poll),
            activation_sub: None,
        }
    }

    pub fn set_root(&mut self, root: PathBuf) {
        self.root = Some(root.canonicalize().unwrap_or(root));
        self.files.clear();
    }

    /// Compare every tab with its file on disk (timer and window activation).
    fn check_external(&mut self, cx: &mut Context<Self>) {
        if crate::settings::reload_if_changed() {
            for t in &self.tabs {
                t.view.update(cx, |v, cx| v.apply_settings(cx));
            }
            cx.notify();
        }
        for t in &self.tabs {
            t.view.update(cx, |v, cx| v.check_external(cx));
        }
    }

    /// Re-read the bookmark and HEAD hash (background) and the change list.
    fn refresh_repo(&mut self, cx: &mut Context<Self>) {
        self.changes.update(cx, |c, cx| c.refresh(cx));
        let Some(root) = self.root.clone() else { return };
        cx.spawn(async move |this, cx| {
            let info = cx.background_executor().spawn(async move { read_repo_info(&root) }).await;
            let _ = this.update(cx, |ws, cx| {
                if ws.repo_info != info {
                    ws.repo_info = info;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn after_commit(&mut self, cx: &mut Context<Self>) {
        for t in &self.tabs {
            t.view.update(cx, |v, cx| v.refresh_head(cx));
        }
        self.refresh_repo(cx);
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// Open a file as a tab (switching to it when already open); a
    /// directory becomes the workspace root.
    pub fn open_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        if path.is_dir() {
            self.set_root(path.to_path_buf());
            cx.notify();
            return;
        }
        let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if let Some(ix) = self.tabs.iter().position(|t| t.path == key) {
            self.activate(ix, cx);
            return;
        }
        let (buffer, lang, head) = match load_file(path) {
            Ok(x) => x,
            Err(e) => {
                eprintln!("nimt-editor: cannot read {}: {e}", path.display());
                return;
            }
        };
        let first_root = self.root.is_none();
        if first_root {
            self.set_root(root_for_file(path));
        }
        let file = path.to_path_buf();
        let panel = self.changes.clone();
        let view = cx.new(|cx| {
            let mut v = EditorView::new(buffer, file, lang, head, cx);
            v.set_changes(panel);
            v
        });
        let subs = vec![
            cx.observe(&view, |_, _, cx| cx.notify()),
            cx.subscribe(&view, |ws: &mut Self, _, _: &FileSynced, cx| ws.refresh_repo(cx)),
        ];
        self.tabs.push(Tab { view, path: key.clone(), _subs: subs });
        // Also when the root came from a directory argument (set before any
        // tab existed); `set_start` ignores an unchanged root.
        if let Some(root) = self.root.clone() {
            self.changes.update(cx, |c, cx| c.set_start(root, cx));
        }
        self.refresh_repo(cx);
        if let Some(f) = &self.recent_file {
            if let Err(e) = recent::record(f, &key) {
                eprintln!("nimt-editor: cannot update recent files: {e}");
            }
        }
        self.activate(self.tabs.len() - 1, cx);
    }

    fn activate(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.tabs.len() {
            self.active = ix;
            self.want_focus = FocusTarget::Content;
            let path = self.tabs[ix].path.clone();
            self.tree.update(cx, |t, cx| t.reveal(&path, cx));
            cx.notify();
        }
    }

    fn remove_tab(&mut self, view: &Entity<EditorView>, cx: &mut Context<Self>) {
        if let Some(ix) = self.tabs.iter().position(|t| &t.view == view) {
            let len = self.tabs.len();
            self.tabs.remove(ix);
            self.active = active_after_close(self.active, ix, len);
            self.want_focus = FocusTarget::Content;
            cx.notify();
        }
    }

    /// Close the active tab, asking about unsaved changes first.
    fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        let view = tab.view.clone();
        if !view.read(cx).is_dirty() {
            self.remove_tab(&view, cx);
            return;
        }
        let ws = cx.entity();
        let v2 = view.clone();
        // Dirty: the callback only ever runs asynchronously, after the prompt.
        view.update(cx, |v, cx| {
            v.request_close_then(move |_, cx| ws.update(cx, |ws, cx| ws.remove_tab(&v2, cx)), window, cx)
        });
    }

    /// Quit, asking for each dirty tab in turn (answering closes that tab).
    pub fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.tabs.iter().position(|t| t.view.read(cx).is_dirty()) else {
            cx.quit();
            return;
        };
        self.active = ix;
        cx.notify();
        let view = self.tabs[ix].view.clone();
        let ws = cx.entity();
        let v2 = view.clone();
        view.update(cx, |v, cx| {
            v.request_close_then(
                move |window, cx| {
                    ws.update(cx, |ws, cx| {
                        ws.remove_tab(&v2, cx);
                        ws.request_quit(window, cx);
                    })
                },
                window,
                cx,
            )
        });
    }

    /// Window-close hook: true to close now.
    pub fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.tabs.iter().any(|t| t.view.read(cx).is_dirty()) {
            self.request_quit(window, cx);
            false
        } else {
            true
        }
    }

    fn open_dialog(&mut self, _: &OpenFile, _: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |ws, cx| {
                    for p in paths {
                        ws.open_path(&p, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        self.close_active(window, cx);
    }
    fn next_tab(&mut self, _: &NextTab, _: &mut Window, cx: &mut Context<Self>) {
        let ix = cycle_tab(self.active, self.tabs.len(), 1);
        self.activate(ix, cx);
    }
    fn prev_tab(&mut self, _: &PrevTab, _: &mut Window, cx: &mut Context<Self>) {
        let ix = cycle_tab(self.active, self.tabs.len(), -1);
        self.activate(ix, cx);
    }

    // ---- switcher ----

    fn quick_open(&mut self, _: &QuickOpen, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone().or_else(|| std::env::current_dir().ok()) else { return };
        self.files = list_files(&root, FILE_CAP);
        let mut sw = Switcher { mode: SwitchMode::Files, query: String::new(), selected: 0, results: Vec::new(), labels: Vec::new() };
        sw.results = rank("", &self.files, MAX_RESULTS);
        self.switcher = Some(sw);
        self.search_open = false;
        window.focus(&self.switcher_focus);
        cx.notify();
    }

    fn goto_line(&mut self, _: &GotoLine, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            return;
        }
        let sw = Switcher { mode: SwitchMode::Line, query: String::new(), selected: 0, results: Vec::new(), labels: Vec::new() };
        self.switcher = Some(sw);
        self.search_open = false;
        window.focus(&self.switcher_focus);
        cx.notify();
    }

    fn goto_symbol(&mut self, _: &GotoSymbol, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.tabs.get(self.active) else { return };
        let items = t.view.read(cx).outline_items(cx);
        let labels = qualified_names(&items);
        let offsets = items.iter().map(|i| i.offset).collect();
        let mut sw = Switcher { mode: SwitchMode::Symbol(offsets), query: String::new(), selected: 0, results: Vec::new(), labels };
        sw.results = rank_symbols("", &sw.labels, MAX_RESULTS);
        self.switcher = Some(sw);
        self.search_open = false;
        window.focus(&self.switcher_focus);
        cx.notify();
    }

    fn toggle_tree(&mut self, _: &ToggleFileTree, _: &mut Window, cx: &mut Context<Self>) {
        self.tree_visible = !self.tree_visible;
        cx.notify();
    }

    fn open_search(&mut self, _: &FindInProject, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone().or_else(|| std::env::current_dir().ok()) else { return };
        self.switcher = None;
        self.search.update(cx, |s, _| s.set_root(root));
        self.search_open = true;
        window.focus(&self.search.read(cx).focus);
        cx.notify();
    }

    fn close_search(&mut self, cx: &mut Context<Self>) {
        self.search_open = false;
        self.want_focus = FocusTarget::Content;
        cx.notify();
    }

    fn close_switcher(&mut self, cx: &mut Context<Self>) {
        self.switcher = None;
        self.want_focus = FocusTarget::Content;
        cx.notify();
    }

    fn requery(&mut self) {
        if let Some(sw) = &mut self.switcher {
            sw.results = match sw.mode {
                SwitchMode::Files => rank(&sw.query, &self.files, MAX_RESULTS),
                SwitchMode::Symbol(_) => rank_symbols(&sw.query, &sw.labels, MAX_RESULTS),
                SwitchMode::Line => Vec::new(),
            };
            sw.selected = 0;
        }
    }

    fn switcher_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(ch) = typed_text(e) else { return };
        if let Some(sw) = &mut self.switcher {
            sw.query.push_str(ch);
            self.requery();
            cx.notify();
        }
    }
    fn switcher_backspace(&mut self, _: &SwitcherBackspace, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(sw) = &mut self.switcher {
            sw.query.pop();
            self.requery();
            cx.notify();
        }
    }
    fn switcher_up(&mut self, _: &SwitcherUp, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(sw) = &mut self.switcher {
            sw.selected = sw.selected.saturating_sub(1);
            cx.notify();
        }
    }
    fn switcher_down(&mut self, _: &SwitcherDown, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(sw) = &mut self.switcher {
            sw.selected = (sw.selected + 1).min(sw.results.len().saturating_sub(1));
            cx.notify();
        }
    }
    fn switcher_cancel(&mut self, _: &SwitcherCancel, _: &mut Window, cx: &mut Context<Self>) {
        self.close_switcher(cx);
    }
    fn switcher_confirm(&mut self, _: &SwitcherConfirm, _: &mut Window, cx: &mut Context<Self>) {
        let Some(sw) = self.switcher.as_ref() else { return };
        let pick = sw.results.get(sw.selected).copied();
        let target = match &sw.mode {
            SwitchMode::Files => pick.map(|i| Target::File(self.files[i].clone())),
            SwitchMode::Symbol(offsets) => pick.map(|i| Target::Offset(offsets[i])),
            SwitchMode::Line => parse_line_col(&sw.query).map(|(l, c)| Target::Line(l, c)),
        };
        self.close_switcher(cx);
        match target {
            Some(Target::File(rel)) => {
                if let Some(root) = self.root.clone() {
                    self.open_path(&root.join(rel), cx);
                }
            }
            Some(Target::Offset(off)) => self.with_active(cx, |v, cx| v.goto_offset(off, cx)),
            Some(Target::Line(l, c)) => self.with_active(cx, |v, cx| v.goto_line_col(l, c, cx)),
            None => {}
        }
    }

    fn with_active(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut EditorView, &mut Context<EditorView>)) {
        if let Some(t) = self.tabs.get(self.active) {
            t.view.update(cx, f);
        }
    }

    fn render_switcher(&self, sw: &Switcher, line_count: usize) -> impl IntoElement {
        let names: &[String] = match sw.mode {
            SwitchMode::Files => &self.files,
            _ => &sw.labels,
        };
        let rows = sw.results.iter().enumerate().map(|(row, &i)| {
            div()
                .px_3()
                .py_1()
                .when(row == sw.selected, |d| d.bg(rgb(theme::p().hover)))
                .child(SharedString::from(names[i].clone()))
        });
        let hint = match sw.mode {
            SwitchMode::Files => "Go to file...".to_string(),
            SwitchMode::Symbol(_) => "Go to symbol...".to_string(),
            SwitchMode::Line => format!("Go to line (1-{line_count}, LINE:COL)..."),
        };
        let query = if sw.query.is_empty() {
            SharedString::from(hint)
        } else {
            SharedString::from(sw.query.clone())
        };
        div()
            .absolute()
            .top(px(40.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .key_context("Switcher")
                    .track_focus(&self.switcher_focus)
                    .w(px(560.))
                    .flex()
                    .flex_col()
                    .bg(rgb(theme::p().panel))
                    .border_1()
                    .border_color(rgb(theme::p().border))
                    .rounded_md()
                    .text_size(px(13.))
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .border_b_1()
                            .border_color(rgb(theme::p().border))
                            .text_color(if sw.query.is_empty() { rgb(theme::p().dim) } else { rgb(theme::p().fg) })
                            .child(query),
                    )
                    .children(rows),
            )
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let unsaved = self.tabs.iter().filter(|t| t.view.read(cx).is_dirty()).count();
        self.changes.update(cx, |c, cx| c.set_unsaved(unsaved, cx));
        if matches!(self.want_focus, FocusTarget::Content) && self.switcher.is_none() && !self.search_open {
            self.want_focus = FocusTarget::None;
            match self.tabs.get(self.active) {
                Some(t) => window.focus(&t.view.focus_handle(cx)),
                None => window.focus(&self.focus),
            }
        }
        if self.activation_sub.is_none() {
            self.activation_sub = Some(cx.observe_window_activation(window, |ws, window, cx| {
                if window.is_window_active() {
                    ws.check_external(cx);
                    ws.refresh_repo(cx);
                }
            }));
        }
        if let Some(r) = self.root.clone() {
            self.tree.update(cx, |t, cx| t.set_root(r, cx));
        }
        let changed: std::collections::HashMap<PathBuf, char> = {
            let c = self.changes.read(cx);
            match c.root() {
                Some(r) => c.files().iter().map(|f| (r.join(&f.path), f.status)).collect(),
                None => Default::default(),
            }
        };
        self.tree.update(cx, |t, cx| t.set_changed(changed, cx));
        let line_count = self.tabs.get(self.active).map_or(0, |t| t.view.read(cx).line_count());
        let title = match self.tabs.get(self.active) {
            Some(t) => {
                let v = t.view.read(cx);
                format!("{}{} \u{2014} nimt", if v.is_dirty() { "\u{2022} " } else { "" }, v.name())
            }
            None => "nimt".to_string(),
        };
        window.set_window_title(&title);

        let tab_bar = (!self.tabs.is_empty()).then(|| {
            let tabs = self.tabs.iter().enumerate().map(|(ix, t)| {
                let v = t.view.read(cx);
                let label = format!("{}{}", if v.is_dirty() { "\u{2022} " } else { "" }, v.name());
                div()
                    .px_3()
                    .flex()
                    .items_center()
                    .h_full()
                    .border_r_1()
                    .border_color(rgb(theme::p().line))
                    .text_color(if ix == self.active { rgb(theme::p().fg) } else { rgb(theme::p().dim) })
                    .when(ix == self.active, |d| d.bg(rgb(theme::p().bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ws, _, _, cx| ws.activate(ix, cx)),
                    )
                    .child(SharedString::from(label))
            });
            div()
                .flex()
                .flex_row()
                .flex_none()
                .h(px(28.))
                .w_full()
                .bg(rgb(theme::p().panel))
                .border_b_1()
                .border_color(rgb(theme::p().line))
                .text_size(px(12.))
                .children(tabs)
        });

        let content = match self.tabs.get(self.active) {
            Some(t) => div().flex_1().min_h_0().w_full().child(t.view.clone()),
            None => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(theme::p().dim))
                .child("cmd-o to open a file \u{b7} cmd-p to switch files"),
        };

        let status_bar = self.tabs.get(self.active).map(|t| {
            let st = t.view.read(cx).status(cx);
            let item = |text: String| div().flex_none().child(SharedString::from(text));
            let conflicts = conflict_text(st.conflicts).map(|text| {
                let first = st.first_conflict;
                div()
                    .flex_none()
                    .text_color(rgb(theme::p().red))
                    .hover(|s| s.text_color(rgb(theme::p().fg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ws, _, _, cx| {
                            if let Some(off) = first {
                                ws.with_active(cx, |v, cx| v.goto_offset(off, cx));
                            }
                        }),
                    )
                    .child(SharedString::from(text))
            });
            div()
                .flex()
                .flex_row()
                .flex_none()
                .items_center()
                .gap_4()
                .px_3()
                .h(px(22.))
                .w_full()
                .bg(rgb(theme::p().panel))
                .border_t_1()
                .border_color(rgb(theme::p().line))
                .text_size(px(12.))
                .text_color(rgb(theme::p().dim))
                .child(item(st.cursor))
                .child(item(st.language.to_string()))
                .child(item(st.indent))
                .children(st.note.clone().map(|n| div().text_color(rgb(theme::p().red)).child(SharedString::from(n))))
                .children(self.repo_info.as_ref().map(|r| item(r.text())))
                .children(conflicts)
        });

        div()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::open_dialog))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::prev_tab))
            .on_action(cx.listener(Self::quick_open))
            .on_action(cx.listener(Self::goto_line))
            .on_action(cx.listener(Self::goto_symbol))
            .on_action(cx.listener(Self::toggle_tree))
            .on_action(cx.listener(Self::open_search))
            .on_action(cx.listener(Self::switcher_up))
            .on_action(cx.listener(Self::switcher_down))
            .on_action(cx.listener(Self::switcher_confirm))
            .on_action(cx.listener(Self::switcher_cancel))
            .on_action(cx.listener(Self::switcher_backspace))
            .on_key_down(cx.listener(Self::switcher_key))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::p().bg))
            .text_color(rgb(theme::p().fg))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .children((self.tree_visible && self.root.is_some()).then(|| {
                        div()
                            .flex_none()
                            .w(px(240.))
                            .h_full()
                            .border_r_1()
                            .border_color(rgb(theme::p().line))
                            .child(self.tree.clone())
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .children(tab_bar)
                            .child(content),
                    ),
            )
            .children(status_bar)
            .children(self.search_open.then(|| self.search.clone()))
            .children(self.switcher.as_ref().map(|sw| self.render_switcher(sw, line_count)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycling_wraps() {
        assert_eq!(cycle_tab(0, 3, 1), 1);
        assert_eq!(cycle_tab(2, 3, 1), 0);
        assert_eq!(cycle_tab(0, 3, -1), 2);
        assert_eq!(cycle_tab(0, 0, 1), 0);
    }

    #[test]
    fn active_after_close_cases() {
        assert_eq!(active_after_close(2, 2, 3), 1); // closed last active
        assert_eq!(active_after_close(1, 0, 3), 0); // closed before active
        assert_eq!(active_after_close(0, 1, 3), 0); // closed after active
        assert_eq!(active_after_close(1, 1, 3), 1); // next tab slides in
        assert_eq!(active_after_close(0, 0, 1), 0); // last tab
    }

    #[test]
    fn root_is_git_ancestor_or_dir() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().canonicalize().unwrap();
        std::fs::create_dir_all(p.join("a/b")).unwrap();
        std::fs::write(p.join("a/b/f.rs"), "").unwrap();
        assert_eq!(root_for_file(&p.join("a/b/f.rs")), p.join("a/b"));
        std::fs::create_dir(p.join(".git")).unwrap();
        assert_eq!(root_for_file(&p.join("a/b/f.rs")), p);
    }

    #[test]
    fn load_missing_file_is_empty_buffer() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("new.rs");
        let (b, lang, _) = load_file(&f).unwrap();
        assert!(b.is_empty());
        assert_eq!(b.path(), Some(f.as_path()));
        assert!(lang.is_some());
    }
}
