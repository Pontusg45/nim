use gpui::{
    actions, canvas, div, prelude::*, px, rgb, rgba, uniform_list, App, ClipboardItem,
    Context, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable,
    HighlightStyle, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Render, ScrollStrategy, SharedString, StyledText, Subscription, UTF16Selection,
    UniformListScrollHandle, Window,
};
use crate::blame::{self, BlameCell, BlameData};
use crate::diff_tab::{DiffView, JumpToLine};
use crate::diffview::{DiffData, DiffRequest, OpenLiveAt};
use crate::timetravel::{self, OpenRevision, RestoreRequest, Travel};
use crate::conflicts::{conflict_blocks, resolution};
use nimt_core::incremental::IncrementalParser;
use std::time::Duration;
use crate::select::SelectionStack;
use crate::commands::{delete_anchor, identifier_at, move_anchor, rename_all, rename_target, replace_ranges, CommandEdit, Direction};
use crate::outline::{outline, outline_from};
use crate::panels::{ConflictPanel, HistoryPanel, JumpTo, OutlinePanel, Resolve};
use crate::changes_panel::ChangesPanel;
use crate::find;
use crate::settings;
use crate::theme;
use crate::selections::{self, MultiEdit, Selection, Selections};
use crate::input::{one_line, typed_text};
use crate::reload::{self, FileStamp, Reaction};
use crate::refactor;
use crate::status;
use nimt_core::Language;
use crate::buffer::Buffer;
use crate::editing::{self, PairAction};
use crate::gutter::{gutter_marks_with, GutterMark, HeadDoc, MarkKind};
use std::sync::Arc;
use crate::highlight::{BufferText, HighlightClass, HighlightSpan, Highlighter};
use std::ops::Range;
use std::rc::Rc;
use crate::wrap::{self, WrapMap};
use std::path::PathBuf;

actions!(
    nimt_editor,
    [
        Left, Right, Up, Down, SelectLeft, SelectRight, SelectUp, SelectDown, Home, End,
        Backspace, Delete, Enter, Tab, SelectAll, Copy, Cut, Paste, Undo, Redo, Save, Quit,
        ExpandSelection, ShrinkSelection, MoveNodeUp, MoveNodeDown, DeleteNode, StartRename,
        CancelRename, WordLeft, WordRight, SelectWordLeft, SelectWordRight, LineStart, LineEnd,
        SelectLineStart, SelectLineEnd, DocStart, DocEnd, SelectDocStart, SelectDocEnd, PageUp,
        PageDown, SelectPageUp, SelectPageDown, DeleteWordLeft, DeleteToLineStart, Dedent,
        ToggleComment, Find, FindNext, FindPrev, FindEnter, FindEnterPrev, FindTab, FindBackspace,
        FindClose, FindReplaceAll, FindToggleCase, FindPaste, AddNextOccurrence, SelectAllOccurrences,
        AddCursorAbove, AddCursorBelow, FontBigger, FontSmaller, FontReset,
        ToggleBlame, OlderRevision, NewerRevision, RestoreStatement, InsertStatement, DiffWithHead,
        ExtractFunction, SwapPrev, SwapNext, SelectSiblings, DuplicateStatement,
        GotoDefinition, HoverInfo, TriggerCompletion, ToggleSoftWrap,
    ]
);

#[path = "view_lsp.rs"]
mod lsp_ui;
pub use lsp_ui::OpenLocations;

/// The file was written or reloaded: repo state (bookmark, HEAD, changes)
/// may have moved.
pub struct FileSynced;

/// State of the cmd-f bar.
#[derive(Default)]
struct FindState {
    query: String,
    replace: String,
    case_sensitive: bool,
    /// The replace field has focus.
    in_replace: bool,
    matches: Vec<Range<usize>>,
}

/// What the workspace status bar shows about a tab.
pub struct ViewStatus {
    pub cursor: String,
    pub language: &'static str,
    pub indent: String,
    pub conflicts: usize,
    pub first_conflict: Option<usize>,
    /// A transient message (format failure, bad settings file).
    pub note: Option<String>,
    /// Language server status (`rs: language server`, `ts: language server not found`).
    pub lsp: Option<String>,
    /// Diagnostic counts and whether any are errors.
    pub diagnostics: Option<(String, bool)>,
}

const BAR_W: f32 = 4.;

fn font_size() -> f32 {
    settings::font_size()
}
/// Line height scales with the font (20px at 14px).
pub fn line_height_for(font: f32) -> f32 {
    (font * 20. / 14.).round()
}
fn line_height() -> f32 {
    line_height_for(font_size())
}
/// Line-number column width (56px at 14px).
pub fn num_w_for(font: f32) -> f32 {
    (font * 4.).round()
}
fn num_w() -> f32 {
    num_w_for(font_size())
}
/// Width of the inline blame column (when shown).
fn blame_w() -> f32 {
    (font_size() * 9.).round()
}
const FONT: &str = "Menlo";
const SIDEBAR_W: f32 = 320.;

/// F2 rename in progress: the user retypes one occurrence, Enter renames
/// the rest (file-local, by identifier text).
struct RenameSession {
    /// Buffer text when the rename started (the declaration's id is looked
    /// up in it).
    old_text: String,
    /// The retyped occurrence: `start..end` in the current text.
    start: usize,
    end: usize,
    old_name: String,
    target: Option<(usize, String)>,
}

/// A double/triple-click selection that a drag extends by words or lines.
struct DragUnit {
    origin: Range<usize>,
    line: bool,
}

/// Button labels of the unsaved-changes prompt, in `close_action` order.
pub const CLOSE_ANSWERS: [&str; 3] = ["Save", "Don't Save", "Cancel"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    SaveThenProceed,
    Proceed,
    Stay,
}

/// What the clicked prompt button (index into `CLOSE_ANSWERS`) means.
pub fn close_action(answer: usize) -> CloseAction {
    match answer {
        0 => CloseAction::SaveThenProceed,
        1 => CloseAction::Proceed,
        _ => CloseAction::Stay,
    }
}

fn finish_close(quit: bool, window: &mut Window, cx: &mut App) {
    if quit {
        cx.quit();
    } else {
        window.remove_window();
    }
}

pub struct EditorView {
    focus_handle: FocusHandle,
    scroll: UniformListScrollHandle,
    buffer: Buffer,
    name: String,
    cursor: usize,
    anchor: usize,
    /// The other selections of a multi-cursor session (cursor/anchor above
    /// are the primary). Empty with a single cursor.
    others: Vec<Selection>,
    goal_col: Option<usize>,
    marked_range: Option<Range<usize>>,
    is_selecting: bool,
    drag_unit: Option<DragUnit>,
    highlighter: Option<Highlighter>,
    lang: Option<Language>,
    /// `Some` when the file is inside a repo (inner `None`: not in HEAD).
    head: Option<Option<Arc<HeadDoc>>>,
    /// Highlight spans (absolute offsets) covering `span_range` only.
    spans: Vec<HighlightSpan>,
    span_range: Range<usize>,
    marks: Vec<GutterMark>,
    outline: Entity<OutlinePanel>,
    history: Entity<HistoryPanel>,
    note: Option<String>,
    conflicts: Entity<ConflictPanel>,
    /// Tree kept across edits: highlighting and structural selection.
    syntax: Option<IncrementalParser>,
    /// Bumped on every edit; a debounced anchor update only applies if current.
    generation: u64,
    anchor_task: Option<gpui::Task<()>>,
    /// A save-changes prompt is open (gpui allows one at a time).
    prompting: bool,
    sel_stack: SelectionStack,
    rename: Option<RenameSession>,
    find: Option<FindState>,
    find_focus: FocusHandle,
    /// (mtime, size) of the file when last read or written.
    stamp: Option<FileStamp>,
    /// `Some`: the file changed on disk while the buffer has unsaved edits
    /// (the stamp the user is being asked about).
    external: Option<FileStamp>,
    changes: Option<Entity<ChangesPanel>>,
    blame_on: bool,
    blame: Option<Arc<BlameData>>,
    blame_cells: Vec<Option<BlameCell>>,
    blame_task: Option<gpui::Task<()>>,
    blame_debounce: Option<gpui::Task<()>>,
    blame_sched: blame::BlameSched,
    /// `Some`: a read-only snapshot of the file at an earlier change.
    travel: Option<TravelState>,
    /// `Some`: a read-only structural diff tab (this view only hosts it).
    diff: Option<Entity<DiffView>>,
    lsp: Option<lsp_ui::LspLink>,
    diag_marks: Vec<crate::lsp::diag::Mark>,
    popup: Option<lsp_ui::Popup>,
    completion: Option<lsp_ui::CompletionState>,
    /// Soft-wrap model (used only while `settings::soft_wrap()` and the view
    /// width is known: `wrap_active`).
    wrap: Rc<WrapMap>,
    wrap_key: (u64, usize, usize, usize),
    wrap_active: bool,
    /// Bumped by `recompute` (every text change).
    text_rev: u64,
    adv_px: f32,
    /// Width of the text area, measured at paint.
    view_w: Rc<std::cell::Cell<f32>>,
    /// A session-restored top line to apply once wrapping is measured.
    pending_line: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

/// Where one painted row sits in its buffer line.
#[derive(Clone)]
struct RowGeom {
    line: usize,
    seg: Range<usize>,
    indent: usize,
    last: bool,
}

fn wrap_home(w: &WrapMap, b: &Buffer, h: usize) -> usize {
    let (l, _) = b.line_col(h);
    let ls = b.offset_at(l, 0);
    ls + w.home(l, h - ls)
}

fn wrap_end(w: &WrapMap, b: &Buffer, h: usize) -> usize {
    let (l, _) = b.line_col(h);
    let ls = b.offset_at(l, 0);
    ls + w.end(l, &b.line(l), h - ls)
}

impl gpui::EventEmitter<FileSynced> for EditorView {}
impl gpui::EventEmitter<OpenRevision> for EditorView {}
impl gpui::EventEmitter<RestoreRequest> for EditorView {}
impl gpui::EventEmitter<DiffRequest> for EditorView {}
impl gpui::EventEmitter<OpenLiveAt> for EditorView {}

/// A read-only revision tab: the file at `travel.rev`.
pub struct TravelState {
    travel: Travel,
    /// Lines of the clicked statement (highlighted).
    hl: Option<Range<usize>>,
    note: Option<String>,
}

const NOT_IN_FILE: &str = "not in the current file";

/// The edit typing `ch` makes at one selection of a multi-cursor session.
fn plan_typed(b: &Buffer, sel: Selection, ch: char, single_quote: bool, smart: bool, unit: editing::IndentUnit) -> MultiEdit {
    let plain = || MultiEdit::insert(sel.range(), &ch.to_string());
    if !smart || !sel.is_empty() {
        return plain();
    }
    let c = sel.head;
    let next_b = b.next_boundary(c);
    let prev = b.slice(b.prev_boundary(c)..c).chars().next();
    let next = b.slice(c..next_b).chars().next();
    match editing::pair_action(ch, prev, next, single_quote) {
        // Re-type the char being stepped over: the caret lands after it.
        PairAction::StepOver => MultiEdit::insert(c..next_b, &ch.to_string()),
        PairAction::Insert(closer) => MultiEdit {
            range: c..c,
            text: format!("{ch}{closer}"),
            anchor_rel: ch.len_utf8(),
            cursor_rel: ch.len_utf8(),
        },
        PairAction::None => {
            if ch == '}' {
                let ls = b.line_start(c);
                if let Some(ind) = editing::close_brace_indent(&b.slice(ls..c), unit) {
                    return MultiEdit::insert(ls..c, &format!("{ind}}}"));
                }
            }
            plain()
        }
    }
}

fn class_color(c: HighlightClass) -> u32 {
    let p = theme::p();
    match c {
        HighlightClass::Keyword => p.syn_keyword,
        HighlightClass::String => p.syn_string,
        HighlightClass::Number => p.syn_number,
        HighlightClass::Comment => p.syn_comment,
        HighlightClass::Function => p.syn_function,
        HighlightClass::Type => p.syn_type,
        HighlightClass::Property => p.syn_property,
        HighlightClass::Constant => p.syn_constant,
        HighlightClass::Operator => p.syn_operator,
        HighlightClass::Punctuation => p.syn_punctuation,
        HighlightClass::Variable => p.syn_variable,
    }
}

impl EditorView {
    pub fn new(
        buffer: Buffer,
        file: PathBuf,
        lang: Option<Language>,
        head: Option<Option<String>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let outline = cx.new(|_| OutlinePanel::new(lang));
        let history = cx.new(|_| HistoryPanel::new(&file));
        let conflicts = cx.new(|_| ConflictPanel::new());
        let subs = vec![
            cx.subscribe(&outline, |this: &mut Self, _, ev: &JumpTo, cx| {
                let off = ev.0.min(this.buffer.len());
                this.move_to(off, false, cx);
            }),
            cx.subscribe(&conflicts, |this: &mut Self, _, ev: &JumpTo, cx| {
                let off = ev.0.min(this.buffer.len());
                this.move_to(off, false, cx);
            }),
            cx.subscribe(&conflicts, |this: &mut Self, _, ev: &Resolve, cx| this.resolve_conflict(ev, cx)),
            cx.subscribe(&history, |_, _, ev: &OpenRevision, cx| {
                cx.emit(OpenRevision { change: ev.change, anchor: ev.anchor })
            }),
        ];
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| file.display().to_string());
        let mut v = EditorView {
            focus_handle: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            buffer,
            name,
            cursor: 0,
            anchor: 0,
            others: Vec::new(),
            goal_col: None,
            marked_range: None,
            is_selecting: false,
            drag_unit: None,
            highlighter: lang.map(Highlighter::new),
            lang,
            head: head.map(|h| h.map(|t| Arc::new(HeadDoc::new(t)))),
            spans: Vec::new(),
            span_range: 0..0,
            marks: Vec::new(),
            outline,
            history,
            note: None,
            conflicts,
            syntax: lang.map(IncrementalParser::new),
            generation: 0,
            wrap: Default::default(),
            wrap_key: (u64::MAX, 0, 0, 0),
            wrap_active: false,
            text_rev: 0,
            adv_px: 0.,
            view_w: Default::default(),
            pending_line: None,
            anchor_task: None,
            prompting: false,
            sel_stack: SelectionStack::default(),
            rename: None,
            find: None,
            find_focus: cx.focus_handle(),
            stamp: FileStamp::of(&file),
            external: None,
            changes: None,
            blame_on: false,
            blame: None,
            blame_cells: Vec::new(),
            blame_task: None,
            blame_debounce: None,
            blame_sched: blame::BlameSched::default(),
            travel: None,
            diff: None,
            lsp: None,
            diag_marks: Vec::new(),
            popup: None,
            completion: None,
            _subscriptions: subs,
        };
        v.buffer.set_tab_size(settings::current().tab_size);
        v.recompute();
        v.marks = v.compute_marks(&v.buffer.text());
        v.text_changed(cx);
        v
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    // ---- diff tab ----

