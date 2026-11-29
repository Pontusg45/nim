//! Outline, History and Conflicts side panels (spec §7.2).

use gpui::{div, prelude::*, px, rgb, Context, EventEmitter, MouseButton, SharedString, Window};
use nimt_core::Language;
use crate::theme;
use crate::conflicts::{conflict_blocks, Choice, ConflictBlock};
use crate::history_panel::{AnchorJob, AnchorResult, HistorySource, HistoryState};
use crate::outline::{outline, OutlineItem};
use nimt_store::HistoryOptions;
use crate::timetravel::OpenRevision;
use std::path::Path;


/// Clicked an outline entry: move the cursor to this byte offset.
pub struct JumpTo(pub usize);

pub struct OutlinePanel {
    lang: Option<Language>,
    items: Vec<OutlineItem>,
}

impl EventEmitter<JumpTo> for OutlinePanel {}

impl OutlinePanel {
    pub fn new(lang: Option<Language>) -> Self {
        OutlinePanel { lang, items: Vec::new() }
    }

    pub fn items(&self) -> &[OutlineItem] {
        &self.items
    }

    pub fn lang(&self) -> Option<Language> {
        self.lang
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let items = self.lang.map(|l| outline(text, l)).unwrap_or_default();
        self.set_items(items, cx);
    }

    /// Install items computed elsewhere (e.g. on a background thread).
    pub fn set_items(&mut self, items: Vec<OutlineItem>, cx: &mut Context<Self>) {
        if items != self.items {
            self.items = items;
            cx.notify();
        }
    }
}

/// A scrolling list area: `content` keeps its natural height (rows never
/// shrink to fit) and scrolls inside the remaining space.
pub(crate) fn scroll(id: &'static str, content: gpui::Div) -> gpui::Stateful<gpui::Div> {
    div().id(id).flex().flex_col().flex_1().min_h_0().overflow_y_scroll().child(content)
}

fn header(title: &str) -> gpui::Div {
    div().px_2().py_1().text_color(rgb(theme::p().dim)).child(SharedString::from(title.to_string()))
}

impl Render for OutlinePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().flex_none();
        if self.items.is_empty() {
            list = list.child(div().px_2().text_color(rgb(theme::p().dim)).child("no declarations"));
        }
        for item in &self.items {
            let off = item.offset;
            list = list.child(
                div()
                    .px_2()
                    .pl(px(8. + 12. * item.depth as f32))
                    .flex()
                    .flex_row()
                    .gap_2()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .hover(|s| s.bg(rgb(theme::p().hover)))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |_, _, _, cx| cx.emit(JumpTo(off))))
                    .child(div().text_color(rgb(theme::p().fg)).child(SharedString::from(item.name.clone())))
                    .child(div().text_color(rgb(theme::p().dim)).child(SharedString::from(item.kind.clone()))),
            );
        }
        div().flex().flex_col().flex_1().min_h_0().child(header("OUTLINE")).child(scroll("outline", list))
    }
}

pub struct HistoryPanel {
    source: Option<HistorySource>,
    ignore_format: bool,
    offset: usize,
    state: HistoryState,
}

impl HistoryPanel {
    pub fn new(file: &Path) -> Self {
        let source = HistorySource::open(file);
        let state = HistoryState::Unavailable(if source.is_some() { "no history" } else { "not in a nimt repo" }.into());
        HistoryPanel { source, ignore_format: false, offset: 0, state }
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.source {
            s.set_text(text);
            self.refresh(cx);
        }
    }

    /// See `HistorySource::job`. `None`: no repo, or HEAD could not be read.
    pub fn job(&mut self, cx: &mut Context<Self>) -> Option<AnchorJob> {
        match self.source.as_mut()?.job() {
            Ok(j) => Some(j),
            Err(_) => {
                self.refresh(cx);
                None
            }
        }
    }

    /// Install the result of `AnchorJob::run`.
    pub fn set_result(&mut self, res: AnchorResult, text: std::sync::Arc<str>, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.source {
            s.set_result(res, text);
            self.refresh(cx);
        }
    }

    /// After a save: HEAD may have moved since history was cached.
    pub fn invalidate(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.source {
            s.invalidate();
        }
        self.set_text(text, cx);
    }

    /// See `HistorySource::record_intent`.
    pub fn record_intent(&mut self, text: &str, offset: usize, kind: &str, locate: nimt_store::Locate) -> bool {
        self.source.as_mut().is_some_and(|s| s.record_intent(text, offset, kind, locate))
    }

    /// Working anchors (see `HistorySource::working`).
    pub fn working(&self) -> Option<&(nimt_store::FileAnchors, std::collections::HashSet<nimt_diff::anchor::NodeId>)> {
        self.source.as_ref().and_then(|s| s.working())
    }

    /// The text `working` was computed for.
    pub fn working_text(&self) -> Option<std::sync::Arc<str>> {
        self.source.as_ref().and_then(|s| s.working_text())
    }

    /// Turn the panel into a static note (read-only snapshot tabs).
    pub fn disable(&mut self, why: &str) {
        self.source = None;
        self.state = HistoryState::Unavailable(why.into());
    }

    pub fn state(&self) -> &HistoryState {
        &self.state
    }

    pub fn ignore_format(&self) -> bool {
        self.ignore_format
    }

    pub fn toggle_ignore_format(&mut self, cx: &mut Context<Self>) {
        self.ignore_format = !self.ignore_format;
        self.refresh(cx);
        cx.notify();
    }

