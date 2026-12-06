use super::*;

impl EditorView {
    // ---- utf16 ----

    pub(super) fn off_from_utf16(&self, off: usize) -> usize {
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
    pub(super) fn off_to_utf16(&self, off: usize) -> usize {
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
    pub(super) fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.off_from_utf16(r.start)..self.off_from_utf16(r.end)
    }
    pub(super) fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.off_to_utf16(r.start)..self.off_to_utf16(r.end)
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
        if range_utf16.is_none() && self.marked_range.is_none() && self.rename.is_none() {
            let mut it = text.chars();
            if let (Some(ch), None) = (it.next(), it.next()) {
                if self.typed_char(ch, cx) {
                    return;
                }
            }
        }
        let committing = self.marked_range.is_some();
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or_else(|| self.selection());
        self.marked_range = None;
        if !self.is_multi() {
            return self.edit(range, text, cx);
        }
        // The explicit / marked range belongs to the primary; the others
        // take the text too unless this is a bare ranged replacement.
        let replace_others = range_utf16.is_none() || committing;
        let (mut edits, pi) = self.plan_each(|b, s| {
            if replace_others {
                MultiEdit::insert(s.range(), text)
            } else {
                MultiEdit::keep(s, &b.slice(s.range()))
            }
        });
        edits[pi] = MultiEdit::insert(range, text);
        self.edit_multi_unordered(edits, pi, cx);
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
        if self.is_multi() {
            // Composition shows at the primary only; the others wait for the commit.
            let (mut edits, pi) = self.plan_each(|b, s| MultiEdit::keep(s, &b.slice(s.range())));
            edits[pi] = MultiEdit::insert(range.clone(), text);
            self.edit_multi_unordered(edits, pi, cx);
        } else {
            self.edit(range.clone(), text, cx);
        }
        // The primary's caret sits right after the inserted text.
        let base = self.cursor.saturating_sub(text.len());
        self.marked_range = (!text.is_empty()).then(|| base..base + text.len());
        if let Some(sel) = new_selected_utf16 {
            // Offsets are relative to the start of the replaced text.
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
