//! Outline and History side panels (spec §7.2).

use gpui::{div, prelude::*, px, rgb, Context, EventEmitter, MouseButton, SharedString, Window};
use nimt_core::Language;
use crate::history_panel::{HistorySource, HistoryState};
use crate::outline::{outline, OutlineItem};
use nimt_store::HistoryOptions;
use std::path::Path;

const DIM: u32 = 0x7f848e;
const FG: u32 = 0xdcdfe4;
const ACCENT: u32 = 0x61afef;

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

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let items = self.lang.map(|l| outline(text, l)).unwrap_or_default();
        if items != self.items {
            self.items = items;
            cx.notify();
        }
    }
}

fn header(title: &str) -> gpui::Div {
    div().px_2().py_1().text_color(rgb(DIM)).child(SharedString::from(title.to_string()))
}

impl Render for OutlinePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().id("outline").flex().flex_col().flex_1().overflow_y_scroll();
        if self.items.is_empty() {
            list = list.child(div().px_2().text_color(rgb(DIM)).child("no declarations"));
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
                    .hover(|s| s.bg(rgb(0x2c313a)))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |_, _, _, cx| cx.emit(JumpTo(off))))
                    .child(div().text_color(rgb(FG)).child(SharedString::from(item.name.clone())))
                    .child(div().text_color(rgb(DIM)).child(SharedString::from(item.kind.clone()))),
            );
        }
        div().flex().flex_col().flex_1().min_h_0().child(header("OUTLINE")).child(list)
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

    /// After a save: HEAD may have moved since history was cached.
    pub fn invalidate(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.source {
            s.invalidate();
        }
        self.set_text(text, cx);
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

impl Render for HistoryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toggle = div()
            .px_2()
            .text_color(rgb(if self.ignore_format { ACCENT } else { DIM }))
            .hover(|s| s.text_color(rgb(FG)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.toggle_ignore_format(cx)),
            )
            .child(if self.ignore_format { "[x] ignore format" } else { "[ ] ignore format" });
        let mut body = div().id("history").flex().flex_col().flex_1().overflow_y_scroll().px_2();
        let note = |t: String| div().text_color(rgb(DIM)).child(SharedString::from(t));
        match &self.state {
            HistoryState::Unavailable(why) => body = body.child(note(why.clone())),
            HistoryState::NoAnchor => body = body.child(note("cursor is outside any statement".into())),
            HistoryState::Uncommitted { label } => {
                body = body.child(div().text_color(rgb(FG)).child(SharedString::from(label.clone())));
                body = body.child(note("not committed yet".into()));
            }
            HistoryState::Anchor { label, rows } => {
                body = body.child(div().pb_1().text_color(rgb(FG)).child(SharedString::from(label.clone())));
                for r in rows {
                    let mut row = div().pb_1().flex().flex_col().child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(div().text_color(rgb(0xe5c07b)).child(SharedString::from(r.change.clone())))
                            .child(div().text_color(rgb(DIM)).child(SharedString::from(r.author.clone())))
                            .child(div().text_color(rgb(FG)).child(SharedString::from(r.message.clone()))),
                    );
                    for d in &r.details {
                        row = row.child(
                            div().pl_2().whitespace_nowrap().overflow_hidden().text_color(rgb(DIM)).child(SharedString::from(d.clone())),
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
            .child(body)
    }
}
