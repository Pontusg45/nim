//! The window root: tabs of `EditorView`s plus the cmd-p file switcher.

use crate::bookmarks::{self, BookmarkEntry, ConflictFile, OpError, OpReport};
use crate::buffer::Buffer;
use crate::theme;
use crate::file_tree::{FileTree, OpenTreeFile};
use crate::project_search::{CloseSearch, OpenAt, ProjectSearch};
use crate::fuzzy::{list_files, rank};
use crate::recent;
use crate::session::{self, PaneState, Session, TabState};
use crate::changes_panel::{ChangesPanel, Committed, OpenChanged, OpenDiffFor};
use crate::diffview::{self, DiffRequest, OpenLiveAt};
use crate::goto::{parse_line_col, qualified_names, rank_symbols};
use crate::input::typed_text;
use crate::status::{conflict_text, read_repo_info, RepoInfo};
use crate::timetravel::{self, OpenRevision, RestoreRequest};
use crate::lsp::{nav::Location, pos::Encoding};
use crate::view::{EditorView, FileSynced, OpenLocations};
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
        ToggleFileTree, FindInProject, SplitPane, FocusPane1, FocusPane2, FocusPane3,
        MoveTabLeft, MoveTabRight, BookmarkSwitcher, SwitcherMerge, SwitcherCreate,
        NextConflict, PrevConflict
    ]
);

const MAX_RESULTS: usize = 12;
const FILE_CAP: usize = 20_000;
/// How often open files are compared with the disk.
const EXTERNAL_POLL: std::time::Duration = std::time::Duration::from_secs(2);
/// Quiet time before a changed session is written.
const SAVE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(1000);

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

impl Tab {
    /// A read-only snapshot tab (its `path` is `<file>@<change>`).
    fn view_is_revision(&self) -> bool {
        let p = self.path.to_string_lossy();
        p.contains("@diff:") || p.rsplit_once('@').is_some_and(|(_, h)| h.len() == 64)
    }
}

/// One column of the editor area: its own tabs, active tab and tab bar.
#[derive(Default)]
struct Pane {
    tabs: Vec<Tab>,
    active: usize,
}

