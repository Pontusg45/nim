use super::*;

impl EditorView {
    // ---- multi-cursor commands ----

    /// The primary's text, or the word under it (selecting that word first).
    /// None when there is nothing to search for.
    pub(super) fn needle(&mut self, cx: &mut Context<Self>) -> Option<String> {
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

    pub(super) fn add_next_occurrence(&mut self, _: &AddNextOccurrence, _: &mut Window, cx: &mut Context<Self>) {
        let Some(needle) = self.needle(cx) else { return };
        let matches = find::find_all(&self.buffer.text(), &needle, true);
        let sels = self.sels();
        if let Some(r) = selections::next_occurrence(&matches, &sels) {
            self.put_sels(sels.add(Selection::new(r.start, r.end)), cx);
        }
    }

    pub(super) fn select_all_occurrences(&mut self, _: &SelectAllOccurrences, _: &mut Window, cx: &mut Context<Self>) {
        let Some(needle) = self.needle(cx) else { return };
        let matches = find::find_all(&self.buffer.text(), &needle, true);
        if let Some(s) = selections::select_occurrences(&matches, &self.selection()) {
            self.put_sels(s, cx);
        }
    }

    pub(super) fn add_cursor_vertical(&mut self, delta: isize, cx: &mut Context<Self>) {
        let (off, goal) = self.buffer.move_vertical(self.cursor, delta, self.goal_col);
        if self.buffer.line_col(off).0 == self.buffer.line_col(self.cursor).0 {
            return;
        }
        let sels = self.sels().add(Selection::caret(off));
        self.put_sels(sels, cx);
        self.goal_col = Some(goal);
    }
    pub(super) fn add_cursor_above(&mut self, _: &AddCursorAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.add_cursor_vertical(-1, cx);
    }
    pub(super) fn add_cursor_below(&mut self, _: &AddCursorBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.add_cursor_vertical(1, cx);
    }
}
