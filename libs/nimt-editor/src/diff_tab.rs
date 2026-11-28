//! The diff tab's view: two columns (old | new) in one list so they scroll
//! together; clicking a right-hand line jumps to it in the live buffer.

use crate::diffview::{fold, jump_target, DiffData, Item, Row, RowKind, Side};
use crate::theme;
use gpui::{
    div, prelude::*, px, rgb, rgba, uniform_list, Context, EventEmitter, IntoElement, MouseButton, Render,
    SharedString, UniformListScrollHandle, Window,
};
use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

/// Clicked a right-hand line (0-based).
pub struct JumpToLine(pub usize);

const CONTEXT: usize = 3;

pub struct DiffView {
    data: Arc<DiffData>,
    items: Vec<Item>,
    expanded: HashSet<usize>,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<JumpToLine> for DiffView {}

fn tint(color: u32, alpha: u8) -> gpui::Rgba {
    rgba((color << 8) | alpha as u32)
}

impl DiffView {
    pub fn new(data: DiffData) -> Self {
        let mut v = DiffView {
            data: Arc::new(data),
            items: Vec::new(),
            expanded: HashSet::new(),
            scroll: UniformListScrollHandle::new(),
        };
        v.refold();
        v
    }

    pub fn data(&self) -> &DiffData {
        &self.data
    }

    fn refold(&mut self) {
        self.items = fold(&self.data.rows, CONTEXT, &self.expanded);
    }

    fn text(lines: &[String], side: &Option<Side>) -> (String, Vec<Range<usize>>) {
        match side {
            Some(s) => (lines.get(s.line).cloned().unwrap_or_default(), s.hl.clone()),
            None => (String::new(), Vec::new()),
        }
    }

    /// One column cell of a row.
    fn cell(lines: &[String], side: &Option<Side>, note: &Option<String>, bg: Option<gpui::Rgba>, hl: gpui::Rgba, dim: bool) -> gpui::Div {
        let (text, ranges) = Self::text(lines, side);
        let color = if dim { theme::p().dim } else { theme::p().fg };
        let mut line = div().flex().flex_row().whitespace_nowrap().text_color(rgb(color));
        let mut pos = 0;
        let seg = |s: &str| SharedString::from(s.replace('\t', "    "));
        for r in ranges {
            if r.start < pos || r.end > text.len() || !text.is_char_boundary(r.start) || !text.is_char_boundary(r.end) {
                continue;
            }
            if r.start > pos {
                line = line.child(div().child(seg(&text[pos..r.start])));
            }
            line = line.child(div().bg(hl).child(seg(&text[r.clone()])));
            pos = r.end;
        }
        if pos < text.len() {
            line = line.child(div().child(seg(&text[pos..])));
        }
        let num = side.as_ref().map(|s| (s.line + 1).to_string()).unwrap_or_default();
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_row()
            .overflow_hidden()
            .when_some(bg, |d, b| d.bg(b))
            .child(
                div().flex_none().w(px(44.)).pr_2().flex().justify_end().text_color(rgb(theme::p().gutter_text)).child(SharedString::from(num)),
            )
            .child(line)
            .children(note.clone().map(|n| {
                div().flex_none().pl_3().text_color(rgb(theme::p().accent)).child(SharedString::from(n))
            }))
    }

    fn render_row(&self, ix: usize, row: &Row, cx: &mut Context<Self>) -> gpui::AnyElement {
        let p = theme::p();
        let (lbg, rbg, hl) = match row.kind {
            RowKind::Unchanged => (None, None, tint(p.fg, 0)),
            RowKind::Updated => (Some(tint(p.modified, 0x22)), Some(tint(p.modified, 0x22)), tint(p.modified, 0x66)),
            RowKind::Format => (None, None, tint(p.dim, 0x33)),
            RowKind::Inserted => (None, Some(tint(p.added, 0x28)), tint(p.added, 0x66)),
            RowKind::Deleted => (Some(tint(p.deleted, 0x28)), None, tint(p.deleted, 0x66)),
            RowKind::Moved => (Some(tint(p.accent, 0x22)), Some(tint(p.accent, 0x22)), tint(p.accent, 0x55)),
        };
        // Colour the old side's highlights red and the new side's green on updates.
        let (lhl, rhl) = if row.kind == RowKind::Updated {
            (tint(p.deleted, 0x66), tint(p.added, 0x66))
        } else {
            (hl, hl)
        };
        let dim = row.kind == RowKind::Format;
        let target = jump_target(&self.data.rows, ix);
        div()
            .id(("diffrow", ix))
            .flex()
            .flex_row()
            .w_full()
            .h(px(20.))
            .child(Self::cell(&self.data.old, &row.left, &row.left_note, lbg, lhl, dim).when_some(target, |d, l| {
                d.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |_, _, _, cx| cx.emit(JumpToLine(l))))
            }))
            .child(div().flex_none().w(px(1.)).h_full().bg(rgb(p.line)))
            .child(
                Self::cell(&self.data.new, &row.right, &row.right_note, rbg, rhl, dim)
                    .cursor_pointer()
                    .when_some(target, |d, l| {
                        d.on_mouse_down(MouseButton::Left, cx.listener(move |_, _, _, cx| cx.emit(JumpToLine(l))))
                    }),
            )
            .into_any_element()
    }
}

impl Render for DiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::p();
        let count = self.items.len();
        let changed = self.data.rows.iter().filter(|r| r.kind != RowKind::Unchanged).count();
        let head = format!(
            "{}  \u{b7}  {} changed line(s){}",
            self.data.title,
            changed,
            if self.data.structural { "" } else { "  \u{b7}  line diff" }
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.bg))
            .text_color(rgb(p.fg))
            .child(
                div()
                    .flex_none()
                    .h(px(26.))
                    .px_2()
                    .flex()
                    .items_center()
                    .bg(rgb(p.banner_bg))
                    .border_b_1()
                    .border_color(rgb(p.banner_border))
                    .text_size(px(12.))
                    .child(SharedString::from(head)),
            )
            .child(
                uniform_list(
                    "diff-rows",
                    count,
                    cx.processor(move |this, range: Range<usize>, _w, cx| {
                        range
                            .map(|i| match this.items[i].clone() {
                                Item::Row(r) => {
                                    let row = this.data.rows[r].clone();
                                    this.render_row(r, &row, cx)
                                }
                                Item::Fold { start, len } => div()
                                    .id(("difffold", start))
                                    .w_full()
                                    .h(px(20.))
                                    .px_2()
                                    .flex()
                                    .items_center()
                                    .bg(rgb(theme::p().panel))
                                    .text_color(rgb(theme::p().dim))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(theme::p().hover)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.expanded.insert(start);
                                            this.refold();
                                            cx.notify();
                                        }),
                                    )
                                    .child(SharedString::from(format!("\u{2026} {len} unchanged lines")))
                                    .into_any_element(),
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(self.scroll.clone())
                .flex_1()
                .min_h_0()
                .w_full()
                .font_family(SharedString::from("Menlo"))
                .text_size(px(13.))
                .line_height(px(20.)),
            )
    }
}
