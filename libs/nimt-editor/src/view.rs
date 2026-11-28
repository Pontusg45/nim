use gpui::{
    actions, canvas, div, prelude::*, px, rgb, rgba, uniform_list, App, ClipboardItem,
    Context, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable,
    HighlightStyle, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Render, ScrollStrategy, SharedString, StyledText, Subscription, UTF16Selection,
    UniformListScrollHandle, Window,
};
use crate::conflicts::{conflict_blocks, resolution};
use nimt_core::incremental::IncrementalParser;
use std::time::Duration;
use crate::select::SelectionStack;
use crate::commands::{delete_anchor, identifier_at, move_anchor, rename_all, rename_target, replace_ranges, CommandEdit, Direction};
use crate::outline::{outline, outline_from};
use crate::panels::{ConflictPanel, HistoryPanel, JumpTo, OutlinePanel, Resolve};
use nimt_core::Language;
use crate::buffer::Buffer;
use crate::gutter::{gutter_marks_with, GutterMark, HeadDoc, MarkKind};
use std::sync::Arc;
use crate::highlight::{BufferText, HighlightClass, HighlightSpan, Highlighter};
use std::ops::Range;
use std::path::PathBuf;

actions!(
    nimt_editor,
    [
        Left, Right, Up, Down, SelectLeft, SelectRight, SelectUp, SelectDown, Home, End,
        Backspace, Delete, Enter, Tab, SelectAll, Copy, Cut, Paste, Undo, Redo, Save, Quit,
        ExpandSelection, ShrinkSelection, MoveNodeUp, MoveNodeDown, DeleteNode, StartRename,
        CancelRename,
    ]
);

const LINE_HEIGHT: f32 = 20.;
const FONT_SIZE: f32 = 14.;
const BAR_W: f32 = 4.;
const NUM_W: f32 = 56.;
const TEXT_LEFT: f32 = BAR_W + NUM_W;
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
    goal_col: Option<usize>,
    marked_range: Option<Range<usize>>,
    is_selecting: bool,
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
    _subscriptions: Vec<Subscription>,
}