    pub fn set_cursor(&mut self, offset: usize, cx: &mut Context<Self>) {
        if offset != self.offset {
            self.offset = offset;
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &mut self.source else { return };
        let state = s.at(self.offset, HistoryOptions { ignore_format: self.ignore_format });
        if state != self.state {
            if std::env::var_os("NIMT_EDITOR_TRACE").is_some() {
                eprintln!("history: offset {} {state:?}", self.offset);
            }
            self.state = state;
            cx.notify();
        }
    }
}

impl EventEmitter<OpenRevision> for HistoryPanel {}

impl Render for HistoryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toggle = div()
            .px_2()
            .text_color(rgb(if self.ignore_format { theme::p().accent } else { theme::p().dim }))
            .hover(|s| s.text_color(rgb(theme::p().fg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.toggle_ignore_format(cx)),
            )
            .child(if self.ignore_format { "[x] ignore format" } else { "[ ] ignore format" });
        let mut body = div().flex().flex_col().flex_none().px_2();
        let note = |t: String| div().text_color(rgb(theme::p().dim)).child(SharedString::from(t));
        match &self.state {
            HistoryState::Unavailable(why) => body = body.child(note(why.clone())),
            HistoryState::NoAnchor => body = body.child(note("cursor is outside any statement".into())),
            HistoryState::Uncommitted { label } => {
                body = body.child(div().text_color(rgb(theme::p().fg)).child(SharedString::from(label.clone())));
                body = body.child(note("not committed yet".into()));
            }
            HistoryState::Anchor { label, id, rows } => {
                let id = *id;
                body = body.child(div().pb_1().text_color(rgb(theme::p().fg)).child(SharedString::from(label.clone())));
                for r in rows {
                    let hash = r.hash;
                    let mut row = div()
                        .pb_1()
                        .flex()
                        .flex_col()
                        .hover(|s| s.bg(rgb(theme::p().hover)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |_, _, _, cx| cx.emit(OpenRevision { change: hash, anchor: Some(id) })),
                        )
                        .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(div().text_color(rgb(theme::p().yellow)).child(SharedString::from(r.change.clone())))
                            .child(div().text_color(rgb(theme::p().dim)).child(SharedString::from(r.author.clone())))
                            .child(div().text_color(rgb(theme::p().fg)).child(SharedString::from(r.message.clone()))),
                    );
                    for d in &r.details {
                        row = row.child(
                            div().pl_2().whitespace_nowrap().overflow_hidden().text_color(rgb(theme::p().dim)).child(SharedString::from(d.clone())),
                        );
                    }
                    body = body.child(row);
                }
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(div().flex().flex_row().justify_between().child(header("HISTORY")).child(toggle))
            .child(scroll("history", body))
    }
}

/// Clicked a resolution button: replace conflict block `index` with `choice`.
pub struct Resolve {
    pub index: usize,
    pub choice: Choice,
}

/// Conflict blocks of the buffer, side by side, with pick buttons (spec §7.2
/// ConflictView). Hand edits are just typing in the buffer.
pub struct ConflictPanel {
    blocks: Vec<ConflictBlock>,
}

impl EventEmitter<JumpTo> for ConflictPanel {}
impl EventEmitter<Resolve> for ConflictPanel {}

impl ConflictPanel {
    pub fn new() -> Self {
        ConflictPanel { blocks: Vec::new() }
    }

    pub fn blocks(&self) -> &[ConflictBlock] {
        &self.blocks
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let blocks = conflict_blocks(text);
        if blocks != self.blocks {
            if std::env::var_os("NIMT_EDITOR_TRACE").is_some() {
                let lines: Vec<usize> = blocks.iter().map(|b| b.line + 1).collect();
                eprintln!("conflicts: {} block(s) at lines {lines:?}", blocks.len());
            }
            self.blocks = blocks;
            cx.notify();
        }
    }
}

impl Default for ConflictPanel {
    fn default() -> Self {
        Self::new()
    }
}

fn side_column(title: &str, text: &str) -> gpui::Div {
    let mut col = div().flex().flex_col().flex_1().min_w_0().overflow_hidden();
    col = col.child(div().text_color(rgb(theme::p().dim)).child(SharedString::from(title.to_string())));
    let body = if text.is_empty() { "(nothing)".to_string() } else { text.trim_end_matches('\n').to_string() };
    for line in body.lines() {
        col = col.child(div().whitespace_nowrap().text_color(rgb(theme::p().fg)).child(SharedString::from(line.to_string())));
    }
    col
}

impl Render for ConflictPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().flex_none().px_2();
        for (i, b) in self.blocks.iter().enumerate() {
            let start = b.range.start;
            let button = |label: &'static str, choice: Choice| {
                div()
                    .px_1()
                    .border_1()
                    .border_color(rgb(theme::p().border))
                    .text_color(rgb(theme::p().accent))
                    .hover(|s| s.bg(rgb(theme::p().hover)))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |_, _, _, cx| cx.emit(Resolve { index: i, choice })))
                    .child(label)
            };
            let title = div()
                .text_color(rgb(theme::p().red))
                .hover(|s| s.text_color(rgb(theme::p().fg)))
                .on_mouse_down(MouseButton::Left, cx.listener(move |_, _, _, cx| cx.emit(JumpTo(start))))
                .child(SharedString::from(format!("line {}", b.line + 1)));
            list = list.child(
                div()
                    .pb_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(title)
                    .child(div().flex().flex_row().gap_2().child(side_column("ours", &b.ours)).child(side_column("theirs", &b.theirs)))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_1()
                            .child(button("ours", Choice::Ours))
                            .child(button("theirs", Choice::Theirs))
                            .child(button("both", Choice::Both))
                            .when(b.base.is_some(), |d| d.child(button("base", Choice::Base))),
                    ),
            );
        }
        let n = self.blocks.len();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(header(&format!("CONFLICTS ({n})")))
            .child(scroll("conflicts", list))
    }
}