    /// A read-only structural diff tab; `path` is its (virtual) tab path.
    pub fn new_diff(data: DiffData, path: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut v = EditorView::new(Buffer::from_text("").read_only(), path, None, None, cx);
        v.history.update(cx, |p, _| p.disable("diff view"));
        v.name = data.title.clone();
        let live = data.live.clone();
        let dv = cx.new(|_| DiffView::new(data));
        let sub = cx.subscribe(&dv, move |_, dv, ev: &JumpToLine, cx| {
            let d = dv.read(cx).data();
            let node = d.new_nodes.get(ev.0).copied().flatten();
            cx.emit(OpenLiveAt { live: live.clone(), line: ev.0 + 1, node, at: d.to })
        });
        v._subscriptions.push(sub);
        v.diff = Some(dv);
        v
    }

    pub fn is_diff(&self) -> bool {
        self.diff.is_some()
    }

    /// cmd-alt-d: the working copy against HEAD.
    fn diff_with_head(&mut self, _: &DiffWithHead, _: &mut Window, cx: &mut Context<Self>) {
        if self.travel.is_some() || self.diff.is_some() {
            return;
        }
        if let Some(live) = self.buffer.path().map(|p| p.to_path_buf()) {
            cx.emit(DiffRequest { live, from: None, to: None });
        }
    }

    /// Travel tab: this revision against the one before it.
    fn diff_with_previous(&mut self, cx: &mut Context<Self>) {
        if let Some(st) = &self.travel {
            cx.emit(DiffRequest { live: st.travel.live.clone(), from: None, to: Some(st.travel.rev.change) });
        }
    }

    // ---- time travel ----

    /// A read-only tab showing the file as of `t.rev` (the live file is
    /// `t.live`).
    pub fn new_revision(t: Travel, cx: &mut Context<Self>) -> Self {
        let lang = Language::detect(std::path::Path::new(&t.rel));
        let short = t.rev.change.short();
        let file = PathBuf::from(format!("{}@{}", t.live.display(), &short[..8]));
        let mut v = EditorView::new(Buffer::from_text("").read_only(), file, lang, None, cx);
        v.history.update(cx, |p, _| p.disable("read-only snapshot"));
        let note = t.note.clone();
        v.travel = Some(TravelState { travel: t, hl: None, note });
        v.show_revision(cx);
        v
    }

    pub fn is_read_only(&self) -> bool {
        self.buffer.is_read_only()
    }

    /// Install the text of the current revision and jump to its statement.
    fn show_revision(&mut self, cx: &mut Context<Self>) {
        let Some(st) = &mut self.travel else { return };
        let rev = &st.travel.rev;
        let live_name = st.travel.live.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.name = format!("{live_name} @ {}", &rev.change.short()[..8]);
        self.buffer = Buffer::from_text(&rev.text).read_only();
        self.buffer.set_tab_size(settings::current().tab_size);
        let span = rev.span;
        st.hl = span.map(|(s, e)| {
            let first = self.buffer.line_col(s).0;
            let last = self.buffer.line_col(e.saturating_sub(1).max(s)).0;
            first..last + 1
        });
        self.syntax = self.lang.map(IncrementalParser::new);
        self.sel_stack = SelectionStack::default();
        self.others.clear();
        self.recompute();
        self.text_changed(cx);
        self.goto_offset(span.map_or(0, |s| s.0), cx);
    }

    /// Step to an older (`delta` > 0) or newer change of the statement.
    fn step_revision(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(st) = &mut self.travel else { return };
        st.note = None;
        match st.travel.step(delta) {
            Ok(true) => self.show_revision(cx),
            Ok(false) => st.note = Some(if delta > 0 { "oldest change".into() } else { "newest change".into() }),
            Err(e) => st.note = Some(e),
        }
        cx.notify();
    }

    fn older_revision(&mut self, _: &OlderRevision, _: &mut Window, cx: &mut Context<Self>) {
        self.step_revision(1, cx);
    }

    fn newer_revision(&mut self, _: &NewerRevision, _: &mut Window, cx: &mut Context<Self>) {
        self.step_revision(-1, cx);
    }

    fn request_restore(&mut self, insert: bool, cx: &mut Context<Self>) {
        let Some(st) = &mut self.travel else { return };
        let (Some(id), Some((s, e))) = (st.travel.anchor, st.travel.rev.span) else {
            st.note = Some("no statement at this change".into());
            cx.notify();
            return;
        };
        let text = st.travel.rev.text.get(s..e).unwrap_or_default().to_string();
        let req = RestoreRequest { live: st.travel.live.clone(), id, text, old_offset: s, insert };
        cx.emit(req);
    }

    fn restore_action(&mut self, _: &RestoreStatement, _: &mut Window, cx: &mut Context<Self>) {
        self.request_restore(false, cx);
    }

    fn insert_action(&mut self, _: &InsertStatement, _: &mut Window, cx: &mut Context<Self>) {
        self.request_restore(true, cx);
    }

    /// Message shown in a revision tab's banner.
    pub fn set_travel_note(&mut self, note: Option<String>, cx: &mut Context<Self>) {
        if let Some(st) = &mut self.travel {
            st.note = note;
            cx.notify();
        }
    }

    /// Put a statement's old text into this (live) buffer: replace the
    /// anchor with the same id (one undo step), or with `req.insert` insert
    /// at the original position when it no longer exists.
    pub fn restore_statement(&mut self, req: &RestoreRequest, cx: &mut Context<Self>) -> Result<String, String> {
        if self.buffer.is_read_only() {
            return Err("read-only tab".into());
        }
        let text = self.buffer.text();
        self.history.update(cx, |p, cx| p.set_text(&text, cx));
        let found = self
            .history
            .read(cx)
            .working()
            .and_then(|(fa, _)| timetravel::restore_edit(fa, &text, req.id, &req.text));
        let (range, new, what) = match found {
            Some((r, t)) => (r, t, "restored statement"),
            None if req.insert => {
                let (r, t) = timetravel::insert_edit(&text, req.old_offset, &req.text);
                (r, t, "inserted statement")
            }
            None => return Err(NOT_IN_FILE.into()),
        };
        if text.get(range.clone()) == Some(new.as_str()) {
            return Ok("statement already matches".into());
        }
        self.buffer.break_undo_group();
        let start = range.start;
        self.edit(range, &new, cx);
        self.buffer.break_undo_group();
        self.anchor = start;
        self.cursor_moved(cx);
        Ok(what.into())
    }

    // ---- inline blame ----

    fn text_left(&self) -> f32 {
        BAR_W + num_w() + if self.blame_on { blame_w() } else { 0. }
    }

    fn toggle_blame(&mut self, _: &ToggleBlame, _: &mut Window, cx: &mut Context<Self>) {
        if self.travel.is_some() {
            return;
        }
        self.blame_on = !self.blame_on;
        if self.blame_on {
            self.request_blame(cx);
        } else {
            self.blame_cells.clear();
            self.blame_task = None;
            self.blame_debounce = None;
            self.blame_sched = blame::BlameSched::default();
        }
        cx.notify();
    }

