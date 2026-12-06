use super::*;

impl EditorView {
    // ---- navigation and status for the workspace ----

    pub fn goto_line_col(&mut self, line: usize, col: Option<usize>, cx: &mut Context<Self>) {
        let l = line.saturating_sub(1).min(self.buffer.line_count().saturating_sub(1));
        let off = self.buffer.offset_at(l, col.map_or(0, |c| c.saturating_sub(1)));
        self.move_to(off, false, cx);
    }

    /// Jump to the live line for a diff row's right-hand line (1-based
    /// `line`): through the statement `node` when it is still in the buffer,
    /// else the nearest line.
    pub fn goto_diff_line(&mut self, line: usize, node: Option<(nimt_diff::anchor::NodeId, usize)>, cx: &mut Context<Self>) {
        let l = {
            let h = self.history.read(cx);
            let live = match (h.working(), h.working_text()) {
                (Some((fa, _)), Some(t)) => Some((fa, t)),
                _ => None,
            };
            crate::diffview::map_line_to_live(
                node,
                line.saturating_sub(1),
                live.as_ref().map(|(fa, t)| (*fa, &**t)),
                self.buffer.line_count(),
            )
        };
        self.goto_line_col(l + 1, None, cx);
    }

    pub fn goto_offset(&mut self, off: usize, cx: &mut Context<Self>) {
        self.move_to(off.min(self.buffer.len()), false, cx);
    }

    pub fn line_count(&self) -> usize {
        self.buffer.line_count()
    }

    /// First visible line (for session persistence).
    pub fn scroll_line(&self) -> usize {
        let row = self.scroll_row();
        if self.wrap_active { self.wrap.locate(row).0 } else { row }
    }

    /// First visible list item: a visual row when wrapping.
    pub(super) fn scroll_row(&self) -> usize {
        let st = self.scroll.0.borrow();
        st.deferred_scroll_to_item
            .as_ref()
            .map(|d| d.item_index)
            .unwrap_or_else(|| st.base_handle.logical_scroll_top().0)
    }

    /// Put the cursor at `offset` and the viewport's top at `line`.
    pub fn restore_position(&mut self, offset: usize, line: usize, cx: &mut Context<Self>) {
        self.goto_offset(offset, cx);
        let line = line.min(self.buffer.line_count().saturating_sub(1));
        self.sync_wrap();
        if self.wrap_active {
            self.scroll.scroll_to_item(self.wrap.first_row(line), ScrollStrategy::Top);
        } else {
            if settings::soft_wrap() {
                self.pending_line = Some(line);
            }
            self.scroll.scroll_to_item(line, ScrollStrategy::Top);
        }
        cx.notify();
    }

    pub fn outline_items(&self, cx: &App) -> Vec<crate::outline::OutlineItem> {
        self.outline.read(cx).items().to_vec()
    }

    /// Start offsets of the conflict blocks in the buffer, in order.
    pub fn conflict_offsets(&self, cx: &App) -> Vec<usize> {
        self.conflicts.read(cx).blocks().iter().map(|b| b.range.start).collect()
    }

    pub fn status(&self, cx: &App) -> ViewStatus {
        let (line, col) = self.buffer.line_col(self.cursor);
        let sel = self.selection();
        let selected = self.buffer.char_count(sel);
        let blocks = self.conflicts.read(cx).blocks();
        let lsp = self.lsp_status(cx);
        ViewStatus {
            cursor: status::cursor_text(line, col, selected),
            language: status::language_name(self.lang),
            indent: status::indent_label(self.buffer.indent_unit()),
            conflicts: blocks.len(),
            first_conflict: blocks.first().map(|b| b.range.start),
            note: self.note.clone().or_else(settings::note),
            lsp: lsp.0,
            diagnostics: lsp.1,
        }
    }

    pub fn set_changes(&mut self, panel: Entity<ChangesPanel>) {
        self.changes = Some(panel);
    }
}
