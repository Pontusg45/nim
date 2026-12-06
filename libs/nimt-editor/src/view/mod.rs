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

#[path = "../view_lsp.rs"]
mod lsp_ui;
mod inline_blame;
mod close_prompt;
mod commands;
mod edit_ops;
mod external;
mod find_bar;
mod input;
mod motion;
mod mouse;
mod multi_cursor;
mod nav;
mod parse;
mod rename;
mod render;
mod save;
mod selection;
mod time_travel;
mod soft_wrap;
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
}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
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
