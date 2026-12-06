use super::*;

impl EditorView {
    // ---- mouse ----

    pub(super) fn offset_for(&self, g: &RowGeom, x: Pixels, adv: Pixels) -> usize {
        let col = ((x - px(self.text_left())) / adv).round().max(0.) as usize;
        let text = self.buffer.line(g.line);
        self.buffer.offset_at(g.line, 0) + wrap::offset_in_row(&text, &g.seg, g.indent, col, g.last, 1)
    }

    pub(super) fn mouse_down(&mut self, g: &RowGeom, adv: Pixels, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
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
    pub(super) fn mouse_move(&mut self, g: &RowGeom, adv: Pixels, e: &MouseMoveEvent, cx: &mut Context<Self>) {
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
    pub(super) fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
        self.drag_unit = None;
        self.normalize_sels();
    }
}
