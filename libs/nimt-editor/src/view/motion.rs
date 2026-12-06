use super::*;

impl EditorView {
    pub(super) fn edit(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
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

    pub(super) fn vertical(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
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
    pub(super) fn mv(&mut self, extend: bool, f: impl Fn(&Buffer, usize) -> usize, cx: &mut Context<Self>) {
        self.map_sels(false, extend, |b, s, _| f(b, s.head), cx);
    }

    pub(super) fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.map_sels(false, false, |b, s, _| if s.is_empty() { b.prev_boundary(s.head) } else { s.start() }, cx);
    }
    pub(super) fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.map_sels(false, false, |b, s, _| if s.is_empty() { b.next_boundary(s.head) } else { s.end() }, cx);
    }
    pub(super) fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.completion_nav(-1, cx) {
            return;
        }
        self.vertical(-1, false, cx);
    }
    pub(super) fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.completion_nav(1, cx) {
            return;
        }
        self.vertical(1, false, cx);
    }
    pub(super) fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, h| b.prev_boundary(h), cx);
    }
    pub(super) fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, h| b.next_boundary(h), cx);
    }
    pub(super) fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1, true, cx);
    }
    pub(super) fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1, true, cx);
    }
    pub(super) fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.sync_wrap();
        if self.wrap_active {
            let w = self.wrap.clone();
            self.mv(false, |b, h| wrap_home(&w, b, h), cx);
        } else {
            self.mv(false, |b, h| b.line_start(h), cx);
        }
    }
    pub(super) fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.sync_wrap();
        if self.wrap_active {
            let w = self.wrap.clone();
            self.mv(false, |b, h| wrap_end(&w, b, h), cx);
        } else {
            self.mv(false, |b, h| b.line_end(h), cx);
        }
    }
    pub(super) fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(false, |b, h| b.word_left(h), cx);
    }
    pub(super) fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(false, |b, h| b.word_right(h), cx);
    }
    pub(super) fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, h| b.word_left(h), cx);
    }
    pub(super) fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, h| b.word_right(h), cx);
    }
    pub(super) fn line_start(&mut self, _: &LineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(false, |b, h| b.smart_line_start(h), cx);
    }
    pub(super) fn line_end(&mut self, _: &LineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(false, |b, h| b.line_end(h), cx);
    }
    pub(super) fn select_line_start(&mut self, _: &SelectLineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, h| b.smart_line_start(h), cx);
    }
    pub(super) fn select_line_end(&mut self, _: &SelectLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, h| b.line_end(h), cx);
    }
    pub(super) fn doc_start(&mut self, _: &DocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(false, |_, _| 0, cx);
    }
    pub(super) fn doc_end(&mut self, _: &DocEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(false, |b, _| b.len(), cx);
    }
    pub(super) fn select_doc_start(&mut self, _: &SelectDocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |_, _| 0, cx);
    }
    pub(super) fn select_doc_end(&mut self, _: &SelectDocEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.mv(true, |b, _| b.len(), cx);
    }
    /// Lines per page: the viewport height from the last layout.
    pub(super) fn page_lines(&self) -> isize {
        let size = self.scroll.0.borrow().last_item_size.map(|s| s.item.height / px(line_height()));
        size.map_or(30, |n| (n as isize - 1).max(1))
    }
    pub(super) fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-self.page_lines(), false, cx);
    }
    pub(super) fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(self.page_lines(), false, cx);
    }
    pub(super) fn select_page_up(&mut self, _: &SelectPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-self.page_lines(), true, cx);
    }
    pub(super) fn select_page_down(&mut self, _: &SelectPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(self.page_lines(), true, cx);
    }
    pub(super) fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.others.clear();
        self.anchor = 0;
        self.select_to(self.buffer.len(), false, cx);
    }
}
