use super::*;

impl EditorView {
    /// Columns that fit the text area (0: unknown, do not wrap).
    pub(super) fn wrap_cols(&self) -> usize {
        let w = self.view_w.get();
        if self.adv_px <= 0. || w <= 0. {
            return 0;
        }
        ((w - self.text_left() - 8.) / self.adv_px).floor().max(1.) as usize
    }

    /// Bring the wrap model up to date with the buffer and the view width;
    /// sets `wrap_active`. Unchanged lines keep their rows (see `WrapMap`).
    pub(super) fn sync_wrap(&mut self) {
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
    pub(super) fn visual_pos(&self, offset: usize) -> (usize, usize) {
        let off = offset.min(self.buffer.len());
        let (line, col) = self.buffer.line_col(off);
        if !self.wrap_active || line >= self.wrap.line_count() {
            return (line, col);
        }
        let text = self.buffer.line(line);
        let ls = self.buffer.offset_at(line, 0);
        self.wrap.to_visual(line, &text, (off - ls).min(text.len()))
    }

    pub(super) fn toggle_soft_wrap(&mut self, _: &ToggleSoftWrap, _: &mut Window, cx: &mut Context<Self>) {
        settings::set_soft_wrap(!settings::soft_wrap());
        self.goal_col = None;
        self.reveal();
        cx.notify();
    }
}