    /// Ask for fresh blame: debounced (300 ms after the last request), and
    /// the compute itself is a no-op when HEAD and file are unchanged.
    fn request_blame(&mut self, cx: &mut Context<Self>) {
        const DEBOUNCE: Duration = Duration::from_millis(300);
        if !self.blame_on || self.travel.is_some() {
            return;
        }
        self.blame_debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let _ = this.update(cx, |v, cx| v.start_blame(cx));
        }));
        if self.blame.is_none() {
            // First data: don't make the user wait for the debounce.
            self.start_blame(cx);
        }
    }

    /// Start a blame compute unless one is already running (then it is
    /// marked stale and reruns when it finishes).
    fn start_blame(&mut self, cx: &mut Context<Self>) {
        if !self.blame_on || self.travel.is_some() || !self.blame_sched.request() {
            return;
        }
        self.run_blame(cx);
    }

    /// The compute proper; the caller has already marked it in flight.
    fn run_blame(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.buffer.path().map(|p| p.to_path_buf()) else {
            self.blame_sched.finish(false);
            return;
        };
        let have = self.blame.as_ref().map(|b| b.head);
        self.blame_task = Some(cx.spawn(async move |this, cx| {
            let (res, before, after) = cx
                .background_executor()
                .spawn(async move {
                    let before = blame::head_of(&path);
                    let res = blame::compute(&path, have);
                    (res, before, blame::head_of(&path))
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                match res {
                    Ok(Some(d)) => {
                        v.blame = Some(Arc::new(d));
                        v.blame_sched.reset_log();
                    }
                    Ok(None) if before != have => v.blame = None,
                    Ok(None) => {}
                    Err(e) => {
                        if v.blame_sched.should_log(before) {
                            eprintln!("nimt-editor: blame failed: {e}");
                        }
                        v.blame = None;
                    }
                }
                v.rebuild_blame(cx);
                // HEAD moved while computing (or more requests came in): go again.
                if v.blame_sched.finish(before != after) {
                    v.run_blame(cx);
                }
            });
        }));
    }

    /// Recompute the per-line cells from the blame data and the working
    /// anchors, using the text those anchors were computed for.
    fn rebuild_blame(&mut self, cx: &mut Context<Self>) {
        self.blame_cells = match (self.blame_on, &self.blame) {
            (true, Some(data)) => {
                let h = self.history.read(cx);
                match (h.working(), h.working_text()) {
                    (Some((fa, committed)), Some(text)) => blame::line_cells(data, fa, committed, &text, blame::now_secs()),
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        };
        cx.notify();
    }

    fn blame_click(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(Some(cell)) = self.blame_cells.get(ix) else { return };
        if let Some(change) = cell.change {
            cx.emit(OpenRevision { change, anchor: cell.anchor });
        }
    }

    pub fn outline_panel(&self) -> &Entity<OutlinePanel> {
        &self.outline
    }

    pub fn history_panel(&self) -> &Entity<HistoryPanel> {
        &self.history
    }

    pub fn conflict_panel(&self) -> &Entity<ConflictPanel> {
        &self.conflicts
    }

    /// Replace a conflict block with the chosen side (one undoable edit).
    fn resolve_conflict(&mut self, ev: &Resolve, cx: &mut Context<Self>) {
        let text = self.buffer.text();
        let blocks = conflict_blocks(&text);
        let Some(b) = blocks.get(ev.index) else { return };
        let r = resolution(b, &text, ev.choice);
        if std::env::var_os("NIMT_EDITOR_TRACE").is_some() {
            eprintln!("conflicts: resolve block {} ({:?}) at line {}", ev.index, ev.choice, b.line + 1);
        }
        self.edit(b.range.clone(), &r, cx);
    }

    /// Push the buffer text to the side panels.
    fn text_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.buffer.text();
        let cursor = self.cursor;
        self.outline.update(cx, |p, cx| p.set_text(&text, cx));
        self.conflicts.update(cx, |p, cx| p.set_text(&text, cx));
        self.history.update(cx, |p, cx| {
            p.set_text(&text, cx);
            p.set_cursor(cursor, cx);
        });
    }

    fn cursor_moved(&mut self, cx: &mut Context<Self>) {
        let cursor = self.cursor;
        self.history.update(cx, |p, cx| p.set_cursor(cursor, cx));
    }

    /// Reparse incrementally after a text change (every keystroke). Spans are
    /// dropped and recomputed lazily for the visible lines by `ensure_spans`.
    fn recompute(&mut self) {
        self.text_rev += 1;
        self.spans.clear();
        self.span_range = 0..0;
        let (Some(_), Some(syntax)) = (self.highlighter.as_ref(), self.syntax.as_mut()) else {
            return;
        };
        let buffer = &self.buffer;
        if syntax.reparse_with(|byte| buffer.chunk_from(byte)).is_none() {
            syntax.reset();
        }
    }

    /// Make sure `spans` cover the given lines, highlighting those lines plus
    /// a margin when they are not already covered.
    fn ensure_spans(&mut self, lines: Range<usize>) {
        const MARGIN: usize = 60;
        let count = self.buffer.line_count();
        let line_off = |b: &Buffer, l: usize| if l >= count { b.len() } else { b.offset_at(l, 0) };
        let need = line_off(&self.buffer, lines.start)..line_off(&self.buffer, lines.end);
        if self.span_range.start <= need.start && need.end <= self.span_range.end {
            return;
        }
        let (Some(h), Some(tree)) = (self.highlighter.as_ref(), self.syntax.as_ref().and_then(|s| s.tree())) else {
            return;
        };
        let range = line_off(&self.buffer, lines.start.saturating_sub(MARGIN))
            ..line_off(&self.buffer, lines.end + MARGIN);
        self.spans = h.highlight_range_with(tree, self.buffer.len(), BufferText(&self.buffer), range.clone());
        self.span_range = range;
    }

    fn compute_marks(&self, text: &str) -> Vec<GutterMark> {
        match (&self.head, self.lang) {
            (Some(head), Some(lang)) => {
                gutter_marks_with(head.as_deref(), text, nimt_core::parser::parse(text, lang).ok().as_ref(), lang)
            }
            _ => Vec::new(),
        }
    }

    /// Gutter and side panels need a full parse and match: run them once
    /// typing pauses, the gutter diff on a background thread.
    fn schedule_anchors(&mut self, cx: &mut Context<Self>) {
        const DEBOUNCE: Duration = Duration::from_millis(150);
        self.generation += 1;
        let generation = self.generation;
        let head = self.head.clone();
        let lang = self.lang;
        let outline_lang = self.outline.read(cx).lang();
        self.anchor_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let Ok(prep) = this.update(cx, |v, cx| {
                (v.generation == generation).then(|| {
                    let job = v.history.update(cx, |p, cx| p.job(cx));
                    (v.buffer.text(), job)
                })
            }) else {
                return;
            };
            let Some((text, job)) = prep else { return };
            let (marks, items, anchors) = cx
                .background_executor()
                .spawn(async move {
                    // One parse of the text feeds all three results.
                    let parsed = lang.and_then(|l| nimt_core::parser::parse(&text, l).ok());
                    let tree = parsed.as_ref().map(nimt_core::anchor::anchor_tree);
                    let marks = match (head, lang) {
                        (Some(head), Some(lang)) => gutter_marks_with(head.as_deref(), &text, parsed.as_ref(), lang),
                        _ => Vec::new(),
                    };
                    let items = match (outline_lang, lang, &tree) {
                        (Some(ol), Some(l), Some(t)) if ol == l => outline_from(t, l),
                        (Some(ol), _, _) => outline(&text, ol),
                        _ => Vec::new(),
                    };
                    let anchors = job.map(|j| match (&parsed, tree) {
                        (Some(ast), Some(t)) => j.run_parsed(&text, ast, t),
                        _ => j.run(&text),
                    });
                    (marks, items, anchors)
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                if v.generation != generation {
                    return;
                }
                v.marks = marks;
                let text = v.buffer.text();
                let cursor = v.cursor;
                v.outline.update(cx, |p, cx| p.set_items(items, cx));
                v.conflicts.update(cx, |p, cx| p.set_text(&text, cx));
                v.history.update(cx, |p, cx| {
                    if let Some(a) = anchors {
                        p.set_result(a, std::sync::Arc::from(text.as_str()), cx);
                    }
                    p.set_cursor(cursor, cx);
                });
                v.rebuild_blame(cx);
                cx.notify();
            });
        }));
    }

    fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    /// Every selection, sorted and merged, with the primary marked.
    fn sels(&self) -> Selections {
        let mut v = self.others.clone();
        v.push(Selection::new(self.anchor, self.cursor));
        let p = v.len() - 1;
        Selections::from_parts(v, p)
    }

    fn set_sels(&mut self, s: Selections) {
        let p = s.primary();
        self.anchor = p.anchor.min(self.buffer.len());
        self.cursor = p.head.min(self.buffer.len());
        let pi = s.primary_index();
        self.others = s.all().iter().enumerate().filter(|(i, _)| *i != pi).map(|(_, x)| *x).collect();
    }

    fn is_multi(&self) -> bool {
        !self.others.is_empty()
    }

    /// Merge selections that ran into each other (after a drag).
    fn normalize_sels(&mut self) {
        if self.is_multi() {
            let s = self.sels();
            self.set_sels(s);
        }
    }

    /// Replace every selection by `f(buffer, selection, primary)`; movement
    /// only (no text change).
    fn map_sels(
        &mut self,
        keep_goal: bool,
        extend: bool,
        mut f: impl FnMut(&Buffer, Selection, bool) -> usize,
        cx: &mut Context<Self>,
    ) {
        let cur = self.sels();
        let pi = cur.primary_index();
        let buf = &self.buffer;
        let next = cur.map_each(|i, s| {
            let head = f(buf, s, i == pi);
            if extend { Selection::new(s.anchor, head) } else { Selection::caret(head) }
        });
        self.buffer.break_undo_group();
        self.set_sels(next);
        if !keep_goal {
            self.goal_col = None;
        }
        if !extend {
            self.marked_range = None;
        }
        self.reveal();
        self.cursor_moved(cx);
        cx.notify();
    }

    /// Selections after a command that changes them (not the text).
    fn put_sels(&mut self, s: Selections, cx: &mut Context<Self>) {
        self.buffer.break_undo_group();
        self.set_sels(s);
        self.goal_col = None;
        self.marked_range = None;
        self.reveal();
        self.cursor_moved(cx);
        cx.notify();
    }

    fn reveal(&mut self) {
        self.sync_wrap();
        let (row, _) = self.visual_pos(self.cursor);
        self.scroll.scroll_to_item(row, ScrollStrategy::Top);
    }

    /// Columns that fit the text area (0: unknown, do not wrap).
    fn wrap_cols(&self) -> usize {
        let w = self.view_w.get();
        if self.adv_px <= 0. || w <= 0. {
            return 0;
        }
        ((w - self.text_left() - 8.) / self.adv_px).floor().max(1.) as usize
    }

    /// Bring the wrap model up to date with the buffer and the view width;
    /// sets `wrap_active`. Unchanged lines keep their rows (see `WrapMap`).
    fn sync_wrap(&mut self) {
        let cols = if settings::soft_wrap() { self.wrap_cols() } else { 0 };
        self.wrap_active = cols > 0;
        if cols == 0 {
            return;
        }
        let n = self.buffer.line_count();
        let key = (self.text_rev, self.buffer.len(), n, cols);
        if key != self.wrap_key || self.wrap.line_count() != n || self.wrap.cols() != cols {
            let buf = &self.buffer;
            Rc::make_mut(&mut self.wrap).rebuild((0..n).map(|i| buf.line(i)), cols, 1);
            self.wrap_key = key;
        }
        if let Some(line) = self.pending_line.take() {
            self.scroll.scroll_to_item(self.wrap.first_row(line), ScrollStrategy::Top);
        }
    }

    /// (visual row, column) of `offset`: (line, char column) without wrap.
    fn visual_pos(&self, offset: usize) -> (usize, usize) {
        let off = offset.min(self.buffer.len());
        let (line, col) = self.buffer.line_col(off);
        if !self.wrap_active || line >= self.wrap.line_count() {
            return (line, col);
        }
        let text = self.buffer.line(line);
        let ls = self.buffer.offset_at(line, 0);
        self.wrap.to_visual(line, &text, (off - ls).min(text.len()))
    }

    fn toggle_soft_wrap(&mut self, _: &ToggleSoftWrap, _: &mut Window, cx: &mut Context<Self>) {
        settings::set_soft_wrap(!settings::soft_wrap());
        self.goal_col = None;
        self.reveal();
        cx.notify();
    }

    fn move_to(&mut self, offset: usize, keep_goal: bool, cx: &mut Context<Self>) {
        self.others.clear();
        self.buffer.break_undo_group();
        self.cursor = offset;
        self.anchor = offset;
        if !keep_goal {
            self.goal_col = None;
        }
        self.marked_range = None;
        self.reveal();
        self.cursor_moved(cx);
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, keep_goal: bool, cx: &mut Context<Self>) {
        self.buffer.break_undo_group();
        self.cursor = offset;
        if !keep_goal {
            self.goal_col = None;
        }
        self.reveal();
        self.cursor_moved(cx);
        cx.notify();
    }

    /// Select `r` (anchor at the start, cursor at the end) without
    /// touching the structural-selection history.
    fn set_selection(&mut self, r: Range<usize>, cx: &mut Context<Self>) {
        self.others.clear();
        self.buffer.break_undo_group();
        self.anchor = r.start;
        self.cursor = r.end;
        self.goal_col = None;
        self.reveal();
        self.cursor_moved(cx);
        cx.notify();
    }

    fn expand_selection(&mut self, _: &ExpandSelection, _: &mut Window, cx: &mut Context<Self>) {
        let sel = self.selection();
        let Some(tree) = self.syntax.as_ref().and_then(|s| s.tree()) else { return };
        if let Some(r) = self.sel_stack.expand(tree, sel) {
            self.set_selection(r, cx);
        }
    }

    fn shrink_selection(&mut self, _: &ShrinkSelection, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(r) = self.sel_stack.shrink(self.selection()) {
            self.set_selection(r, cx);
        }
    }

    /// Apply a structural command as one undo step and record its intent.
    fn apply_command(&mut self, cmd: Option<CommandEdit>, cx: &mut Context<Self>) {
        self.apply_command_with(cmd, Vec::new(), cx);
    }

    /// `apply_command`, recording `more` intents besides the edit's own.
    fn apply_command_with(&mut self, cmd: Option<CommandEdit>, more: Vec<(usize, String, nimt_store::Locate)>, cx: &mut Context<Self>) {
        let Some(e) = cmd else { return };
        for (off, kind, locate) in e.intent.clone().into_iter().chain(more) {
            let text = self.buffer.text();
            let recorded = self.history.update(cx, |p, _| p.record_intent(&text, off, &kind, locate));
            if std::env::var_os("NIMT_EDITOR_TRACE").is_some() {
                eprintln!("command: {kind} at {off}, intent recorded: {recorded}");
            }
        }
        self.buffer.break_undo_group();
        self.edit(e.range, &e.text, cx);
        self.buffer.break_undo_group();
        self.cursor = e.cursor.min(self.buffer.len());
        self.anchor = self.cursor;
        self.cursor_moved(cx);
        cx.notify();
    }

    fn move_node_up(&mut self, _: &MoveNodeUp, _: &mut Window, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        let cmd = move_anchor(&self.buffer.text(), lang, self.cursor, Direction::Up);
        self.apply_command(cmd, cx);
    }

    fn move_node_down(&mut self, _: &MoveNodeDown, _: &mut Window, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        let cmd = move_anchor(&self.buffer.text(), lang, self.cursor, Direction::Down);
        self.apply_command(cmd, cx);
    }

    fn start_rename(&mut self, _: &StartRename, _: &mut Window, cx: &mut Context<Self>) {
        self.begin_rename(self.cursor, cx);
    }

    /// Start an F2-style rename session on the identifier at `offset`.
    fn begin_rename(&mut self, offset: usize, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        let text = self.buffer.text();
        let Some(r) = identifier_at(&text, lang, offset) else { return };
        let target = rename_target(&text, lang, offset);
        self.rename =
            Some(RenameSession { old_name: text[r.clone()].to_string(), start: r.start, end: r.end, target, old_text: text });
        self.set_selection(r, cx);
    }

    fn cancel_rename(&mut self, _: &CancelRename, _: &mut Window, cx: &mut Context<Self>) {
        if self.dismiss_popups(cx) {
            return;
        }
        self.rename = None;
        // Escape also drops the extra cursors.
        if self.is_multi() {
            self.others.clear();
            self.anchor = self.cursor;
            cx.notify();
        }
    }

    /// Enter during a rename: rename the other occurrences to what the
    /// edited one now says, and record the intent for the declaration.
    fn finish_rename(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(lang)) = (self.rename.take(), self.lang) else { return };
        let text = self.buffer.text();
        // The occurrence must still be exactly the session's region.
        let Some(r) = identifier_at(&text, lang, s.start).filter(|r| *r == (s.start..s.end)) else { return };
        let new_name = text[r].to_string();
        if new_name == s.old_name {
            return;
        }
        if let Some((off, kind)) = &s.target {
            let locate = nimt_store::Locate::Name(new_name.clone());
            let recorded = self.history.update(cx, |p, _| p.record_intent(&s.old_text, *off, kind, locate));
            if std::env::var_os("NIMT_EDITOR_TRACE").is_some() {
                eprintln!("rename: {} -> {new_name} ({kind} at {off}), intent recorded: {recorded}", s.old_name);
            }
        }
        // Resolve scopes in the text before the retyping (its occurrence still
        // has the old name), then shift the sites into the current text.
        let delta = (s.end - s.start) as isize - s.old_name.len() as isize;
        let sites = (s.old_text.get(s.start..s.start + s.old_name.len()) == Some(s.old_name.as_str()))
            .then(|| crate::scope::rename_sites(&s.old_text, lang, s.start))
            .flatten()
            .map(|v| {
                v.into_iter()
                    .map(|r| if r.start == s.start { s.start..s.end } else if r.start > s.start {
                        (r.start as isize + delta) as usize..(r.end as isize + delta) as usize
                    } else { r })
                    .collect::<Vec<_>>()
            });
        let cmd = match sites {
            Some(hits) => replace_ranges(&text, &hits, &new_name, self.cursor),
            None => rename_all(&text, lang, &s.old_name, &new_name, self.cursor),
        };
        self.apply_command(cmd, cx);
    }

    fn extract_function(&mut self, _: &ExtractFunction, _: &mut Window, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        match refactor::extract_function(&self.buffer.text(), lang, self.selection()) {
            Ok(x) => {
                self.note = None;
                self.apply_command_with(Some(x.edit), x.intents, cx);
                self.begin_rename(x.rename_at, cx);
            }
            Err(m) => {
                self.note = Some(m);
                cx.notify();
            }
        }
    }

    fn swap_with(&mut self, dir: Direction, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        match refactor::swap_siblings(&self.buffer.text(), lang, self.cursor, dir) {
            Ok(e) => {
                self.note = None;
                self.apply_command(Some(e), cx);
            }
            Err(m) => {
                self.note = Some(m);
                cx.notify();
            }
        }
    }

    fn swap_prev(&mut self, _: &SwapPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.swap_with(Direction::Up, cx);
    }

    fn swap_next(&mut self, _: &SwapNext, _: &mut Window, cx: &mut Context<Self>) {
        self.swap_with(Direction::Down, cx);
    }

    fn select_siblings(&mut self, _: &SelectSiblings, _: &mut Window, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        if let Some(r) = refactor::select_siblings(&self.buffer.text(), lang, self.selection()) {
            self.set_selection(r, cx);
        }
    }

    fn duplicate_statement(&mut self, _: &DuplicateStatement, _: &mut Window, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        let cmd = refactor::duplicate_statement(&self.buffer.text(), lang, self.selection(), self.cursor);
        self.apply_command(cmd, cx);
    }

    fn delete_node(&mut self, _: &DeleteNode, _: &mut Window, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        let cmd = delete_anchor(&self.buffer.text(), lang, self.cursor);
        self.apply_command(cmd, cx);
    }

    fn edit(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        if self.buffer.is_read_only() {
            return;
        }
        self.others.clear();
        // A rename session only survives edits inside its occurrence.
        if let Some(r) = &mut self.rename {
            if range.start >= r.start && range.end <= r.end {
                r.end = r.end - range.len() + text.len();
            } else {
                self.rename = None;
            }
        }
        if let Some(syntax) = &mut self.syntax {
            syntax.edit_points(
                range.clone(),
                text,
                self.buffer.point(range.start),
                self.buffer.point(range.end),
            );
        }
        let lsp_edits = [(range.clone(), text)];
        let lsp_events = self.lsp_events(&lsp_edits);
        self.buffer.replace(range.clone(), text);
        self.cursor = range.start + text.len();
        self.anchor = self.cursor;
        self.goal_col = None;
        self.lsp_edited(lsp_events, &lsp_edits, cx);
        self.recompute();
        self.refresh_matches();
        self.reveal();
        self.schedule_anchors(cx);
        self.lsp_typed(text, cx);
        cx.notify();
    }

    fn vertical(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let goal = self.goal_col;
        let mut new_goal = None;
        self.sync_wrap();
        if self.wrap_active {
            // Move by visual rows; the goal is a column within the row.
            let w = self.wrap.clone();
            self.map_sels(
                true,
                extend,
                |b, s, primary| {
                    let (line, _) = b.line_col(s.head);
                    let ls = b.offset_at(line, 0);
                    let (l, byte, g) =
                        w.move_vertical(&|l| b.line(l), line, s.head - ls, delta, if primary { goal } else { None });
                    if primary {
                        new_goal = Some(g);
                    }
                    b.offset_at(l, 0) + byte
                },
                cx,
            );
            self.goal_col = new_goal;
            return;
        }
        self.map_sels(
            true,
            extend,
            |b, s, primary| {
                let (off, g) = b.move_vertical(s.head, delta, if primary { goal } else { None });
                if primary {
                    new_goal = Some(g);
                }
                off
            },
            cx,
        );
        self.goal_col = new_goal;
    }

    /// Move (or extend) every selection's head with `f`.
    fn mv(&mut self, extend: bool, f: impl Fn(&Buffer, usize) -> usize, cx: &mut Context<Self>) {
        self.map_sels(false, extend, |b, s, _| f(b, s.head), cx);
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.map_sels(false, false, |b, s, _| if s.is_empty() { b.prev_boundary(s.head) } else { s.start() }, cx);
    }
    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.map_sels(false, false, |b, s, _| if s.is_empty() { b.next_boundary(s.head) } else { s.end() }, cx);
    }
    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.completion_nav(-1, cx) {
            return;
        }
        self.vertical(-1, false, cx);
    }
    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.completion_nav(1, cx) {
            return;
        }
        self.vertical(1, false, cx);
    }
    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, h| b.prev_boundary(h), cx);
    }
    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, h| b.next_boundary(h), cx);
    }
    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1, true, cx);
    }
    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1, true, cx);
    }
    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.sync_wrap();
        if self.wrap_active {
            let w = self.wrap.clone();
            self.mv(false, |b, h| wrap_home(&w, b, h), cx);
        } else {
            self.mv(false, |b, h| b.line_start(h), cx);
        }
    }
    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.sync_wrap();
        if self.wrap_active {
            let w = self.wrap.clone();
            self.mv(false, |b, h| wrap_end(&w, b, h), cx);
        } else {
            self.mv(false, |b, h| b.line_end(h), cx);
        }
    }
    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(false, |b, h| b.word_left(h), cx);
    }
    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(false, |b, h| b.word_right(h), cx);
    }
    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, h| b.word_left(h), cx);
    }
    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, h| b.word_right(h), cx);
    }
    fn line_start(&mut self, _: &LineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(false, |b, h| b.smart_line_start(h), cx);
    }
    fn line_end(&mut self, _: &LineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(false, |b, h| b.line_end(h), cx);
    }
    fn select_line_start(&mut self, _: &SelectLineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, h| b.smart_line_start(h), cx);
    }
    fn select_line_end(&mut self, _: &SelectLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, h| b.line_end(h), cx);
    }
    fn doc_start(&mut self, _: &DocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(false, |_, _| 0, cx);
    }
    fn doc_end(&mut self, _: &DocEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(false, |b, _| b.len(), cx);
    }
    fn select_doc_start(&mut self, _: &SelectDocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |_, _| 0, cx);
    }
    fn select_doc_end(&mut self, _: &SelectDocEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, _| b.len(), cx);
    }
    /// Lines per page: the viewport height from the last layout.
    fn page_lines(&self) -> isize {
        let size = self.scroll.0.borrow().last_item_size.map(|s| s.item.height / px(line_height()));
        size.map_or(30, |n| (n as isize - 1).max(1))
    }
    fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-self.page_lines(), false, cx);
    }
    fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(self.page_lines(), false, cx);
    }
    fn select_page_up(&mut self, _: &SelectPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-self.page_lines(), true, cx);
    }
    fn select_page_down(&mut self, _: &SelectPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(self.page_lines(), true, cx);
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.others.clear();
        self.anchor = 0;
        self.select_to(self.buffer.len(), false, cx);
    }

    // ---- multi-cursor commands ----

    /// The primary's text, or the word under it (selecting that word first).
    /// None when there is nothing to search for.
    fn needle(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let sels = self.sels();
        let p = sels.primary();
        if !p.is_empty() {
            return Some(self.buffer.slice(p.range()));
        }
        let w = self.buffer.word_at(p.head);
        if w.is_empty() || !self.buffer.slice(w.clone()).chars().any(editing::is_word_char) {
            return None;
        }
        let pi = sels.primary_index();
        let next = sels.map_each(|i, s| if i == pi { Selection::new(w.start, w.end) } else { s });
        self.put_sels(next, cx);
        None
    }

    fn add_next_occurrence(&mut self, _: &AddNextOccurrence, _: &mut Window, cx: &mut Context<Self>) {
        let Some(needle) = self.needle(cx) else { return };
        let matches = find::find_all(&self.buffer.text(), &needle, true);
        let sels = self.sels();
        if let Some(r) = selections::next_occurrence(&matches, &sels) {
            self.put_sels(sels.add(Selection::new(r.start, r.end)), cx);
        }
    }

    fn select_all_occurrences(&mut self, _: &SelectAllOccurrences, _: &mut Window, cx: &mut Context<Self>) {
        let Some(needle) = self.needle(cx) else { return };
        let matches = find::find_all(&self.buffer.text(), &needle, true);
        if let Some(s) = selections::select_occurrences(&matches, &self.selection()) {
            self.put_sels(s, cx);
        }
    }

    fn add_cursor_vertical(&mut self, delta: isize, cx: &mut Context<Self>) {
        let (off, goal) = self.buffer.move_vertical(self.cursor, delta, self.goal_col);
        if self.buffer.line_col(off).0 == self.buffer.line_col(self.cursor).0 {
            return;
        }
        let sels = self.sels().add(Selection::caret(off));
        self.put_sels(sels, cx);
        self.goal_col = Some(goal);
    }
    fn add_cursor_above(&mut self, _: &AddCursorAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.add_cursor_vertical(-1, cx);
    }
    fn add_cursor_below(&mut self, _: &AddCursorBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.add_cursor_vertical(1, cx);
    }

    // ---- multi-selection editing ----

    /// One edit per selection (ascending), plus the primary's index.
    fn plan_each(&self, mut f: impl FnMut(&Buffer, Selection) -> MultiEdit) -> (Vec<MultiEdit>, usize) {
        let s = self.sels();
        (s.all().iter().map(|sel| f(&self.buffer, *sel)).collect(), s.primary_index())
    }

    fn edit_each(&mut self, f: impl FnMut(&Buffer, Selection) -> MultiEdit, cx: &mut Context<Self>) {
        let (edits, primary) = self.plan_each(f);
        self.edit_multi(edits, primary, cx);
    }

    /// `edit_multi` for edits whose order may differ from the selections'
    /// (the primary's range was replaced): sorts them, tracking the primary.
    fn edit_multi_unordered(&mut self, edits: Vec<MultiEdit>, primary: usize, cx: &mut Context<Self>) {
        let mut tagged: Vec<(MultiEdit, bool)> = edits.into_iter().enumerate().map(|(i, e)| (e, i == primary)).collect();
        tagged.sort_by_key(|(e, _)| (e.range.start, e.range.end));
        let pi = tagged.iter().position(|(_, p)| *p).unwrap_or(0);
        self.edit_multi(tagged.into_iter().map(|(e, _)| e).collect(), pi, cx);
    }

    /// Apply one edit per selection as a single undo step and put the
    /// selections where the edits say. With one edit this is exactly `edit`.
    fn edit_multi(&mut self, mut edits: Vec<MultiEdit>, primary: usize, cx: &mut Context<Self>) {
        if self.buffer.is_read_only() {
            return;
        }
        if edits.len() == 1 {
            let e = edits.remove(0);
            if e.range.is_empty() && e.text.is_empty() {
                return;
            }
            self.edit(e.range.clone(), &e.text, cx);
            let len = self.buffer.len();
            self.anchor = (e.range.start + e.anchor_rel).min(len);
            self.cursor = (e.range.start + e.cursor_rel).min(len);
            self.cursor_moved(cx);
            return;
        }
        selections::clamp_overlaps(&mut edits);
        let finals = selections::final_selections(&edits);
        let real: Vec<(Range<usize>, String)> = edits
            .iter()
            .filter(|e| self.buffer.slice(e.range.clone()) != e.text)
            .map(|e| (e.range.clone(), e.text.clone()))
            .collect();
        let next = Selections::from_parts(finals, primary);
        if real.is_empty() {
            self.put_sels(next, cx);
            return;
        }
        self.rename = None;
        self.marked_range = None;
        if let Some(syntax) = &mut self.syntax {
            for (r, text) in real.iter().rev() {
                syntax.edit_points(r.clone(), text, self.buffer.point(r.start), self.buffer.point(r.end));
            }
        }
        let lsp_edits: Vec<(Range<usize>, &str)> = real.iter().map(|(r, t)| (r.clone(), t.as_str())).collect();
        let lsp_events = self.lsp_events(&lsp_edits);
        self.buffer.replace_many(&real);
        self.lsp_edited(lsp_events, &lsp_edits, cx);
        self.completion = None;
        self.set_sels(next);
        self.goal_col = None;
        self.recompute();
        self.refresh_matches();
        self.reveal();
        self.schedule_anchors(cx);
        self.cursor_moved(cx);
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        let pairs = self.rename.is_none();
        self.edit_each(
            |b, s| {
                let mut r = s.range();
                if r.is_empty() {
                    let prev = b.prev_boundary(s.head);
                    let next = b.next_boundary(s.head);
                    r = prev..s.head;
                    if pairs && prev < s.head && next > s.head {
                        let p = b.slice(prev..s.head).chars().next();
                        let n = b.slice(s.head..next).chars().next();
                        if editing::is_empty_pair(p, n) {
                            r = prev..next;
                        }
                    }
                }
                MultiEdit::insert(r, "")
            },
            cx,
        );
    }
    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.edit_each(
            |b, s| MultiEdit::insert(if s.is_empty() { b.word_left(s.head)..s.head } else { s.range() }, ""),
            cx,
        );
    }
    fn delete_to_line_start(&mut self, _: &DeleteToLineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.edit_each(
            |b, s| {
                let r = if s.is_empty() {
                    let ls = b.line_start(s.head);
                    let from = if ls == s.head { b.prev_boundary(s.head) } else { ls };
                    from..s.head
                } else {
                    s.range()
                };
                MultiEdit::insert(r, "")
            },
            cx,
        );
    }
    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.edit_each(
            |b, s| MultiEdit::insert(if s.is_empty() { s.head..b.next_boundary(s.head) } else { s.range() }, ""),
            cx,
        );
    }
    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if self.accept_completion(cx) {
            return;
        }
        let in_rename = self.rename.as_ref().is_some_and(|r| (r.start..=r.end).contains(&self.cursor));
        if in_rename {
            return self.finish_rename(cx);
        }
        self.rename = None;
        self.edit_each(
            |b, s| {
                let sel = s.range();
                let ls = b.line_start(sel.start);
                let prefix = b.slice(ls..sel.start);
                let next_end = b.next_boundary(sel.end);
                let next = b.slice(sel.end..next_end).chars().next();
                let (ins, rel) = editing::enter_insert(&prefix, next, b.indent_unit());
                MultiEdit { range: sel, text: ins, anchor_rel: rel, cursor_rel: rel }
            },
            cx,
        );
    }
    fn tab(&mut self, _: &Tab, _: &mut Window, cx: &mut Context<Self>) {
        if self.accept_completion(cx) {
            return;
        }
        let unit = self.buffer.indent_unit();
        let multiline = |b: &Buffer, s: &Selection| !s.is_empty() && b.slice(s.range()).contains('\n');
        let sels = self.sels();
        if !sels.all().iter().any(|s| multiline(&self.buffer, s)) {
            return self.edit_each(
                |b, s| {
                    let ls = b.line_start(s.start());
                    MultiEdit::insert(s.range(), &editing::tab_insert(&b.slice(ls..s.start()), unit))
                },
                cx,
            );
        }
        let flags: Vec<bool> = sels.all().iter().map(|s| multiline(&self.buffer, s)).collect();
        let tabs: Vec<String> = sels
            .all()
            .iter()
            .map(|s| editing::tab_insert(&self.buffer.slice(self.buffer.line_start(s.start())..s.start()), unit))
            .collect();
        self.line_edit_each(
            |text, i, s| {
                if flags[i] {
                    editing::indent_lines(text, s.anchor, s.head, unit)
                } else {
                    let p = s.start() + tabs[i].len();
                    Some(editing::TextEdit { range: s.range(), text: tabs[i].clone(), anchor: p, cursor: p })
                }
            },
            cx,
        );
    }
    fn dedent(&mut self, _: &Dedent, _: &mut Window, cx: &mut Context<Self>) {
        let unit = self.buffer.indent_unit();
        self.line_edit_each(|text, _, s| editing::dedent_lines(text, s.anchor, s.head, unit), cx);
    }
    fn toggle_comment(&mut self, _: &ToggleComment, _: &mut Window, cx: &mut Context<Self>) {
        if self.lang.is_none() {
            return;
        }
        self.line_edit_each(|text, _, s| editing::toggle_comment(text, s.anchor, s.head, "//"), cx);
    }

    /// A line-oriented edit per selection (called in selection order), as
    /// one undo record. Selections sharing a line would collide, so then
    /// only the primary is edited.
    fn line_edit_each(&mut self, mut f: impl FnMut(&str, usize, Selection) -> Option<editing::TextEdit>, cx: &mut Context<Self>) {
        let text = self.buffer.text();
        let sels = self.sels();
        let tes: Vec<Option<editing::TextEdit>> = sels.all().iter().enumerate().map(|(i, s)| f(&text, i, *s)).collect();
        if tes.iter().all(Option::is_none) {
            return;
        }
        let edits: Vec<MultiEdit> = sels
            .all()
            .iter()
            .zip(tes)
            .map(|(s, te)| match te {
                Some(te) => MultiEdit {
                    anchor_rel: te.anchor.saturating_sub(te.range.start),
                    cursor_rel: te.cursor.saturating_sub(te.range.start),
                    range: te.range,
                    text: te.text,
                },
                None => MultiEdit::keep(*s, &text[s.range()]),
            })
            .collect();
        let primary = sels.primary_index();
        if edits.len() > 1 && selections::overlapping(&edits) {
            let only = edits.into_iter().nth(primary).unwrap();
            self.set_sels(Selections::single(sels.primary()));
            self.buffer.break_undo_group();
            self.edit_multi(vec![only], 0, cx);
            self.buffer.break_undo_group();
            return;
        }
        self.buffer.break_undo_group();
        self.edit_multi(edits, primary, cx);
        self.buffer.break_undo_group();
    }

    /// Auto-closing pairs and `}` dedent for one typed character. True when
    /// handled.
    fn typed_char(&mut self, ch: char, cx: &mut Context<Self>) -> bool {
        let single = self.lang != Some(Language::Rust);
        let unit = self.buffer.indent_unit();
        if self.is_multi() {
            let (smart, primary) = self.plan_each(|b, s| plan_typed(b, s, ch, single, true, unit));
            let (edits, primary) =
                if selections::overlapping(&smart) { self.plan_each(|_, s| MultiEdit::insert(s.range(), &ch.to_string())) } else { (smart, primary) };
            self.edit_multi(edits, primary, cx);
            return true;
        }
        if !self.selection().is_empty() {
            return false;
        }
        let c = self.cursor;
        let prev = self.buffer.slice(self.buffer.prev_boundary(c)..c).chars().next();
        let next = self.buffer.slice(c..self.buffer.next_boundary(c)).chars().next();
        match editing::pair_action(ch, prev, next, single) {
            PairAction::StepOver => {
                self.map_sels(false, false, |b, s, _| b.next_boundary(s.head), cx);
                true
            }
            PairAction::Insert(closer) => {
                let s = format!("{ch}{closer}");
                self.edit_multi(
                    vec![MultiEdit { range: c..c, text: s, anchor_rel: ch.len_utf8(), cursor_rel: ch.len_utf8() }],
                    0,
                    cx,
                );
                true
            }
            PairAction::None => {
                if ch != '}' {
                    return false;
                }
                let ls = self.buffer.line_start(c);
                let before = self.buffer.slice(ls..c);
                let Some(ind) = editing::close_brace_indent(&before, self.buffer.indent_unit()) else {
                    return false;
                };
                let s = format!("{ind}}}");
                self.edit(ls..c, &s, cx);
                true
            }
        }
    }

    /// The non-empty selections' text, one per line.
    fn selected_text(&self) -> Option<String> {
        let parts: Vec<String> =
            self.sels().all().iter().filter(|s| !s.is_empty()).map(|s| self.buffer.slice(s.range())).collect();
        (!parts.is_empty()).then(|| parts.join("\n"))
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
        }
    }
    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
            self.edit_each(|_, s| MultiEdit::insert(s.range(), ""), cx);
        }
    }
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
            let parts = selections::distribute(&t, self.sels().len());
            let mut parts = parts.into_iter();
            self.buffer.break_undo_group();
            self.edit_each(|_, s| MultiEdit::insert(s.range(), &parts.next().unwrap_or_default()), cx);
            self.buffer.break_undo_group();
        }
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(offs) = self.buffer.undo_all() {
            self.after_history(offs, cx);
        }
    }
    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(offs) = self.buffer.redo_all() {
            self.after_history(offs, cx);
        }
    }
    /// One caret per edit of the undone/redone record (the last is primary).
    fn after_history(&mut self, offs: Vec<usize>, cx: &mut Context<Self>) {
        let len = self.buffer.len();
        let carets: Vec<Selection> = offs.iter().map(|o| Selection::caret((*o).min(len))).collect();
        let last = carets.len().saturating_sub(1);
        self.set_sels(Selections::from_parts(carets, last));
        self.goal_col = None;
        // Undo/redo ranges are not tracked: parse from scratch.
        if let Some(syntax) = &mut self.syntax {
            syntax.reset();
        }
        self.completion = None;
        self.lsp_full(cx);
        self.recompute();
        self.refresh_matches();
        self.reveal();
        self.schedule_anchors(cx);
        cx.notify();
    }

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        self.save_formatted(window, cx, |_, _, _, _| {});
    }

    /// Format (on the background executor, when configured and the file
    /// exists), then save, then call `done(saved, ..)`. The formatted text
    /// is applied only if the buffer is unchanged meanwhile; otherwise the
    /// buffer is saved as is and the status bar says so. Any formatter
    /// failure keeps the text and goes to the status bar.
    pub fn save_formatted(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.buffer.is_read_only() {
            return;
        }
        self.note = None;
        let job = self
            .buffer
            .path()
            .filter(|p| p.exists())
            .map(|p| p.to_path_buf())
            .and_then(|p| settings::format_command(&settings::current().format_on_save, &p).map(|c| (c, p)));
        let Some((cmd, path)) = job else {
            let ok = self.save_now(cx);
            done(self, ok, window, cx);
            return;
        };
        let old = self.buffer.text();
        let input = old.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { settings::run_format(&cmd, &input, settings::FORMAT_TIMEOUT, Some(&path)) })
                .await;
            let _ = this.update_in(cx, |v, window, cx| {
                match result {
                    Ok(new) if v.buffer.text() == old => {
                        if let Some((range, text)) = settings::minimal_edit(&old, &new) {
                            let (cursor, anchor) = (v.cursor, v.anchor);
                            v.buffer.break_undo_group();
                            v.edit(range.clone(), &text, cx);
                            v.buffer.break_undo_group();
                            v.cursor = settings::map_offset(cursor, &range, text.len());
                            v.anchor = settings::map_offset(anchor, &range, text.len());
                        }
                    }
                    Ok(_) => v.note = Some("format skipped: buffer changed while formatting".into()),
                    Err(e) => {
                        eprintln!("nimt-editor: {e}");
                        v.note = Some(e);
                    }
                }
                let ok = v.save_now(cx);
                done(v, ok, window, cx);
            });
        })
        .detach();
    }

    /// Re-apply settings that live in the view (tab size).
    pub fn apply_settings(&mut self, cx: &mut Context<Self>) {
        self.buffer.set_tab_size(settings::current().tab_size);
        cx.notify();
    }

    fn font_bigger(&mut self, _: &FontBigger, _: &mut Window, cx: &mut Context<Self>) {
        settings::adjust_font(Some(1.));
        cx.notify();
    }
    fn font_smaller(&mut self, _: &FontSmaller, _: &mut Window, cx: &mut Context<Self>) {
        settings::adjust_font(Some(-1.));
        cx.notify();
    }
    fn font_reset(&mut self, _: &FontReset, _: &mut Window, cx: &mut Context<Self>) {
        settings::adjust_font(None);
        cx.notify();
    }

    /// Write the buffer to disk; false (and a message) on failure.
    fn save_now(&mut self, cx: &mut Context<Self>) -> bool {
        if self.buffer.is_read_only() {
            return false;
        }
        // Never overwrite a newer file the user has not seen: ask first.
        if let Some(path) = self.buffer.path() {
            let now = FileStamp::of(path);
            if reload::save_blocked(self.stamp, now) {
                self.external = now;
                eprintln!("nimt-editor: {} changed on disk; save refused until reload / keep mine", self.name);
                cx.notify();
                return false;
            }
        }
        let ok = match self.buffer.save() {
            Ok(()) => {
                self.recompute();
                self.stamp = self.buffer.path().and_then(FileStamp::of);
                self.external = None;
                let text = self.buffer.text();
                self.history.update(cx, |p, cx| p.invalidate(&text, cx));
                self.request_blame(cx);
                self.lsp_saved(cx);
                cx.emit(FileSynced);
                true
            }
            Err(e) => {
                eprintln!("nimt-editor: save failed: {e}");
                false
            }
        };
        cx.notify();
        ok
    }

    /// The window's close hook: true to close now, false when a prompt
    /// took over (the window closes after the answer).
    pub fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.buffer.is_dirty() {
            return true;
        }
        self.request_close(false, window, cx)
    }

    /// Quit (`quit`) or close this window, asking first when there are
    /// unsaved changes. Returns true when it went ahead right away.
    pub fn request_close(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.request_close_then(move |window, cx| finish_close(quit, window, cx), window, cx)
    }

    /// Ask about unsaved changes, then run `then` (not run on Cancel or a
    /// failed save). Returns true when `then` ran right away.
    pub fn request_close_then(
        &mut self,
        then: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.request_close_then_or(then, |_, _| {}, window, cx)
    }

    /// Like `request_close_then`, with `cancel` run when the user answers
    /// Cancel/Stay or the save fails.
    pub fn request_close_then_or(
        &mut self,
        then: impl Fn(&mut Window, &mut App) + 'static,
        cancel: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.buffer.is_dirty() {
            then(window, cx);
            return true;
        }
        if self.prompting {
            return false;
        }
        self.prompting = true;
        let msg = format!("Save changes to {}?", self.name);
        let rx = window.prompt(
            gpui::PromptLevel::Warning,
            &msg,
            Some("Your changes will be lost if you don't save them."),
            &CLOSE_ANSWERS,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = rx.await.ok();
            let _ = this.update_in(cx, |v, window, cx| {
                v.prompting = false;
                match answer.map_or(CloseAction::Stay, close_action) {
                    CloseAction::Stay => cancel(window, cx),
                    CloseAction::Proceed => then(window, cx),
                    CloseAction::SaveThenProceed => {
                        v.save_formatted(window, cx, move |_, ok, window, cx| {
                            if ok {
                                then(window, cx);
                            } else {
                                cancel(window, cx);
                            }
                        });
                    }
                }
            });
        })
        .detach();
        false
    }

    pub fn path(&self) -> Option<&std::path::Path> {
        self.buffer.path()
    }

    pub fn is_dirty(&self) -> bool {
        self.buffer.is_dirty()
    }

    /// The buffer text (for project search over unsaved edits).
    pub fn buffer_text(&self) -> String {
        self.buffer.text()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    // ---- find / replace ----

    fn refresh_matches(&mut self) {
        if self.find.is_none() {
            return;
        }
        let text = self.buffer.text();
        if let Some(f) = &mut self.find {
            f.matches = find::find_all(&text, &f.query, f.case_sensitive);
        }
    }

    /// Select the match after (`forward`) or before the selection.
    fn find_jump(&mut self, forward: bool, cx: &mut Context<Self>) {
        let sel = self.selection();
        let from = if forward { sel.end } else { sel.start };
        let Some(f) = &self.find else { return };
        if let Some(ix) = find::step(&f.matches, from, forward) {
            let r = f.matches[ix].clone();
            self.set_selection(r, cx);
        }
        cx.notify();
    }

    fn open_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let sel = self.selection();
        let seed = (!sel.is_empty()).then(|| self.buffer.slice(sel.clone())).filter(|t| !t.contains('\n'));
        let f = self.find.get_or_insert_with(FindState::default);
        if let Some(t) = seed {
            f.query = t;
        }
        f.in_replace = false;
        self.refresh_matches();
        // Start the search at the selection's start so an exact match stays.
        let start = self.selection().start;
        if let Some(f) = &self.find {
            if let Some(ix) = find::step(&f.matches, start, true) {
                let r = f.matches[ix].clone();
                self.set_selection(r, cx);
            }
        }
        window.focus(&self.find_focus);
        cx.notify();
    }

    fn close_find(&mut self, _: &FindClose, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.focus_handle);
        cx.notify();
    }

    fn find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.find_jump(true, cx);
    }
    fn find_prev(&mut self, _: &FindPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.find_jump(false, cx);
    }
    fn find_enter_prev(&mut self, _: &FindEnterPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.find_jump(false, cx);
    }
    fn find_tab(&mut self, _: &FindTab, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = &mut self.find {
            f.in_replace = !f.in_replace;
            cx.notify();
        }
    }
    fn find_enter(&mut self, _: &FindEnter, _: &mut Window, cx: &mut Context<Self>) {
        if self.find.as_ref().is_some_and(|f| f.in_replace) {
            self.replace_one(cx);
        } else {
            self.find_jump(true, cx);
        }
    }
    fn find_toggle_case(&mut self, _: &FindToggleCase, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_case(cx);
    }
    fn toggle_case(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = &mut self.find {
            f.case_sensitive = !f.case_sensitive;
        }
        self.query_changed(cx);
    }

    /// The query changed: recompute matches and keep/select the nearest one.
    fn query_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh_matches();
        let start = self.selection().start;
        let Some(f) = &self.find else { return };
        if let Some(ix) = find::step(&f.matches, start, true) {
            let r = f.matches[ix].clone();
            self.set_selection(r, cx);
        }
        cx.notify();
    }

    fn find_input(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(f) = &mut self.find else { return };
        if f.in_replace {
            f.replace.push_str(text);
            cx.notify();
        } else {
            f.query.push_str(text);
            self.query_changed(cx);
        }
    }
    fn find_key(&mut self, e: &gpui::KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = typed_text(e) {
            self.find_input(t, cx);
        }
    }
    fn find_backspace(&mut self, _: &FindBackspace, _: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &mut self.find else { return };
        if f.in_replace {
            f.replace.pop();
            cx.notify();
        } else {
            f.query.pop();
            self.query_changed(cx);
        }
    }
    fn find_paste(&mut self, _: &FindPaste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.find_input(&one_line(&t), cx);
        }
    }

    /// Replace the selected match (when the selection is one), then move on.
    fn replace_one(&mut self, cx: &mut Context<Self>) {
        let sel = self.selection();
        let Some(f) = &self.find else { return };
        if find::current(&f.matches, &sel).is_some() {
            let with = f.replace.clone();
            self.buffer.break_undo_group();
            self.edit(sel, &with, cx);
            self.buffer.break_undo_group();
        }
        self.find_jump(true, cx);
    }

    fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.find else { return };
        let text = self.buffer.text();
        let Some((range, new)) = find::replace_all_edit(&text, &f.matches, &f.replace) else { return };
        // One buffer replace: a single undo record.
        self.buffer.break_undo_group();
        self.edit(range.clone(), &new, cx);
        self.buffer.break_undo_group();
        self.anchor = range.start;
        self.cursor = range.start;
        self.cursor_moved(cx);
    }
    fn find_replace_all(&mut self, _: &FindReplaceAll, _: &mut Window, cx: &mut Context<Self>) {
        self.replace_all(cx);
    }

    // ---- navigation and status for the workspace ----

    pub fn goto_line_col(&mut self, line: usize, col: Option<usize>, cx: &mut Context<Self>) {
        let l = line.saturating_sub(1).min(self.buffer.line_count().saturating_sub(1));
        let off = self.buffer.offset_at(l, col.map_or(0, |c| c.saturating_sub(1)));
        self.move_to(off, false, cx);
    }

    /// Jump to the live line for a diff row's right-hand line (1-based
    /// `line`): through the statement `node` when it is still in the buffer,
    /// else the nearest line.
    pub fn goto_diff_line(&mut self, line: usize, node: Option<(nimt_diff::anchor::NodeId, usize)>, cx: &mut Context<Self>) {
        let l = {
            let h = self.history.read(cx);
            let live = match (h.working(), h.working_text()) {
                (Some((fa, _)), Some(t)) => Some((fa, t)),
                _ => None,
            };
            crate::diffview::map_line_to_live(
                node,
                line.saturating_sub(1),
                live.as_ref().map(|(fa, t)| (*fa, &**t)),
                self.buffer.line_count(),
            )
        };
        self.goto_line_col(l + 1, None, cx);
    }

    pub fn goto_offset(&mut self, off: usize, cx: &mut Context<Self>) {
        self.move_to(off.min(self.buffer.len()), false, cx);
    }

    pub fn line_count(&self) -> usize {
        self.buffer.line_count()
    }

    /// First visible line (for session persistence).
    pub fn scroll_line(&self) -> usize {
        let row = self.scroll_row();
        if self.wrap_active { self.wrap.locate(row).0 } else { row }
    }

    /// First visible list item: a visual row when wrapping.
    fn scroll_row(&self) -> usize {
        let st = self.scroll.0.borrow();
        st.deferred_scroll_to_item
            .as_ref()
            .map(|d| d.item_index)
            .unwrap_or_else(|| st.base_handle.logical_scroll_top().0)
    }

    /// Put the cursor at `offset` and the viewport's top at `line`.
    pub fn restore_position(&mut self, offset: usize, line: usize, cx: &mut Context<Self>) {
        self.goto_offset(offset, cx);
        let line = line.min(self.buffer.line_count().saturating_sub(1));
        self.sync_wrap();
        if self.wrap_active {
            self.scroll.scroll_to_item(self.wrap.first_row(line), ScrollStrategy::Top);
        } else {
            if settings::soft_wrap() {
                self.pending_line = Some(line);
            }
            self.scroll.scroll_to_item(line, ScrollStrategy::Top);
        }
        cx.notify();
    }

    pub fn outline_items(&self, cx: &App) -> Vec<crate::outline::OutlineItem> {
        self.outline.read(cx).items().to_vec()
    }

    /// Start offsets of the conflict blocks in the buffer, in order.
    pub fn conflict_offsets(&self, cx: &App) -> Vec<usize> {
        self.conflicts.read(cx).blocks().iter().map(|b| b.range.start).collect()
    }

    pub fn status(&self, cx: &App) -> ViewStatus {
        let (line, col) = self.buffer.line_col(self.cursor);
        let sel = self.selection();
        let selected = self.buffer.char_count(sel);
        let blocks = self.conflicts.read(cx).blocks();
        let lsp = self.lsp_status(cx);
        ViewStatus {
            cursor: status::cursor_text(line, col, selected),
            language: status::language_name(self.lang),
            indent: status::indent_label(self.buffer.indent_unit()),
            conflicts: blocks.len(),
            first_conflict: blocks.first().map(|b| b.range.start),
            note: self.note.clone().or_else(settings::note),
            lsp: lsp.0,
            diagnostics: lsp.1,
        }
    }

    pub fn set_changes(&mut self, panel: Entity<ChangesPanel>) {
        self.changes = Some(panel);
    }

    // ---- external changes ----

    /// Compare the file's stamp with what we read; reload a clean buffer,
    /// or raise the "changed on disk" bar over a dirty one.
    pub fn check_external(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.buffer.path().map(|p| p.to_path_buf()) else { return };
        let now = FileStamp::of(&path);
        match reload::decide(self.stamp, now, self.buffer.is_dirty(), self.external) {
            Reaction::Nothing => {}
            Reaction::Reload => self.reload_from_disk(cx),
            Reaction::Prompt => {
                self.external = now;
                cx.notify();
            }
        }
    }

    /// Re-read HEAD for the gutter and the history panel.
    pub fn refresh_head(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.buffer.path().map(|p| p.to_path_buf()) else { return };
        self.head = crate::workspace::load_head(&path).map(|h| h.map(|t| Arc::new(HeadDoc::new(t))));
        let text = self.buffer.text();
        self.marks = self.compute_marks(&text);
        self.history.update(cx, |p, cx| p.invalidate(&text, cx));
        self.request_blame(cx);
        cx.notify();
    }

    /// Replace the buffer with the file on disk, keeping the cursor's
    /// line and column. Drops undo history and HEAD caches.
    pub fn reload_from_disk(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.buffer.path().map(|p| p.to_path_buf()) else { return };
        let stamp = FileStamp::of(&path);
        let nb = match Buffer::open(&path) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("nimt-editor: reload of {} failed: {e}", path.display());
                // Don't retry this version every tick; a later change retries.
                self.stamp = stamp;
                return;
            }
        };
        let (line, col) = self.buffer.line_col(self.cursor);
        self.buffer = nb;
        self.buffer.set_tab_size(settings::current().tab_size);
        self.stamp = stamp;
        self.external = None;
        self.rename = None;
        self.marked_range = None;
        self.sel_stack = SelectionStack::default();
        let off = self.buffer.offset_at(line, col);
        self.cursor = off;
        self.anchor = off;
        self.others.clear();
        self.goal_col = None;
        if let Some(syntax) = &mut self.syntax {
            syntax.reset();
        }
        self.completion = None;
        self.lsp_full(cx);
        self.recompute();
        self.refresh_matches();
        self.text_changed(cx);
        self.refresh_head(cx);
        self.schedule_anchors(cx);
        if std::env::var_os("NIMT_EDITOR_TRACE").is_some() {
            eprintln!("reload: {} reloaded from disk", self.name);
        }
        cx.emit(FileSynced);
        cx.notify();
    }

    fn keep_mine(&mut self, cx: &mut Context<Self>) {
        self.stamp = self.buffer.path().and_then(FileStamp::of);
        self.external = None;
        cx.notify();
    }

    // ---- mouse ----

    fn offset_for(&self, g: &RowGeom, x: Pixels, adv: Pixels) -> usize {
        let col = ((x - px(self.text_left())) / adv).round().max(0.) as usize;
        let text = self.buffer.line(g.line);
        self.buffer.offset_at(g.line, 0) + wrap::offset_in_row(&text, &g.seg, g.indent, col, g.last, 1)
    }

    fn mouse_down(&mut self, g: &RowGeom, adv: Pixels, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        w.focus(&self.focus_handle);
        self.is_selecting = true;
        let off = self.offset_for(g, e.position.x, adv);
        self.drag_unit = None;
        self.popup = None;
        if e.modifiers.platform && e.click_count == 1 {
            self.is_selecting = false;
            self.move_to(off, false, cx);
            self.request_definition(off, cx);
            return;
        }
        match e.click_count {
            2 => {
                let r = self.buffer.word_at(off);
                self.drag_unit = Some(DragUnit { origin: r.clone(), line: false });
                self.set_selection(r, cx);
            }
            3 => {
                let r = self.buffer.line_range(off);
                self.drag_unit = Some(DragUnit { origin: r.clone(), line: true });
                self.set_selection(r, cx);
            }
            _ if e.modifiers.alt => {
                let sels = self.sels().add(Selection::caret(off));
                self.put_sels(sels, cx);
            }
            _ if e.modifiers.shift => {
                self.others.clear();
                self.select_to(off, false, cx)
            }
            _ => self.move_to(off, false, cx),
        }
    }
    fn mouse_move(&mut self, g: &RowGeom, adv: Pixels, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.is_selecting && !self.diag_marks.is_empty() {
            let off = self.offset_for(g, e.position.x, adv);
            self.hover_diagnostic(off, cx);
        }
        if self.is_selecting && e.dragging() {
            let off = self.offset_for(g, e.position.x, adv);
            if let Some(u) = &self.drag_unit {
                let target = if u.line { self.buffer.line_range(off) } else { self.buffer.word_at(off) };
                let (a, c) = editing::extend_by_unit(&u.origin, &target);
                self.anchor = a;
                self.select_to(c, false, cx);
            } else {
                self.select_to(off, false, cx);
            }
        }
    }
    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
        self.drag_unit = None;
        self.normalize_sels();
    }

    // ---- utf16 ----

    fn off_from_utf16(&self, off: usize) -> usize {
        let text = self.buffer.text();
        let (mut u8o, mut u16c) = (0, 0);
        for ch in text.chars() {
            if u16c >= off {
                break;
            }
            u16c += ch.len_utf16();
            u8o += ch.len_utf8();
        }
        u8o
    }
    fn off_to_utf16(&self, off: usize) -> usize {
        let text = self.buffer.text();
        let (mut u16o, mut u8c) = (0, 0);
        for ch in text.chars() {
            if u8c >= off {
                break;
            }
            u8c += ch.len_utf8();
            u16o += ch.len_utf16();
        }
        u16o
    }
    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.off_from_utf16(r.start)..self.off_from_utf16(r.end)
    }
    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.off_to_utf16(r.start)..self.off_to_utf16(r.end)
    }

    // ---- rendering ----

    fn line_runs(&self, line_start: usize, line_text: &str, pair: Option<(usize, usize)>) -> Vec<(Range<usize>, HighlightStyle)> {
        let len = line_text.len();
        let end = line_start + len;
        let mut out: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let mut last = 0;
        for s in &self.spans {
            if s.range.end <= line_start || s.range.start >= end {
                continue;
            }
            let a = s.range.start.max(line_start) - line_start;
            let b = s.range.end.min(end) - line_start;
            if a < last || a >= b {
                continue;
            }
            let color: Hsla = rgb(class_color(s.class)).into();
            out.push((a..b, HighlightStyle { color: Some(color), ..Default::default() }));
            last = b;
        }
        for p in pair.into_iter().flat_map(|(a, b)| [a, b]) {
            if p >= line_start && p < end {
                out = editing::overlay_runs(out, p - line_start..p - line_start + 1, |s| HighlightStyle {
                    background_color: Some(rgba(theme::p().find_selection_a).into()),
                    ..s.cloned().unwrap_or_default()
                });
            }
        }
        for (r, style) in self.underlines(line_start, line_text) {
            out = editing::overlay_runs(out, r, |s| HighlightStyle {
                underline: style.underline,
                ..s.cloned().unwrap_or_default()
            });
        }
        if let Some(f) = &self.find {
            let cur = self.selection();
            for m in find::in_range(&f.matches, line_start..end) {
                let color = if *m == cur { theme::p().find_current_a } else { theme::p().find_match_a };
                out = editing::overlay_runs(
                    out,
                    m.start.max(line_start) - line_start..m.end.min(end) - line_start,
                    |s| HighlightStyle { background_color: Some(rgba(color).into()), ..s.cloned().unwrap_or_default() },
                );
            }
        }
        out
    }

    /// Bracket pair around the cursor, from the incremental tree.
    fn bracket_pair(&self) -> Option<(usize, usize)> {
        let tree = self.syntax.as_ref()?.tree()?;
        editing::matching_bracket(tree, self.buffer.len(), self.cursor)
    }

    fn bar_button(label: &'static str, on: bool) -> gpui::Div {
        div()
            .px_2()
            .border_1()
            .border_color(rgb(if on { theme::p().accent } else { theme::p().border }))
            .text_color(rgb(theme::p().accent))
            .hover(|s| s.bg(rgb(theme::p().hover)))
            .child(label)
    }

    fn render_travel_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let st = self.travel.as_ref()?;
        let rev = &st.travel.rev;
        let first = rev.message.lines().next().unwrap_or("");
        let pos = if st.travel.anchor.is_some() {
            format!(" ({}/{})", st.travel.idx + 1, st.travel.entries.len())
        } else {
            String::new()
        };
        let head = format!(
            "{} \u{b7} {} \u{b7} {} \u{b7} {first}{pos}",
            &rev.change.short()[..8],
            rev.author,
            blame::format_date(rev.timestamp)
        );
        let missing = st.note.as_deref() == Some(NOT_IN_FILE);
        Some(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .h(px(26.))
                .bg(rgb(theme::p().banner_bg))
                .border_b_1()
                .border_color(rgb(theme::p().banner_border))
                .text_size(px(12.))
                .child(div().flex_1().overflow_hidden().whitespace_nowrap().child(SharedString::from(head)))
                .children(st.note.clone().map(|n| div().text_color(rgb(theme::p().yellow)).child(SharedString::from(n))))
                .child(Self::bar_button("\u{2039} older", false).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.step_revision(1, cx)),
                ))
                .child(Self::bar_button("newer \u{203a}", false).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.step_revision(-1, cx)),
                ))
                .child(Self::bar_button("Diff with previous", false).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.diff_with_previous(cx)),
                ))
                .child(Self::bar_button("Restore this statement", false).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.request_restore(false, cx)),
                ))
                .when(missing, |d| {
                    d.child(Self::bar_button("Insert at original position", false).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.request_restore(true, cx)),
                    ))
                }),
        )
    }

    fn render_external_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .h(px(26.))
            .bg(rgb(theme::p().banner_bg))
            .border_b_1()
            .border_color(rgb(theme::p().banner_border))
            .text_size(px(12.))
            .child(div().flex_1().child("Changed on disk"))
            .child(Self::bar_button("Reload", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.reload_from_disk(cx)),
            ))
            .child(Self::bar_button("Keep mine", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.keep_mine(cx)),
            ))
    }

    fn render_find_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let f = self.find.as_ref().expect("find bar open");
        let sel = self.selection();
        let count = match find::current(&f.matches, &sel) {
            Some(i) => format!("{}/{}", i + 1, f.matches.len()),
            None if f.query.is_empty() => String::new(),
            None if f.matches.is_empty() => "no results".to_string(),
            None => format!("{}", f.matches.len()),
        };
        let field = |text: &str, hint: &'static str, active: bool, replace: bool| {
            div()
                .flex_1()
                .min_w_0()
                .px_1()
                .border_1()
                .border_color(rgb(if active { theme::p().accent } else { theme::p().border }))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_color(rgb(if text.is_empty() { theme::p().dim } else { theme::p().fg }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        if let Some(f) = &mut this.find {
                            f.in_replace = replace;
                        }
                        window.focus(&this.find_focus);
                        cx.notify();
                    }),
                )
                .child(SharedString::from(if text.is_empty() { hint.to_string() } else { text.to_string() }))
        };
        let focused = self.find_focus.is_focused(window);
        div()
            .key_context("FindBar")
            .track_focus(&self.find_focus)
            .on_key_down(cx.listener(Self::find_key))
            .on_action(cx.listener(Self::find_enter))
            .on_action(cx.listener(Self::find_enter_prev))
            .on_action(cx.listener(Self::find_tab))
            .on_action(cx.listener(Self::find_backspace))
            .on_action(cx.listener(Self::close_find))
            .on_action(cx.listener(Self::find_replace_all))
            .on_action(cx.listener(Self::find_toggle_case))
            .on_action(cx.listener(Self::find_paste))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(28.))
            .bg(rgb(theme::p().panel))
            .border_b_1()
            .border_color(rgb(if focused { theme::p().border } else { theme::p().line }))
            .text_size(px(12.))
            .child(field(&f.query, "Find", !f.in_replace, false))
            .child(field(&f.replace, "Replace", f.in_replace, true))
            .child(div().w(px(64.)).flex_none().text_color(rgb(theme::p().dim)).child(SharedString::from(count)))
            .child(Self::bar_button("Aa", f.case_sensitive).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.toggle_case(cx)),
            ))
            .child(Self::bar_button("Replace", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.replace_one(cx)),
            ))
            .child(Self::bar_button("All", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.replace_all(cx)),
            ))
    }

    fn render_row(&self, row: usize, adv: Pixels, pair: Option<(usize, usize)>, sels: &Selections, cx: &mut Context<Self>) -> impl IntoElement {
        let (ix, mut seg, indent, last) = if self.wrap_active { self.wrap.row(row) } else { (row, 0..0, 0, true) };
        let text = self.buffer.line(ix);
        let start = self.buffer.offset_at(ix, 0);
        if !self.wrap_active
            || seg.end > text.len()
            || !text.is_char_boundary(seg.start)
            || !text.is_char_boundary(seg.end)
        {
            seg = 0..text.len();
        }
        let first = seg.start == 0;
        let geom = RowGeom { line: ix, seg: seg.clone(), indent, last };
        let (row_start, row_end) = (start + seg.start, start + seg.end);
        let col_of =
            |off: usize| indent + text[seg.start..off.saturating_sub(start).clamp(seg.start, seg.end)].chars().count();

        let bar = self
            .marks
            .iter()
            .find(|m| m.line == ix)
            .map(|m| match m.kind {
                MarkKind::Added => theme::p().added,
                MarkKind::Modified => theme::p().modified,
                MarkKind::Deleted => theme::p().deleted,
            });

        let near = sels.in_range(row_start, row_end);
        let mut sel_rects = Vec::new();
        for sel in near {
            let reaches = if last { sel.start() <= row_end } else { sel.start() < row_end };
            if !sel.is_empty() && reaches && sel.end() > row_start {
                let a = col_of(sel.start().max(row_start));
                let mut b = col_of(sel.end().min(row_end));
                if last && sel.end() > row_end {
                    b += 1; // covers the newline
                }
                sel_rects.push((a, b));
            }
        }
        let cursors: Vec<(usize, bool)> = near
            .iter()
            .filter(|s| s.head >= row_start && if last { s.head <= row_end } else { s.head < row_end })
            .map(|s| (col_of(s.head), s.head == self.cursor && s.anchor == self.anchor))
            .collect();

        let runs: Vec<(Range<usize>, HighlightStyle)> = self
            .line_runs(start, &text, pair)
            .into_iter()
            .filter_map(|(r, st)| {
                let (a, b) = (r.start.max(seg.start), r.end.min(seg.end));
                (a < b).then(|| (a - seg.start..b - seg.start, st))
            })
            .collect();
        let mut row = div()
            .relative()
            .overflow_hidden()
            .flex()
            .flex_row()
            .h(px(line_height()))
            .w_full()
            .on_mouse_down(MouseButton::Left, {
                let g = geom.clone();
                cx.listener(move |this, e, w, cx| this.mouse_down(&g, adv, e, w, cx))
            })
            .on_mouse_move(cx.listener(move |this, e, _, cx| this.mouse_move(&geom, adv, e, cx)))
            .when(self.travel.as_ref().and_then(|t| t.hl.as_ref()).is_some_and(|r| r.contains(&ix)), |d| {
                d.bg(rgba(theme::p().find_match_a))
            })
            .child(div().flex_none().w(px(BAR_W)).h_full().bg(rgb(bar.unwrap_or(theme::p().bg))))
            .child(
                div()
                    .flex_none()
                    .w(px(num_w()))
                    .h_full()
                    .pr_2()
                    .flex()
                    .justify_end()
                    .text_color(rgb(theme::p().gutter_text))
                    .child(if first { format!("{}", ix + 1) } else { String::new() }),
            );
        if self.blame_on {
            let cell = if first { self.blame_cells.get(ix).and_then(|c| c.as_ref()) } else { None };
            let uncommitted = cell.is_some_and(|c| c.change.is_none());
            let clickable = cell.is_some_and(|c| c.change.is_some());
            let color = if uncommitted { theme::p().modified } else { theme::p().dim };
            row = row.child(
                div()
                    .flex_none()
                    .w(px(blame_w()))
                    .h_full()
                    .pr_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px((font_size() - 2.).max(8.)))
                    .text_color(rgb(color))
                    .when(clickable, |d| {
                        d.hover(|s| s.bg(rgb(theme::p().hover)).text_color(rgb(theme::p().accent))).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.blame_click(ix, cx)
                            }),
                        )
                    })
                    .child(SharedString::from(cell.map(|c| c.label.clone()).unwrap_or_default())),
            );
        }
        if let Some(color) = first.then(|| self.gutter_dot(start, start + text.len())).flatten() {
            row = row.child(
                div()
                    .absolute()
                    .left(px(BAR_W + 1.))
                    .top(px((line_height() - 6.) / 2.))
                    .size(px(6.))
                    .rounded_full()
                    .bg(rgb(color)),
            );
        }
        for (a, b) in sel_rects {
            row = row.child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(self.text_left()) + adv * a as f32)
                    .w(adv * (b - a) as f32)
                    .h(px(line_height()))
                    .bg(rgba(theme::p().selection_a)),
            );
        }
        if seg.start < seg.end {
            row = row.child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .when(indent > 0, |d| d.ml(adv * indent as f32))
                    .child(StyledText::new(text[seg.clone()].to_string()).with_highlights(runs)),
            );
        }
        let multi = sels.is_multi();
        for (c, primary) in cursors {
            // With several cursors the primary is the brighter one.
            let color = if primary || !multi { rgb(theme::p().cursor) } else { rgba(theme::p().cursor_other_a) };
            row = row.child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(self.text_left()) + adv * c as f32)
                    .w(px(2.))
                    .h(px(line_height()))
                    .bg(color),
            );
        }
        row
    }
}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.range_from_utf16(&range_utf16);
        actual.replace(self.range_to_utf16(&r));
        Some(self.buffer.slice(r))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selection()),
            reversed: self.cursor < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if range_utf16.is_none() && self.marked_range.is_none() && self.rename.is_none() {
            let mut it = text.chars();
            if let (Some(ch), None) = (it.next(), it.next()) {
                if self.typed_char(ch, cx) {
                    return;
                }
            }
        }
        let committing = self.marked_range.is_some();
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or_else(|| self.selection());
        self.marked_range = None;
        if !self.is_multi() {
            return self.edit(range, text, cx);
        }
        // The explicit / marked range belongs to the primary; the others
        // take the text too unless this is a bare ranged replacement.
        let replace_others = range_utf16.is_none() || committing;
        let (mut edits, pi) = self.plan_each(|b, s| {
            if replace_others {
                MultiEdit::insert(s.range(), text)
            } else {
                MultiEdit::keep(s, &b.slice(s.range()))
            }
        });
        edits[pi] = MultiEdit::insert(range, text);
        self.edit_multi_unordered(edits, pi, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        new_selected_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or_else(|| self.selection());
        if self.is_multi() {
            // Composition shows at the primary only; the others wait for the commit.
            let (mut edits, pi) = self.plan_each(|b, s| MultiEdit::keep(s, &b.slice(s.range())));
            edits[pi] = MultiEdit::insert(range.clone(), text);
            self.edit_multi_unordered(edits, pi, cx);
        } else {
            self.edit(range.clone(), text, cx);
        }
        // The primary's caret sits right after the inserted text.
        let base = self.cursor.saturating_sub(text.len());
        self.marked_range = (!text.is_empty()).then(|| base..base + text.len());
        if let Some(sel) = new_selected_utf16 {
            // Offsets are relative to the start of the replaced text.
            let s = self.off_from_utf16(self.off_to_utf16(base) + sel.start);
            let e = self.off_from_utf16(self.off_to_utf16(base) + sel.end);
            self.anchor = s;
            self.cursor = e;
            self.cursor_moved(cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: gpui::Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<gpui::Bounds<Pixels>> {
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        match self.diff.clone() {
            Some(d) => div().size_full().child(d).into_any_element(),
            None => self.render_editor(window, cx).into_any_element(),
        }
    }
}

impl EditorView {
    fn render_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_conflicts = !self.conflicts.read(cx).blocks().is_empty();
        let font = gpui::font(FONT);
        let font_id = window.text_system().resolve_font(&font);
        let adv = window
            .text_system()
            .em_advance(font_id, px(font_size()))
            .unwrap_or(px(8.4));
        self.adv_px = f32::from(adv);
        self.sync_wrap();

        let entity: Entity<EditorView> = cx.entity();
        let focus = self.focus_handle.clone();
        let count = if self.wrap_active { self.wrap.total_rows() } else { self.buffer.line_count() };
        let view_w = self.view_w.clone();
        let measure = cx.entity();
        let travel_bar = self.render_travel_bar(cx);
        let external_bar = self.external.is_some().then(|| self.render_external_bar(cx));
        let find_bar = self.find.is_some().then(|| self.render_find_bar(window, cx));

        div()
            .key_context("Editor")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::toggle_blame))
            .on_action(cx.listener(Self::toggle_soft_wrap))
            .on_action(cx.listener(Self::diff_with_head))
            .on_action(cx.listener(Self::older_revision))
            .on_action(cx.listener(Self::newer_revision))
            .on_action(cx.listener(Self::restore_action))
            .on_action(cx.listener(Self::insert_action))
            .on_action(cx.listener(Self::start_rename))
            .on_action(cx.listener(Self::cancel_rename))
            .on_action(cx.listener(Self::move_node_up))
            .on_action(cx.listener(Self::move_node_down))
            .on_action(cx.listener(Self::delete_node))
            .on_action(cx.listener(Self::extract_function))
            .on_action(cx.listener(Self::swap_prev))
            .on_action(cx.listener(Self::swap_next))
            .on_action(cx.listener(Self::select_siblings))
            .on_action(cx.listener(Self::duplicate_statement))
            .on_action(cx.listener(Self::goto_definition))
            .on_action(cx.listener(Self::hover_info))
            .on_action(cx.listener(Self::trigger_completion))
            .on_action(cx.listener(Self::expand_selection))
            .on_action(cx.listener(Self::shrink_selection))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_to_line_start))
            .on_action(cx.listener(Self::dedent))
            .on_action(cx.listener(Self::toggle_comment))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::line_start))
            .on_action(cx.listener(Self::line_end))
            .on_action(cx.listener(Self::select_line_start))
            .on_action(cx.listener(Self::select_line_end))
            .on_action(cx.listener(Self::doc_start))
            .on_action(cx.listener(Self::doc_end))
            .on_action(cx.listener(Self::select_doc_start))
            .on_action(cx.listener(Self::select_doc_end))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::select_page_up))
            .on_action(cx.listener(Self::select_page_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::font_bigger))
            .on_action(cx.listener(Self::font_smaller))
            .on_action(cx.listener(Self::font_reset))
            .on_action(cx.listener(Self::open_find))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_prev))
            .on_action(cx.listener(Self::add_next_occurrence))
            .on_action(cx.listener(Self::select_all_occurrences))
            .on_action(cx.listener(Self::add_cursor_above))
            .on_action(cx.listener(Self::add_cursor_below))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(theme::p().bg))
            .text_color(rgb(theme::p().fg))
            .font_family(SharedString::from(FONT))
            .text_size(px(font_size()))
            .line_height(px(line_height()))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .children(travel_bar)
                    .children(external_bar)
                    .children(find_bar)
                    .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                let w = f32::from(bounds.size.width);
                                if (view_w.get() - w).abs() > 0.5 {
                                    view_w.set(w);
                                    if settings::soft_wrap() {
                                        measure.update(cx, |_, cx| cx.notify());
                                    }
                                }
                                window.handle_input(
                                    &focus,
                                    ElementInputHandler::new(bounds, entity),
                                    cx,
                                );
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        uniform_list(
                            "lines",
                            count,
                            cx.processor(move |this, range: Range<usize>, _w, cx| {
                                this.ensure_spans(range.clone());
                                let pair = this.bracket_pair();
                                let sels = this.sels();
                                range
                                    .map(|ix| this.render_row(ix, adv, pair, &sels, cx))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(self.scroll.clone())
                        .size_full(),
                    )
                    .children(self.render_lsp_popups(adv)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(SIDEBAR_W))
                    .h_full()
                    .flex()
                    .flex_col()
                    .border_l_1()
                    .border_color(rgb(theme::p().line))
                    .bg(rgb(theme::p().panel))
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .when(has_conflicts, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .h(gpui::relative(0.4))
                                .min_h_0()
                                .border_b_1()
                                .border_color(rgb(theme::p().line))
                                .child(self.conflicts.clone()),
                        )
                    })
                    .child(div().flex().flex_col().h(gpui::relative(0.3)).min_h_0().child(self.outline.clone()))
                    .children(self.changes.clone().map(|c| {
                        div()
                            .flex()
                            .flex_col()
                            .h(gpui::relative(0.3))
                            .min_h_0()
                            .border_t_1()
                            .border_color(rgb(theme::p().line))
                            .child(c)
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .border_t_1()
                            .border_color(rgb(theme::p().line))
                            .child(self.history.clone()),
                    ),
            )
    }
}