enum SwitchMode {
    Files,
    Line,
    /// Outline item byte offsets, parallel to `Switcher::labels`.
    Symbol(Vec<usize>),
    /// Bookmarks (sorted); `Switcher::labels` holds their rows, `results` indexes both.
    Bookmarks(Vec<BookmarkEntry>),
    /// Definition targets; `Switcher::labels` holds their rows.
    Locations(Vec<Location>, Encoding),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BmOp {
    Checkout,
    Merge,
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
    Location(Location, Encoding),
}

enum FocusTarget {
    None,
    Content,
}

pub struct Workspace {
    root: Option<PathBuf>,
    panes: Vec<Pane>,
    focused: usize,
    focus: FocusHandle,
    switcher_focus: FocusHandle,
    /// Move focus to the switcher on the next render (opened without a window).
    focus_switcher: bool,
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
    /// Outcome of the last bookmark operation, shown in the status bar for a while.
    note: Option<String>,
    note_task: Option<gpui::Task<()>>,
    /// A checkout / merge is in flight.
    busy: bool,
    /// Files the last merge left conflicted (for "next conflict").
    conflict_files: Vec<PathBuf>,
    last_saved: Option<String>,
    save_task: Option<gpui::Task<()>>,
    /// A quit is in progress: tabs removed by its prompts must not reach the session file.
    quitting: bool,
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
            cx.observe(&tree, |ws: &mut Self, _, cx| ws.schedule_save(cx)),
            cx.subscribe(&search, |ws: &mut Self, _, ev: &OpenAt, cx| {
                ws.open_path(&ev.path, cx);
                ws.with_active(cx, |v, cx| v.goto_line_col(ev.line, Some(ev.col), cx));
            }),
            cx.subscribe(&search, |ws: &mut Self, _, _: &CloseSearch, cx| ws.close_search(cx)),
            cx.subscribe(&changes, |ws: &mut Self, _, ev: &OpenChanged, cx| ws.open_path(&ev.0, cx)),
            cx.subscribe(&changes, |ws: &mut Self, _, _: &Committed, cx| ws.after_commit(cx)),
            cx.subscribe(&changes, |ws: &mut Self, _, ev: &OpenDiffFor, cx| {
                ws.open_diff(&DiffRequest { live: ev.0.clone(), from: None, to: None }, cx)
            }),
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
            panes: vec![Pane::default()],
            focused: 0,
            focus: cx.focus_handle(),
            switcher_focus: cx.focus_handle(),
            focus_switcher: false,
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
            note: None,
            note_task: None,
            busy: false,
            conflict_files: Vec::new(),
            last_saved: None,
            save_task: None,
            quitting: false,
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
            for v in self.all_views() {
                v.update(cx, |v, cx| v.apply_settings(cx));
            }
            // Language servers: restart changed / failed ones, re-attach.
            crate::lsp::manager(cx).update(cx, |m, mcx| m.settings_changed(mcx));
            cx.notify();
        }
        for v in self.all_views() {
            v.update(cx, |v, cx| v.check_external(cx));
        }
        self.tree.update(cx, |t, cx| t.refresh(cx));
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
        for v in self.all_views() {
            v.update(cx, |v, cx| v.refresh_head(cx));
        }
        self.refresh_repo(cx);
    }

    fn all_views(&self) -> Vec<Entity<EditorView>> {
        self.panes.iter().flat_map(|p| p.tabs.iter().map(|t| t.view.clone())).collect()
    }

    fn pane(&self) -> &Pane {
        &self.panes[self.focused]
    }

    fn pane_mut(&mut self) -> &mut Pane {
        &mut self.panes[self.focused]
    }

    fn active_view(&self) -> Option<&Entity<EditorView>> {
        let p = self.pane();
        p.tabs.get(p.active).map(|t| &t.view)
    }

    pub fn tab_count(&self) -> usize {
        self.panes.iter().map(|p| p.tabs.len()).sum()
    }

    pub fn pane_count(&self) -> usize {
        self.panes.len()
    }

    // ---- session ----

    fn snapshot(&self, cx: &App) -> Session {
        let panes = self
            .panes
            .iter()
            .map(|p| PaneState {
                tabs: p
                    .tabs
                    .iter()
                    .filter(|t| !t.view_is_revision())
                    .map(|t| {
                        let v = t.view.read(cx);
                        TabState { path: t.path.clone(), cursor: v.cursor(), scroll_line: v.scroll_line() }
                    })
                    .collect(),
                // Revision tabs are not saved: count only the saved ones before it.
                active: p.tabs.iter().take(p.active).filter(|t| !t.view_is_revision()).count(),
            })
            .collect();
        let mut expanded: Vec<PathBuf> = self.tree.read(cx).expanded().iter().cloned().collect();
        expanded.sort();
        Session { panes, active_pane: self.focused, expanded }
    }

    fn session_path(&self) -> Option<PathBuf> {
        session::session_file(self.root.as_ref()?, session::home_dir().as_deref())
    }

    /// Write the session now (skipped when unchanged since the last write).
    pub fn save_session(&mut self, cx: &App) {
        let Some(file) = self.session_path() else { return };
        let snap = self.snapshot(cx);
        let json = snap.to_json();
        if self.last_saved.as_deref() == Some(json.as_str()) {
            return;
        }
        match session::save(&file, &snap) {
            Ok(()) => self.last_saved = Some(json),
            Err(e) => eprintln!("nimt-editor: cannot save session: {e}"),
        }
    }

    /// Debounced `save_session`.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.quitting || self.root.is_none() {
            return;
        }
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DEBOUNCE).await;
            let _ = this.update(cx, |ws, cx| ws.save_session(cx));
        }));
    }

    /// Rebuild panes and tabs from the saved session for the current root
    /// (missing files are skipped). Returns whether any tab was restored.
    pub fn restore_session(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(root) = self.root.clone() else { return false };
        let Some(mut s) = self.session_path().and_then(|f| session::load(&f)) else { return false };
        if s.prune(|p| p.exists()) == 0 {
            return false;
        }
        self.tree.update(cx, |t, cx| {
            t.set_root(root, cx);
            t.set_expanded(s.expanded.clone(), cx);
        });
        for (pi, ps) in s.panes.iter().enumerate() {
            if pi > 0 {
                self.panes.push(Pane::default());
            }
            for ts in &ps.tabs {
                if let Some(ix) = self.push_tab(pi, &ts.path, false, false, cx) {
                    let view = self.panes[pi].tabs[ix].view.clone();
                    view.update(cx, |v, cx| v.restore_position(ts.cursor, ts.scroll_line, cx));
                }
            }
            // A tab that failed to load can leave a pane empty or `active` out of range.
            let p = &mut self.panes[pi];
            p.active = ps.active.min(p.tabs.len().saturating_sub(1));
        }
        let kept: Vec<bool> = self.panes.iter().map(|p| !p.tabs.is_empty()).collect();
        let focused = session::map_active_pane(s.active_pane, &kept);
        self.panes.retain(|p| !p.tabs.is_empty());
        if self.panes.is_empty() {
            self.panes.push(Pane::default());
        }
        self.focused = focused.min(self.panes.len() - 1);
        self.want_focus = FocusTarget::Content;
        cx.notify();
        true
    }

    /// Startup: a directory argument or no argument restores the saved
    /// session; a file argument opens in the restored layout. `fallback`
    /// (the most recent file) is used only when there is no argument and
    /// nothing was restored.
    pub fn start(&mut self, arg: Option<PathBuf>, fallback: Option<PathBuf>, cx: &mut Context<Self>) {
        let (root, open, fallback) = match (arg, fallback) {
            (Some(d), _) if d.is_dir() => (Some(d), None, None),
            (Some(f), _) => (Some(root_for_file(&f)), Some(f), None),
            (None, Some(f)) => (Some(root_for_file(&f)), None, Some(f)),
            (None, None) => (None, None, None),
        };
        if let Some(r) = root {
            self.set_root(r);
        }
        let restored = self.restore_session(cx);
        match (open, fallback) {
            (Some(f), _) => self.open_path(&f, cx),
            (None, Some(f)) if !restored => self.open_path(&f, cx),
            _ => {}
        }
        cx.notify();
    }

    /// Open a file as a tab in the focused pane (switching to it when
    /// already open there); a directory becomes the workspace root.
    pub fn open_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.open_path_as(path, false, cx);
    }

    /// `open_path`; false when the file could not be opened.
    fn open_path_as(&mut self, path: &Path, read_only: bool, cx: &mut Context<Self>) -> bool {
        if path.is_dir() {
            self.set_root(path.to_path_buf());
            cx.notify();
            return true;
        }
        let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if let Some(ix) = self.pane().tabs.iter().position(|t| t.path == key) {
            self.activate(ix, cx);
            return true;
        }
        if self.root.is_none() {
            self.set_root(root_for_file(path));
        }
        match self.push_tab(self.focused, path, true, read_only, cx) {
            Some(ix) => {
                self.activate(ix, cx);
                true
            }
            None => false,
        }
    }

    fn view_subs(&mut self, view: &Entity<EditorView>, cx: &mut Context<Self>) -> Vec<Subscription> {
        vec![
            cx.observe(view, |ws, _, cx| {
                ws.schedule_save(cx);
                cx.notify();
            }),
            // A save or reload may leave other views of the same file stale.
            cx.subscribe(view, |ws: &mut Self, _, _: &FileSynced, cx| {
                ws.refresh_repo(cx);
                for v in ws.all_views() {
                    v.update(cx, |v, cx| v.check_external(cx));
                }
            }),
            cx.subscribe(view, |ws: &mut Self, v, ev: &OpenRevision, cx| {
                if let Some(live) = v.read(cx).path().map(|p| p.to_path_buf()) {
                    ws.open_revision(&live, ev, cx);
                }
            }),
            cx.subscribe(view, |ws: &mut Self, v, ev: &RestoreRequest, cx| ws.restore_statement(&v, ev, cx)),
            cx.subscribe(view, |ws: &mut Self, _, ev: &DiffRequest, cx| ws.open_diff(ev, cx)),
            cx.subscribe(view, |ws: &mut Self, _, ev: &OpenLiveAt, cx| ws.open_live_at(ev, cx)),
            cx.subscribe(view, |ws: &mut Self, _, ev: &OpenLocations, cx| ws.open_locations(ev, cx)),
        ]
    }

    /// (pane, index) of the tab with `key`, in any pane.
    /// Go to a definition target in whichever file holds it.
    fn jump_to_location(&mut self, loc: &Location, enc: Encoding, cx: &mut Context<Self>) {
        // Targets outside the workspace (std, node_modules deps) open read-only.
        let outside = self.root.as_ref().is_some_and(|r| !loc.path.canonicalize().unwrap_or_else(|_| loc.path.clone()).starts_with(r));
        if !self.open_path_as(&loc.path, outside, cx) {
            self.set_note(format!("cannot open {}", loc.path.display()), cx);
            return;
        }
        let (line, character) = (loc.line, loc.character);
        self.with_active(cx, |v, cx| v.goto_lsp(line, character, enc, cx));
    }

    /// One definition: jump. Several: pick from a list.
    fn open_locations(&mut self, ev: &OpenLocations, cx: &mut Context<Self>) {
        if let [loc] = ev.locations.as_slice() {
            return self.jump_to_location(loc, ev.enc, cx);
        }
        let root = self.root.clone();
        let labels = ev
            .locations
            .iter()
            .map(|l| {
                let shown = root.as_ref().and_then(|r| l.path.strip_prefix(r).ok()).unwrap_or(&l.path);
                format!("{}:{}:{}", shown.display(), l.line + 1, l.character + 1)
            })
            .collect::<Vec<_>>();
        let results = (0..labels.len().min(MAX_RESULTS)).collect();
        self.switcher =
            Some(Switcher { mode: SwitchMode::Locations(ev.locations.clone(), ev.enc), query: String::new(), selected: 0, results, labels });
        self.search_open = false;
        self.focus_switcher = true;
        cx.notify();
    }

    fn find_tab(&self, key: &Path) -> Option<(usize, usize)> {
        self.panes.iter().enumerate().find_map(|(pi, p)| p.tabs.iter().position(|t| t.path == key).map(|ix| (pi, ix)))
    }

    fn show_tab(&mut self, pi: usize, ix: usize, cx: &mut Context<Self>) {
        self.focus_pane(pi, cx);
        self.activate(ix, cx);
    }

    /// A diff tab's line was clicked: commit diffs open that revision at the
    /// line; working-copy diffs jump in the live buffer (mapped through the
    /// statement when it has unsaved edits).
    fn open_live_at(&mut self, ev: &OpenLiveAt, cx: &mut Context<Self>) {
        match ev.at {
            Some(change) => {
                self.open_revision(&ev.live, &OpenRevision { change, anchor: None }, cx);
                self.with_active(cx, |v, cx| v.goto_line_col(ev.line, None, cx));
            }
            None => {
                let key = ev.live.canonicalize().unwrap_or_else(|_| ev.live.clone());
                match self.find_tab(&key) {
                    Some((pi, ix)) => self.show_tab(pi, ix, cx),
                    None => self.open_path(&ev.live, cx),
                }
                self.with_active(cx, |v, cx| v.goto_diff_line(ev.line, ev.node, cx));
            }
        }
    }

    /// Open `ev.change` of `live` as a read-only tab (an existing one in any
    /// pane is shown instead).
    fn open_revision(&mut self, live: &Path, ev: &OpenRevision, cx: &mut Context<Self>) {
        let live_key = live.canonicalize().unwrap_or_else(|_| live.to_path_buf());
        let key = PathBuf::from(format!("{}@{}", live_key.display(), ev.change));
        if let Some((pi, ix)) = self.find_tab(&key) {
            self.show_tab(pi, ix, cx);
            return;
        }
        let travel = match timetravel::open(live, ev.change, ev.anchor) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("nimt-editor: cannot open {} at {}: {e}", live.display(), ev.change.short());
                self.set_note(format!("Cannot open {} at {}: {e}", live.display(), &ev.change.short()[..8]), cx);
                return;
            }
        };
        let view = cx.new(|cx| EditorView::new_revision(travel, cx));
        let subs = self.view_subs(&view, cx);
        let pi = self.focused;
        self.panes[pi].tabs.push(Tab { view, path: key, _subs: subs });
        let ix = self.panes[pi].tabs.len() - 1;
        self.activate(ix, cx);
    }

    /// Open the structural diff of `req` in a read-only tab (an existing one
    /// in any pane is recomputed and shown).
    fn open_diff(&mut self, req: &DiffRequest, cx: &mut Context<Self>) {
        let data = match diffview::load(req) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("nimt-editor: cannot diff {}: {e}", req.live.display());
                self.set_note(format!("Cannot diff {}: {e}", req.live.display()), cx);
                return;
            }
        };
        let live_key = req.live.canonicalize().unwrap_or_else(|_| req.live.clone());
        let key = PathBuf::from(format!("{}@diff:{}", live_key.display(), data.key));
        let mut data = data;
        data.live = live_key;
        if let Some((pi, ix)) = self.find_tab(&key) {
            // Re-open fresh: the working copy may have changed since.
            self.replace_diff_tab(pi, ix, data, key, cx);
            self.show_tab(pi, ix, cx);
            return;
        }
        let view = cx.new(|cx| EditorView::new_diff(data, key.clone(), cx));
        let subs = self.view_subs(&view, cx);
        let pi = self.focused;
        self.panes[pi].tabs.push(Tab { view, path: key, _subs: subs });
        let ix = self.panes[pi].tabs.len() - 1;
        self.activate(ix, cx);
    }

    fn replace_diff_tab(&mut self, pi: usize, ix: usize, data: diffview::DiffData, key: PathBuf, cx: &mut Context<Self>) {
        let view = cx.new(|cx| EditorView::new_diff(data, key.clone(), cx));
        let subs = self.view_subs(&view, cx);
        self.panes[pi].tabs[ix] = Tab { view, path: key, _subs: subs };
    }

    /// Recompute every open diff tab (the working copy or HEAD changed).
    fn refresh_diff_tabs(&mut self, cx: &mut Context<Self>) {
        let mut todo = Vec::new();
        for (pi, p) in self.panes.iter().enumerate() {
            for (ix, t) in p.tabs.iter().enumerate() {
                let s = t.path.to_string_lossy();
                if let Some((live, k)) = s.rsplit_once("@diff:") {
                    if let Some((from, to)) = diffview::parse_key(k) {
                        todo.push((pi, ix, DiffRequest { live: PathBuf::from(live), from: Some(from), to }));
                    }
                }
            }
        }
        for (pi, ix, req) in todo {
            let Ok(mut data) = diffview::load(&req) else { continue };
            data.live = req.live.clone();
            let key = self.panes[pi].tabs[ix].path.clone();
            self.replace_diff_tab(pi, ix, data, key, cx);
        }
    }

    /// Apply a revision tab's "restore this statement" to the live file's
    /// tab (opening it when needed) and report back in the revision tab.
    fn restore_statement(&mut self, from: &Entity<EditorView>, req: &RestoreRequest, cx: &mut Context<Self>) {
        let live_key = req.live.canonicalize().unwrap_or_else(|_| req.live.clone());
        let find = |ws: &Self| {
            ws.panes.iter().enumerate().find_map(|(pi, p)| {
                p.tabs.iter().position(|t| t.path == live_key && !t.view_is_revision()).map(|ix| (pi, ix))
            })
        };
        if find(self).is_none() {
            self.open_path(&req.live, cx);
        }
        let Some((pi, ix)) = find(self) else {
            from.update(cx, |v, cx| v.set_travel_note(Some("cannot open the live file".into()), cx));
            return;
        };
        let live = self.panes[pi].tabs[ix].view.clone();
        let res = live.update(cx, |v, cx| v.restore_statement(req, cx));
        let note = match res {
            Ok(m) => {
                self.focus_pane(pi, cx);
                self.activate(ix, cx);
                m
            }
            Err(e) => e,
        };
        from.update(cx, |v, cx| v.set_travel_note(Some(note), cx));
    }

    /// Load `path` into a new tab at the end of pane `pi`; its index.
    fn push_tab(&mut self, pi: usize, path: &Path, record: bool, read_only: bool, cx: &mut Context<Self>) -> Option<usize> {
        let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let (buffer, lang, head) = match load_file(path) {
            Ok(x) => x,
            Err(e) => {
                eprintln!("nimt-editor: cannot read {}: {e}", path.display());
                return None;
            }
        };
        let buffer = if read_only { buffer.read_only() } else { buffer };
        let file = path.to_path_buf();
        let panel = self.changes.clone();
        let root = self.root.clone();
        let key2 = key.clone();
        let view = cx.new(|cx| {
            let mut v = EditorView::new(buffer, file, lang, head, cx);
            v.set_changes(panel);
            // Files outside the workspace root have no server of ours.
            if let Some(root) = root.filter(|r| key2.starts_with(r)) {
                v.attach_lsp(&root, cx);
            }
            v
        });
        let subs = self.view_subs(&view, cx);
        self.panes[pi].tabs.push(Tab { view, path: key.clone(), _subs: subs });
        if let Some(root) = self.root.clone() {
            self.changes.update(cx, |c, cx| c.set_start(root, cx));
        }
        self.refresh_repo(cx);
        if record {
            if let Some(f) = &self.recent_file {
                if let Err(e) = recent::record(f, &key) {
                    eprintln!("nimt-editor: cannot update recent files: {e}");
                }
            }
        }
        Some(self.panes[pi].tabs.len() - 1)
    }

    fn activate(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.pane().tabs.len() {
            self.pane_mut().active = ix;
            self.want_focus = FocusTarget::Content;
            self.quitting = false;
            let path = self.pane().tabs[ix].path.clone();
            self.tree.update(cx, |t, cx| t.reveal(&path, cx));
            self.schedule_save(cx);
            cx.notify();
        }
    }

    fn focus_pane(&mut self, pi: usize, cx: &mut Context<Self>) {
        if pi < self.panes.len() && pi != self.focused {
            self.focused = pi;
            self.want_focus = FocusTarget::Content;
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// Drop pane `pi` if it is empty and not the last one.
    fn prune_pane(&mut self, pi: usize) {
        if self.panes[pi].tabs.is_empty() && self.panes.len() > 1 {
            let len = self.panes.len();
            self.panes.remove(pi);
            self.focused = session::focus_after_pane_removal(self.focused, pi, len);
        }
    }

    fn remove_tab(&mut self, view: &Entity<EditorView>, cx: &mut Context<Self>) {
        for pi in 0..self.panes.len() {
            if let Some(ix) = self.panes[pi].tabs.iter().position(|t| &t.view == view) {
                let p = &mut self.panes[pi];
                let len = p.tabs.len();
                p.tabs.remove(ix);
                p.active = active_after_close(p.active, ix, len);
                self.prune_pane(pi);
                self.want_focus = FocusTarget::Content;
                if !self.quitting {
                    self.schedule_save(cx);
                }
                cx.notify();
                return;
            }
        }
    }

    /// Close the active tab, asking about unsaved changes first.
    fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quitting = false;
        let Some(view) = self.active_view().cloned() else { return };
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

    /// Split the active tab into a new pane to the right (same file, a
    /// second independent view; saves sync through reload-on-change).
    fn split_pane(&mut self, _: &SplitPane, _: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = session::split_index(self.focused, self.panes.len()) else { return };
        let Some(tab) = self.pane().tabs.get(self.pane().active) else { return };
        let path = tab.path.clone();
        let (cursor, scroll) = {
            let v = tab.view.read(cx);
            (v.cursor(), v.scroll_line())
        };
        self.panes.insert(at, Pane::default());
        match self.push_tab(at, &path, false, false, cx) {
            Some(ix) => {
                let view = self.panes[at].tabs[ix].view.clone();
                view.update(cx, |v, cx| v.restore_position(cursor, scroll, cx));
                self.focused = at;
                self.activate(ix, cx);
            }
            None => {
                self.panes.remove(at);
            }
        }
    }

    fn focus_pane_n(&mut self, n: usize, cx: &mut Context<Self>) {
        self.focus_pane(n, cx);
    }
    fn focus_pane_1(&mut self, _: &FocusPane1, _: &mut Window, cx: &mut Context<Self>) {
        self.focus_pane_n(0, cx);
    }
    fn focus_pane_2(&mut self, _: &FocusPane2, _: &mut Window, cx: &mut Context<Self>) {
        self.focus_pane_n(1, cx);
    }
    fn focus_pane_3(&mut self, _: &FocusPane3, _: &mut Window, cx: &mut Context<Self>) {
        self.focus_pane_n(2, cx);
    }

    /// Move the active tab to the neighbouring pane (the view moves with it).
    fn move_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(to) = session::neighbour(self.focused, self.panes.len(), delta) else { return };
        let from = self.focused;
        let p = self.pane_mut();
        if p.active >= p.tabs.len() {
            return;
        }
        let ix = p.active;
        let len = p.tabs.len();
        let tab = p.tabs.remove(ix);
        p.active = active_after_close(ix, ix, len);
        let dest = &mut self.panes[to];
        dest.tabs.push(tab);
        dest.active = dest.tabs.len() - 1;
        self.focused = to;
        // Dropping an emptied source pane shifts later indices down by one.
        if self.panes[from].tabs.is_empty() {
            self.prune_pane(from);
        }
        self.want_focus = FocusTarget::Content;
        self.quitting = false;
        self.schedule_save(cx);
        cx.notify();
    }
    fn move_tab_left(&mut self, _: &MoveTabLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_tab(-1, cx);
    }
    fn move_tab_right(&mut self, _: &MoveTabRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_tab(1, cx);
    }

    /// Quit, asking for each dirty tab in turn (answering closes that tab).
    /// The session is written first, so tabs closed by the prompts stay in it.
    pub fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.quitting {
            self.save_session(cx);
            self.quitting = true;
        }
        let found = self.panes.iter().enumerate().find_map(|(pi, p)| {
            p.tabs.iter().position(|t| t.view.read(cx).is_dirty()).map(|ix| (pi, ix))
        });
        let Some((pi, ix)) = found else {
            cx.quit();
            return;
        };
        self.focused = pi;
        self.panes[pi].active = ix;
        cx.notify();
        let view = self.panes[pi].tabs[ix].view.clone();
        let ws = cx.entity();
        let v2 = view.clone();
        let ws2 = cx.entity();
        view.update(cx, |v, cx| {
            v.request_close_then_or(
                move |window, cx| {
                    ws.update(cx, |ws, cx| {
                        ws.remove_tab(&v2, cx);
                        ws.request_quit(window, cx);
                    })
                },
                // Cancel / Stay / failed save: the quit is off; resume session saves.
                move |_, cx| {
                    ws2.update(cx, |ws, cx| {
                        ws.quitting = false;
                        ws.save_session(cx);
                    })
                },
                window,
                cx,
            )
        });
    }

    /// Window-close hook: true to close now.
    pub fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.all_views().iter().any(|v| v.read(cx).is_dirty()) {
            self.request_quit(window, cx);
            false
        } else {
            self.save_session(cx);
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
        let ix = cycle_tab(self.pane().active, self.pane().tabs.len(), 1);
        self.activate(ix, cx);
    }
    fn prev_tab(&mut self, _: &PrevTab, _: &mut Window, cx: &mut Context<Self>) {
        let ix = cycle_tab(self.pane().active, self.pane().tabs.len(), -1);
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
        if self.pane().tabs.is_empty() {
            return;
        }
        let sw = Switcher { mode: SwitchMode::Line, query: String::new(), selected: 0, results: Vec::new(), labels: Vec::new() };
        self.switcher = Some(sw);
        self.search_open = false;
        window.focus(&self.switcher_focus);
        cx.notify();
    }

    fn goto_symbol(&mut self, _: &GotoSymbol, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.active_view() else { return };
        let items = view.read(cx).outline_items(cx);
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
        // Unsaved buffers are searched by their text, not the disk's.
        let mut dirty = std::collections::HashMap::new();
        for p in &self.panes {
            for t in &p.tabs {
                let v = t.view.read(cx);
                if v.is_dirty() {
                    dirty.insert(t.path.clone(), v.buffer_text());
                }
            }
        }
        self.search.update(cx, |s, _| {
            s.set_root(root);
            s.set_dirty(dirty);
        });
        self.search_open = true;
        window.focus(&self.search.read(cx).focus);
        cx.notify();
    }

    fn close_search(&mut self, cx: &mut Context<Self>) {
        self.search_open = false;
        self.search.update(cx, |s, _| s.reset());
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
            sw.results = match &sw.mode {
                SwitchMode::Files => rank(&sw.query, &self.files, MAX_RESULTS),
                SwitchMode::Symbol(_) => rank_symbols(&sw.query, &sw.labels, MAX_RESULTS),
                SwitchMode::Bookmarks(entries) => bookmarks::filter(&sw.query, entries, MAX_RESULTS),
                SwitchMode::Line => Vec::new(),
                SwitchMode::Locations(..) => rank_symbols(&sw.query, &sw.labels, MAX_RESULTS),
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
    fn switcher_confirm(&mut self, _: &SwitcherConfirm, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sw) = self.switcher.as_ref() else { return };
        let pick = sw.results.get(sw.selected).copied();
        if let SwitchMode::Bookmarks(_) = sw.mode {
            self.bookmark_pick(BmOp::Checkout, window, cx);
            return;
        }
        let target = match &sw.mode {
            SwitchMode::Files => pick.map(|i| Target::File(self.files[i].clone())),
            SwitchMode::Symbol(offsets) => pick.map(|i| Target::Offset(offsets[i])),
            SwitchMode::Line => parse_line_col(&sw.query).map(|(l, c)| Target::Line(l, c)),
            SwitchMode::Bookmarks(_) => None,
            SwitchMode::Locations(locs, enc) => pick.map(|i| Target::Location(locs[i].clone(), *enc)),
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
            Some(Target::Location(loc, enc)) => self.jump_to_location(&loc, enc, cx),
            None => {}
        }
    }

    // ---- bookmarks and merge ----

    fn set_note(&mut self, note: String, cx: &mut Context<Self>) {
        self.note = Some(note);
        self.note_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(12)).await;
            let _ = this.update(cx, |ws, cx| {
                ws.note = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn bookmark_switcher(&mut self, _: &BookmarkSwitcher, window: &mut Window, cx: &mut Context<Self>) {
        self.open_bookmarks(window, cx);
    }

    /// Open the switcher in bookmark mode; the list loads on the background executor.
    fn open_bookmarks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        self.note = None;
        self.switcher = Some(Switcher {
            mode: SwitchMode::Bookmarks(Vec::new()),
            query: String::new(),
            selected: 0,
            results: Vec::new(),
            labels: Vec::new(),
        });
        self.search_open = false;
        window.focus(&self.switcher_focus);
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { bookmarks::list(&root) }).await;
            let _ = this.update(cx, |ws, cx| match res {
                Ok(entries) => {
                    if let Some(sw) = ws.switcher.as_mut() {
                        if matches!(sw.mode, SwitchMode::Bookmarks(_)) {
                            sw.labels = entries.iter().map(|e| e.label()).collect();
                            sw.mode = SwitchMode::Bookmarks(entries);
                            ws.requery();
                        }
                    }
                    cx.notify();
                }
                Err(e) => {
                    ws.switcher = None;
                    ws.set_note(e.message().to_string(), cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn switcher_merge(&mut self, _: &SwitcherMerge, window: &mut Window, cx: &mut Context<Self>) {
        self.bookmark_pick(BmOp::Merge, window, cx);
    }

    /// The highlighted bookmark's name, in bookmark mode.
    fn picked_bookmark(&self) -> Option<String> {
        let sw = self.switcher.as_ref()?;
        let SwitchMode::Bookmarks(entries) = &sw.mode else { return None };
        sw.results.get(sw.selected).map(|&i| entries[i].name.clone())
    }

    fn bookmark_pick(&mut self, op: BmOp, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.picked_bookmark() else { return };
        self.close_switcher(cx);
        self.run_op(op, name, window, cx);
    }

    /// Alt-enter: create the typed name as a bookmark at HEAD.
    fn switcher_create(&mut self, _: &SwitcherCreate, _: &mut Window, cx: &mut Context<Self>) {
        let Some(sw) = self.switcher.as_ref() else { return };
        let SwitchMode::Bookmarks(entries) = &sw.mode else { return };
        if !bookmarks::can_create(&sw.query, entries) {
            return;
        }
        let name = sw.query.trim().to_string();
        let Some(root) = self.root.clone() else { return };
        self.close_switcher(cx);
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { bookmarks::create_at_head(&root, &name) }).await;
            let _ = this.update(cx, |ws, cx| {
                match res {
                    Ok(note) => ws.set_note(note, cx),
                    Err(e) => ws.set_note(e.message().to_string(), cx),
                }
                ws.refresh_repo(cx);
            });
        })
        .detach();
    }

    fn first_dirty(&self, cx: &App) -> Option<Entity<EditorView>> {
        self.all_views().into_iter().find(|v| {
            let v = v.read(cx);
            v.is_dirty() && !v.is_read_only()
        })
    }

    /// Check out or merge bookmark `name`. Never saves anything: tabs with
    /// unsaved edits block the operation (a save would make the working copy
    /// differ from HEAD, which the repo refuses anyway); then the repo
    /// operation runs on the background executor and `finish_op` follows.
    fn run_op(&mut self, op: BmOp, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        if self.busy {
            return;
        }
        self.note = None;
        if self.first_dirty(cx).is_some() {
            self.show_dirty_prompt(window, cx);
            return;
        }
        self.busy = true;
        cx.spawn_in(window, async move |this, cx| {
            let n = name.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    match op {
                        BmOp::Checkout => bookmarks::checkout(&root, &n),
                        BmOp::Merge => bookmarks::merge_into_head(&root, &n),
                    }
                })
                .await;
            let _ = this.update_in(cx, |ws, window, cx| {
                ws.busy = false;
                ws.finish_op(res, window, cx);
            });
        })
        .detach();
    }

    /// "Save and commit (or discard) your changes ..." with a shortcut to the Changes panel.
    fn show_dirty_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_note(bookmarks::DIRTY_MESSAGE.to_string(), cx);
        let rx = window.prompt(
            gpui::PromptLevel::Warning,
            bookmarks::DIRTY_MESSAGE,
            Some("Commit or discard the changes in the Changes panel (right), then try again."),
            &["Open Changes panel", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if rx.await.ok() == Some(0) {
                let _ = this.update_in(cx, |ws, window, cx| {
                    ws.changes.read(cx).focus_commit(window);
                });
            }
        })
        .detach();
    }

    fn finish_op(&mut self, res: Result<OpReport, OpError>, window: &mut Window, cx: &mut Context<Self>) {
        match res {
            Ok(report) => {
                if report.changed {
                    self.reload_everything(cx);
                }
                self.conflict_files = report.conflicted.clone();
                self.show_conflicts(&report.conflicted, cx);
                self.set_note(report.note, cx);
                self.refresh_repo(cx);
            }
            Err(OpError::Dirty(_)) => self.show_dirty_prompt(window, cx),
            Err(OpError::Other(msg)) => self.set_note(msg, cx),
        }
    }

    /// The working copy changed under us: reload every open file, and
    /// refresh blame / HEAD caches, the Changes panel and the file tree.
    fn reload_everything(&mut self, cx: &mut Context<Self>) {
        for v in self.all_views() {
            let (read_only, dirty) = {
                let v = v.read(cx);
                (v.is_read_only(), v.is_dirty())
            };
            if read_only {
                continue; // revision and diff tabs: handled below / left as they are
            }
            // Unsaved edits are kept; the "changed on disk" bar offers reload / keep mine.
            v.update(cx, |v, cx| if dirty { v.check_external(cx) } else { v.reload_from_disk(cx) });
        }
        self.refresh_diff_tabs(cx);
        self.after_commit(cx);
        self.tree.update(cx, |t, cx| t.refresh(cx));
    }

    /// Open the conflicted files as tabs and focus the first conflict.
    fn show_conflicts(&mut self, files: &[PathBuf], cx: &mut Context<Self>) {
        let Some(first) = files.first() else { return };
        for f in files.iter().skip(1) {
            self.open_path(f, cx);
        }
        self.open_conflict_at(first, None, cx);
    }

    /// Show `path` in a tab (an existing one in any pane, else a new one in
    /// the focused pane) and put the cursor at `offset`, or at its first conflict.
    fn open_conflict_at(&mut self, path: &Path, offset: Option<usize>, cx: &mut Context<Self>) {
        let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let found = self.panes.iter().enumerate().find_map(|(pi, p)| {
            p.tabs.iter().position(|t| t.path == key && !t.view_is_revision()).map(|ix| (pi, ix))
        });
        match found {
            Some((pi, ix)) => {
                self.focus_pane(pi, cx);
                self.activate(ix, cx);
            }
            None => self.open_path(path, cx),
        }
        self.with_active(cx, |v, cx| {
            let off = offset.or_else(|| v.conflict_offsets(cx).first().copied());
            if let Some(off) = off {
                v.goto_offset(off, cx);
            }
        });
    }

    /// Conflicted files in walk order: open tabs (pane, tab order) holding
    /// conflict blocks, then the last merge's other conflicted files that
    /// still carry markers.
    fn conflict_walk(&self, cx: &App) -> Vec<ConflictFile> {
        let mut out: Vec<ConflictFile> = Vec::new();
        for t in self.panes.iter().flat_map(|p| p.tabs.iter()) {
            if t.view_is_revision() || out.iter().any(|f| f.path == t.path) {
                continue;
            }
            let offs = t.view.read(cx).conflict_offsets(cx);
            if !offs.is_empty() {
                out.push(ConflictFile { path: t.path.clone(), offsets: Some(offs) });
            }
        }
        let open: Vec<PathBuf> = self.panes.iter().flat_map(|p| p.tabs.iter().map(|t| t.path.clone())).collect();
        for f in &self.conflict_files {
            let key = f.canonicalize().unwrap_or_else(|_| f.clone());
            if open.contains(&key) || out.iter().any(|o| o.path == key) {
                continue;
            }
            let marked = std::fs::read_to_string(&key)
                .map(|t| !crate::conflicts::conflict_blocks(&t).is_empty())
                .unwrap_or(false);
            if marked {
                out.push(ConflictFile { path: key, offsets: None });
            }
        }
        out
    }

    fn step_conflict(&mut self, forward: bool, cx: &mut Context<Self>) {
        let files = self.conflict_walk(cx);
        let from = self.pane().tabs.get(self.pane().active).and_then(|t| {
            let i = files.iter().position(|f| f.path == t.path)?;
            Some((i, t.view.read(cx).cursor()))
        });
        match bookmarks::next_stop(&files, from, forward) {
            Some((i, off)) => {
                let path = files[i].path.clone();
                let at = files[i].offsets.is_some().then_some(off);
                self.open_conflict_at(&path, at, cx);
            }
            None => self.set_note("No conflicts".to_string(), cx),
        }
    }

    fn next_conflict(&mut self, _: &NextConflict, _: &mut Window, cx: &mut Context<Self>) {
        self.step_conflict(true, cx);
    }

    fn prev_conflict(&mut self, _: &PrevConflict, _: &mut Window, cx: &mut Context<Self>) {
        self.step_conflict(false, cx);
    }

    fn with_active(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut EditorView, &mut Context<EditorView>)) {
        if let Some(v) = self.active_view().cloned() {
            v.update(cx, f);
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
            SwitchMode::Bookmarks(_) => "Bookmarks: filter, or type a new name...".to_string(),
            SwitchMode::Locations(..) => "Definitions...".to_string(),
        };
        let footer = match &sw.mode {
            SwitchMode::Bookmarks(entries) => {
                let create = if bookmarks::can_create(&sw.query, entries) {
                    format!("alt-enter create '{}'", sw.query.trim())
                } else {
                    "alt-enter create (type a new name)".to_string()
                };
                Some(format!("enter check out \u{b7} cmd-enter merge into HEAD \u{b7} {create}"))
            }
            _ => None,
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
                    .children(rows)
                    .children(footer.map(|f| {
                        div()
                            .px_3()
                            .py_1()
                            .border_t_1()
                            .border_color(rgb(theme::p().border))
                            .text_size(px(11.))
                            .text_color(rgb(theme::p().dim))
                            .child(SharedString::from(f))
                    })),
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
        let unsaved = self.all_views().iter().filter(|v| v.read(cx).is_dirty()).count();
        self.changes.update(cx, |c, cx| c.set_unsaved(unsaved, cx));
        if matches!(self.want_focus, FocusTarget::Content) && self.switcher.is_none() && !self.search_open {
            self.want_focus = FocusTarget::None;
            match self.active_view() {
                Some(v) => window.focus(&v.focus_handle(cx)),
                None => window.focus(&self.focus),
            }
        }
        if std::mem::take(&mut self.focus_switcher) && self.switcher.is_some() {
            window.focus(&self.switcher_focus);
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
        let line_count = self.active_view().map_or(0, |v| v.read(cx).line_count());
        let title = match self.active_view() {
            Some(v) => {
                let v = v.read(cx);
                format!("{}{} \u{2014} nimt", if v.is_dirty() { "\u{2022} " } else { "" }, v.name())
            }
            None => "nimt".to_string(),
        };
        window.set_window_title(&title);

        let multi = self.panes.len() > 1;
        let panes: Vec<_> = self
            .panes
            .iter()
            .enumerate()
            .map(|(pi, pane)| {
                let focused = pi == self.focused;
                let tab_bar = (!pane.tabs.is_empty()).then(|| {
                    let tabs = pane.tabs.iter().enumerate().map(|(ix, t)| {
                        let v = t.view.read(cx);
                        let label = format!("{}{}", if v.is_dirty() { "\u{2022} " } else { "" }, v.name());
                        div()
                            .px_3()
                            .flex()
                            .items_center()
                            .h_full()
                            .border_r_1()
                            .border_color(rgb(theme::p().line))
                            .text_color(if ix == pane.active { rgb(theme::p().fg) } else { rgb(theme::p().dim) })
                            .when(ix == pane.active, |d| d.bg(rgb(theme::p().bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |ws, _, _, cx| {
                                    ws.focus_pane(pi, cx);
                                    ws.activate(ix, cx);
                                }),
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
                        .border_color(rgb(if multi && focused { theme::p().accent } else { theme::p().line }))
                        .text_size(px(12.))
                        .children(tabs)
                });
                let content = match pane.tabs.get(pane.active) {
                    Some(t) => div().flex_1().min_h_0().w_full().child(t.view.clone()),
                    None => div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(theme::p().dim))
                        .child("cmd-o to open a file \u{b7} cmd-p to switch files"),
                };
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when(pi > 0, |d| d.border_l_1().border_color(rgb(theme::p().border)))
                    // Clicking in a pane focuses it (the view takes key focus itself).
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ws, _, _, cx| {
                            if ws.focused != pi {
                                ws.focused = pi;
                                ws.schedule_save(cx);
                                cx.notify();
                            }
                        }),
                    )
                    .children(tab_bar)
                    .child(content)
            })
            .collect();

        let status_bar = self.active_view().cloned().map(|view| {
            let st = view.read(cx).status(cx);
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
                .children(st.lsp.clone().map(|t| item(t)))
                .children(st.diagnostics.clone().map(|(t, errors)| {
                    div()
                        .flex_none()
                        .text_color(rgb(if errors { theme::p().red } else { theme::p().yellow }))
                        .child(SharedString::from(t))
                }))
                .children(st.note.clone().map(|n| div().text_color(rgb(theme::p().red)).child(SharedString::from(n))))
                                .children(self.repo_info.as_ref().map(|r| {
                    div()
                        .flex_none()
                        .hover(|s| s.text_color(rgb(theme::p().fg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ws, _, window, cx| ws.open_bookmarks(window, cx)),
                        )
                        .child(SharedString::from(r.text()))
                }))
                .children(self.note.clone().map(|n| div().flex_none().text_color(rgb(theme::p().yellow)).child(SharedString::from(n))))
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
            .on_action(cx.listener(Self::split_pane))
            .on_action(cx.listener(Self::focus_pane_1))
            .on_action(cx.listener(Self::focus_pane_2))
            .on_action(cx.listener(Self::focus_pane_3))
            .on_action(cx.listener(Self::move_tab_left))
            .on_action(cx.listener(Self::move_tab_right))
            .on_action(cx.listener(Self::bookmark_switcher))
            .on_action(cx.listener(Self::switcher_merge))
            .on_action(cx.listener(Self::switcher_create))
            .on_action(cx.listener(Self::next_conflict))
            .on_action(cx.listener(Self::prev_conflict))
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
                    .child(div().flex().flex_row().flex_1().min_w_0().h_full().children(panes)),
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