fn class_color(c: HighlightClass) -> u32 {
    match c {
        HighlightClass::Keyword => 0xc678dd,
        HighlightClass::String => 0x98c379,
        HighlightClass::Number => 0xd19a66,
        HighlightClass::Comment => 0x7f848e,
        HighlightClass::Function => 0x61afef,
        HighlightClass::Type => 0xe5c07b,
        HighlightClass::Property => 0xe06c75,
        HighlightClass::Constant => 0xd19a66,
        HighlightClass::Operator => 0x56b6c2,
        HighlightClass::Punctuation => 0xabb2bf,
        HighlightClass::Variable => 0xdcdfe4,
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
            goal_col: None,
            marked_range: None,
            is_selecting: false,
            highlighter: lang.map(Highlighter::new),
            lang,
            head: head.map(|h| h.map(|t| Arc::new(HeadDoc::new(t)))),
            spans: Vec::new(),
            span_range: 0..0,
            marks: Vec::new(),
            outline,
            history,
            conflicts,
            syntax: lang.map(IncrementalParser::new),
            generation: 0,
            anchor_task: None,
            prompting: false,
            sel_stack: SelectionStack::default(),
            rename: None,
            _subscriptions: subs,
        };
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
                        p.set_result(a, cx);
                    }
                    p.set_cursor(cursor, cx);
                });
                cx.notify();
            });
        }));
    }

    fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    fn reveal(&mut self) {
        let (line, _) = self.buffer.line_col(self.cursor);
        self.scroll.scroll_to_item(line, ScrollStrategy::Top);
    }

    fn move_to(&mut self, offset: usize, keep_goal: bool, cx: &mut Context<Self>) {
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
        let Some(e) = cmd else { return };
        if let Some((off, kind, locate)) = e.intent.clone() {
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
        let Some(lang) = self.lang else { return };
        let text = self.buffer.text();
        let Some(r) = identifier_at(&text, lang, self.cursor) else { return };
        let target = rename_target(&text, lang, self.cursor);
        self.rename =
            Some(RenameSession { old_name: text[r.clone()].to_string(), start: r.start, end: r.end, target, old_text: text });
        self.set_selection(r, cx);
    }

    fn cancel_rename(&mut self, _: &CancelRename, _: &mut Window, _: &mut Context<Self>) {
        self.rename = None;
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

    fn delete_node(&mut self, _: &DeleteNode, _: &mut Window, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        let cmd = delete_anchor(&self.buffer.text(), lang, self.cursor);
        self.apply_command(cmd, cx);
    }

    fn edit(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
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
        self.buffer.replace(range.clone(), text);
        self.cursor = range.start + text.len();
        self.anchor = self.cursor;
        self.goal_col = None;
        self.recompute();
        self.reveal();
        self.schedule_anchors(cx);
        cx.notify();
    }

    fn vertical(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let (off, goal) = self.buffer.move_vertical(self.cursor, delta, self.goal_col);
        self.goal_col = Some(goal);
        if extend {
            self.select_to(off, true, cx);
        } else {
            self.move_to(off, true, cx);
        }
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let sel = self.selection();
        if sel.is_empty() {
            self.move_to(self.buffer.prev_boundary(self.cursor), false, cx);
        } else {
            self.move_to(sel.start, false, cx);
        }
    }
    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let sel = self.selection();
        if sel.is_empty() {
            self.move_to(self.buffer.next_boundary(self.cursor), false, cx);
        } else {
            self.move_to(sel.end, false, cx);
        }
    }
    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1, false, cx);
    }
    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1, false, cx);
    }
    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.buffer.prev_boundary(self.cursor), false, cx);
    }
    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.buffer.next_boundary(self.cursor), false, cx);
    }
    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1, true, cx);
    }
    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1, true, cx);
    }
    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        let (line, _) = self.buffer.line_col(self.cursor);
        self.move_to(self.buffer.offset_at(line, 0), false, cx);
    }
    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let (line, _) = self.buffer.line_col(self.cursor);
        self.move_to(self.buffer.offset_at(line, usize::MAX), false, cx);
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.anchor = 0;
        self.select_to(self.buffer.len(), false, cx);
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        let mut sel = self.selection();
        if sel.is_empty() {
            sel = self.buffer.prev_boundary(self.cursor)..self.cursor;
        }
        if !sel.is_empty() {
            self.edit(sel, "", cx);
        }
    }
    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        let mut sel = self.selection();
        if sel.is_empty() {
            sel = self.cursor..self.buffer.next_boundary(self.cursor);
        }
        if !sel.is_empty() {
            self.edit(sel, "", cx);
        }
    }
    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        let in_rename = self.rename.as_ref().is_some_and(|r| (r.start..=r.end).contains(&self.cursor));
        if in_rename {
            return self.finish_rename(cx);
        }
        self.rename = None;
        self.edit(self.selection(), "\n", cx);
    }
    fn tab(&mut self, _: &Tab, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(self.selection(), "  ", cx);
    }

    fn selected_text(&self) -> Option<String> {
        let sel = self.selection();
        (!sel.is_empty()).then(|| self.buffer.slice(sel))
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
        }
    }
    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
            self.edit(self.selection(), "", cx);
        }
    }
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.buffer.break_undo_group();
            self.edit(self.selection(), &t, cx);
            self.buffer.break_undo_group();
        }
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(off) = self.buffer.undo() {
            self.after_history(off, cx);
        }
    }
    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(off) = self.buffer.redo() {
            self.after_history(off, cx);
        }
    }
    fn after_history(&mut self, off: usize, cx: &mut Context<Self>) {
        self.cursor = off.min(self.buffer.len());
        self.anchor = self.cursor;
        self.goal_col = None;
        // Undo/redo ranges are not tracked: parse from scratch.
        if let Some(syntax) = &mut self.syntax {
            syntax.reset();
        }
        self.recompute();
        self.reveal();
        self.schedule_anchors(cx);
        cx.notify();
    }

    fn save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        self.save_now(cx);
    }

    /// Write the buffer to disk; false (and a message) on failure.
    fn save_now(&mut self, cx: &mut Context<Self>) -> bool {
        let ok = match self.buffer.save() {
            Ok(()) => {
                self.recompute();
                let text = self.buffer.text();
                self.history.update(cx, |p, cx| p.invalidate(&text, cx));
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
                    CloseAction::Stay => {}
                    CloseAction::Proceed => then(window, cx),
                    CloseAction::SaveThenProceed => {
                        if v.save_now(cx) {
                            then(window, cx);
                        }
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

    pub fn name(&self) -> &str {
        &self.name
    }

    // ---- mouse ----

    fn offset_for(&self, line: usize, x: Pixels, adv: Pixels) -> usize {
        let col = ((x - px(TEXT_LEFT)) / adv).round().max(0.) as usize;
        self.buffer.offset_at(line, col)
    }

    fn mouse_down(&mut self, line: usize, adv: Pixels, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        w.focus(&self.focus_handle);
        self.is_selecting = true;
        let off = self.offset_for(line, e.position.x, adv);
        if e.modifiers.shift {
            self.select_to(off, false, cx);
        } else {
            self.move_to(off, false, cx);
        }
    }
    fn mouse_move(&mut self, line: usize, adv: Pixels, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.is_selecting && e.dragging() {
            let off = self.offset_for(line, e.position.x, adv);
            self.select_to(off, false, cx);
        }
    }
    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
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

    fn line_runs(&self, line_start: usize, len: usize) -> Vec<(Range<usize>, HighlightStyle)> {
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
        out
    }

    fn render_line(&self, ix: usize, adv: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.buffer.line(ix);
        let start = self.buffer.offset_at(ix, 0);
        let end = start + text.len();
        let col_of = |off: usize| text[..(off - start).min(text.len())].chars().count();

        let bar = self
            .marks
            .iter()
            .find(|m| m.line == ix)
            .map(|m| match m.kind {
                MarkKind::Added => 0x3fb950,
                MarkKind::Modified => 0xd29922,
                MarkKind::Deleted => 0xf85149,
            });

        let sel = self.selection();
        let mut sel_rect = None;
        if !sel.is_empty() && sel.start <= end && sel.end > start {
            let a = col_of(sel.start.max(start));
            let mut b = col_of(sel.end.min(end));
            if sel.end > end {
                b += 1; // covers the newline
            }
            sel_rect = Some((a, b));
        }
        let cursor_col = (self.cursor >= start && self.cursor <= end).then(|| col_of(self.cursor));

        let runs = self.line_runs(start, text.len());
        let mut row = div()
            .relative()
            .overflow_hidden()
            .flex()
            .flex_row()
            .h(px(LINE_HEIGHT))
            .w_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e, w, cx| this.mouse_down(ix, adv, e, w, cx)),
            )
            .on_mouse_move(cx.listener(move |this, e, _, cx| this.mouse_move(ix, adv, e, cx)))
            .child(div().flex_none().w(px(BAR_W)).h_full().bg(rgb(bar.unwrap_or(0x1e2227))))
            .child(
                div()
                    .flex_none()
                    .w(px(NUM_W))
                    .h_full()
                    .pr_2()
                    .flex()
                    .justify_end()
                    .text_color(rgb(0x636d83))
                    .child(format!("{}", ix + 1)),
            );
        if let Some((a, b)) = sel_rect {
            row = row.child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(TEXT_LEFT) + adv * a as f32)
                    .w(adv * (b - a) as f32)
                    .h(px(LINE_HEIGHT))
                    .bg(rgba(0x3e86ff55)),
            );
        }
        if !text.is_empty() {
            row = row.child(div().flex_none().whitespace_nowrap().child(StyledText::new(text.clone()).with_highlights(runs)));
        }
        if let Some(c) = cursor_col {
            row = row.child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(TEXT_LEFT) + adv * c as f32)
                    .w(px(2.))
                    .h(px(LINE_HEIGHT))
                    .bg(rgb(0x528bff)),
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
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or_else(|| self.selection());
        self.marked_range = None;
        self.edit(range, text, cx);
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
        self.edit(range.clone(), text, cx);
        self.marked_range = (!text.is_empty()).then(|| range.start..range.start + text.len());
        if let Some(sel) = new_selected_utf16 {
            // Offsets are relative to the start of the replaced text.
            let base = range.start;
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_conflicts = !self.conflicts.read(cx).blocks().is_empty();
        let font = gpui::font(FONT);
        let font_id = window.text_system().resolve_font(&font);
        let adv = window
            .text_system()
            .em_advance(font_id, px(FONT_SIZE))
            .unwrap_or(px(8.4));

        let entity: Entity<EditorView> = cx.entity();
        let focus = self.focus_handle.clone();
        let count = self.buffer.line_count();

        div()
            .key_context("Editor")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::start_rename))
            .on_action(cx.listener(Self::cancel_rename))
            .on_action(cx.listener(Self::move_node_up))
            .on_action(cx.listener(Self::move_node_down))
            .on_action(cx.listener(Self::delete_node))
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
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::save))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(0x1e2227))
            .text_color(rgb(0xdcdfe4))
            .font_family(SharedString::from(FONT))
            .text_size(px(FONT_SIZE))
            .line_height(px(LINE_HEIGHT))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .relative()
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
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
                                range
                                    .map(|ix| this.render_line(ix, adv, cx))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(self.scroll.clone())
                        .size_full(),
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
                    .border_color(rgb(0x2c313a))
                    .bg(rgb(0x21252b))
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
                                .border_color(rgb(0x2c313a))
                                .child(self.conflicts.clone()),
                        )
                    })
                    .child(div().flex().flex_col().h(gpui::relative(0.4)).min_h_0().child(self.outline.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .border_t_1()
                            .border_color(rgb(0x2c313a))
                            .child(self.history.clone()),
                    ),
            )
    }
}
