use super::*;

impl EditorView {
    pub(super) fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    /// Every selection, sorted and merged, with the primary marked.
    pub(super) fn sels(&self) -> Selections {
        let mut v = self.others.clone();
        v.push(Selection::new(self.anchor, self.cursor));
        let p = v.len() - 1;
        Selections::from_parts(v, p)
    }

    pub(super) fn set_sels(&mut self, s: Selections) {
        let p = s.primary();
        self.anchor = p.anchor.min(self.buffer.len());
        self.cursor = p.head.min(self.buffer.len());
        let pi = s.primary_index();
        self.others = s.all().iter().enumerate().filter(|(i, _)| *i != pi).map(|(_, x)| *x).collect();
    }

    pub(super) fn is_multi(&self) -> bool {
        !self.others.is_empty()
    }

    /// Merge selections that ran into each other (after a drag).
    pub(super) fn normalize_sels(&mut self) {
        if self.is_multi() {
            let s = self.sels();
            self.set_sels(s);
        }
    }

    /// Replace every selection by `f(buffer, selection, primary)`; movement
    /// only (no text change).
    pub(super) fn map_sels(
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
    pub(super) fn put_sels(&mut self, s: Selections, cx: &mut Context<Self>) {
        self.buffer.break_undo_group();
        self.set_sels(s);
        self.goal_col = None;
        self.marked_range = None;
        self.reveal();
        self.cursor_moved(cx);
        cx.notify();
    }

    pub(super) fn reveal(&mut self) {
        self.sync_wrap();
        let (row, _) = self.visual_pos(self.cursor);
        self.scroll.scroll_to_item(row, ScrollStrategy::Top);
    }

    pub(super) fn move_to(&mut self, offset: usize, keep_goal: bool, cx: &mut Context<Self>) {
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

    pub(super) fn select_to(&mut self, offset: usize, keep_goal: bool, cx: &mut Context<Self>) {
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
    pub(super) fn set_selection(&mut self, r: Range<usize>, cx: &mut Context<Self>) {
        self.others.clear();
        self.buffer.break_undo_group();
        self.anchor = r.start;
        self.cursor = r.end;
        self.goal_col = None;
        self.reveal();
        self.cursor_moved(cx);
        cx.notify();
    }

    pub(super) fn expand_selection(&mut self, _: &ExpandSelection, _: &mut Window, cx: &mut Context<Self>) {
        let sel = self.selection();
        let Some(tree) = self.syntax.as_ref().and_then(|s| s.tree()) else { return };
        if let Some(r) = self.sel_stack.expand(tree, sel) {
            self.set_selection(r, cx);
        }
    }

    pub(super) fn shrink_selection(&mut self, _: &ShrinkSelection, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(r) = self.sel_stack.shrink(self.selection()) {
            self.set_selection(r, cx);
        }
    }
}
