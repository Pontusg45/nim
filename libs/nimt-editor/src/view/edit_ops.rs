use super::*;

impl EditorView {
    // ---- multi-selection editing ----

    /// One edit per selection (ascending), plus the primary's index.
    pub(super) fn plan_each(&self, mut f: impl FnMut(&Buffer, Selection) -> MultiEdit) -> (Vec<MultiEdit>, usize) {
        let s = self.sels();
        (s.all().iter().map(|sel| f(&self.buffer, *sel)).collect(), s.primary_index())
    }

    pub(super) fn edit_each(&mut self, f: impl FnMut(&Buffer, Selection) -> MultiEdit, cx: &mut Context<Self>) {
        let (edits, primary) = self.plan_each(f);
        self.edit_multi(edits, primary, cx);
    }

    /// `edit_multi` for edits whose order may differ from the selections'
    /// (the primary's range was replaced): sorts them, tracking the primary.
    pub(super) fn edit_multi_unordered(&mut self, edits: Vec<MultiEdit>, primary: usize, cx: &mut Context<Self>) {
        let mut tagged: Vec<(MultiEdit, bool)> = edits.into_iter().enumerate().map(|(i, e)| (e, i == primary)).collect();
        tagged.sort_by_key(|(e, _)| (e.range.start, e.range.end));
        let pi = tagged.iter().position(|(_, p)| *p).unwrap_or(0);
        self.edit_multi(tagged.into_iter().map(|(e, _)| e).collect(), pi, cx);
    }

    /// Apply one edit per selection as a single undo step and put the
    /// selections where the edits say. With one edit this is exactly `edit`.
    pub(super) fn edit_multi(&mut self, mut edits: Vec<MultiEdit>, primary: usize, cx: &mut Context<Self>) {
        if self.buffer.is_read_only() {
            return;
        }
        if edits.len() == 1 {
            let e = edits.remove(0);
            if e.range.is_empty() && e.text.is_empty() {
                return;
            }
            self.edit(e.range.clone(), &e.text, cx);
            let len = self.buffer.len();
            self.anchor = (e.range.start + e.anchor_rel).min(len);
            self.cursor = (e.range.start + e.cursor_rel).min(len);
            self.cursor_moved(cx);
            return;
        }
        selections::clamp_overlaps(&mut edits);
        let finals = selections::final_selections(&edits);
        let real: Vec<(Range<usize>, String)> = edits
            .iter()
            .filter(|e| self.buffer.slice(e.range.clone()) != e.text)
            .map(|e| (e.range.clone(), e.text.clone()))
            .collect();
        let next = Selections::from_parts(finals, primary);
        if real.is_empty() {
            self.put_sels(next, cx);
            return;
        }
        self.rename = None;
        self.marked_range = None;
        if let Some(syntax) = &mut self.syntax {
            for (r, text) in real.iter().rev() {
                syntax.edit_points(r.clone(), text, self.buffer.point(r.start), self.buffer.point(r.end));
            }
        }
        let lsp_edits: Vec<(Range<usize>, &str)> = real.iter().map(|(r, t)| (r.clone(), t.as_str())).collect();
        let lsp_events = self.lsp_events(&lsp_edits);
        self.buffer.replace_many(&real);
        self.lsp_edited(lsp_events, &lsp_edits, cx);
        self.completion = None;
        self.set_sels(next);
        self.goal_col = None;
        self.recompute();
        self.refresh_matches();
        self.reveal();
        self.schedule_anchors(cx);
        self.cursor_moved(cx);
        cx.notify();
    }

    pub(super) fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        let pairs = self.rename.is_none();
        self.edit_each(
            |b, s| {
                let mut r = s.range();
                if r.is_empty() {
                    let prev = b.prev_boundary(s.head);
                    let next = b.next_boundary(s.head);
                    r = prev..s.head;
                    if pairs && prev < s.head && next > s.head {
                        let p = b.slice(prev..s.head).chars().next();
                        let n = b.slice(s.head..next).chars().next();
                        if editing::is_empty_pair(p, n) {
                            r = prev..next;
                        }
                    }
                }
                MultiEdit::insert(r, "")
            },
            cx,
        );
    }
    pub(super) fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.edit_each(
            |b, s| MultiEdit::insert(if s.is_empty() { b.word_left(s.head)..s.head } else { s.range() }, ""),
            cx,
        );
    }
    pub(super) fn delete_to_line_start(&mut self, _: &DeleteToLineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.edit_each(
            |b, s| {
                let r = if s.is_empty() {
                    let ls = b.line_start(s.head);
                    let from = if ls == s.head { b.prev_boundary(s.head) } else { ls };
                    from..s.head
                } else {
                    s.range()
                };
                MultiEdit::insert(r, "")
            },
            cx,
        );
    }
    pub(super) fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.edit_each(
            |b, s| MultiEdit::insert(if s.is_empty() { s.head..b.next_boundary(s.head) } else { s.range() }, ""),
            cx,
        );
    }
    pub(super) fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if self.accept_completion(cx) {
            return;
        }
        let in_rename = self.rename.as_ref().is_some_and(|r| (r.start..=r.end).contains(&self.cursor));
        if in_rename {
            return self.finish_rename(cx);
        }
        self.rename = None;
        self.edit_each(
            |b, s| {
                let sel = s.range();
                let ls = b.line_start(sel.start);
                let prefix = b.slice(ls..sel.start);
                let next_end = b.next_boundary(sel.end);
                let next = b.slice(sel.end..next_end).chars().next();
                let (ins, rel) = editing::enter_insert(&prefix, next, b.indent_unit());
                MultiEdit { range: sel, text: ins, anchor_rel: rel, cursor_rel: rel }
            },
            cx,
        );
    }
    pub(super) fn tab(&mut self, _: &Tab, _: &mut Window, cx: &mut Context<Self>) {
        if self.accept_completion(cx) {
            return;
        }
        let unit = self.buffer.indent_unit();
        let multiline = |b: &Buffer, s: &Selection| !s.is_empty() && b.slice(s.range()).contains('\n');
        let sels = self.sels();
        if !sels.all().iter().any(|s| multiline(&self.buffer, s)) {
            return self.edit_each(
                |b, s| {
                    let ls = b.line_start(s.start());
                    MultiEdit::insert(s.range(), &editing::tab_insert(&b.slice(ls..s.start()), unit))
                },
                cx,
            );
        }
        let flags: Vec<bool> = sels.all().iter().map(|s| multiline(&self.buffer, s)).collect();
        let tabs: Vec<String> = sels
            .all()
            .iter()
            .map(|s| editing::tab_insert(&self.buffer.slice(self.buffer.line_start(s.start())..s.start()), unit))
            .collect();
        self.line_edit_each(
            |text, i, s| {
                if flags[i] {
                    editing::indent_lines(text, s.anchor, s.head, unit)
                } else {
                    let p = s.start() + tabs[i].len();
                    Some(editing::TextEdit { range: s.range(), text: tabs[i].clone(), anchor: p, cursor: p })
                }
            },
            cx,
        );
    }
    pub(super) fn dedent(&mut self, _: &Dedent, _: &mut Window, cx: &mut Context<Self>) {
        let unit = self.buffer.indent_unit();
        self.line_edit_each(|text, _, s| editing::dedent_lines(text, s.anchor, s.head, unit), cx);
    }
    pub(super) fn toggle_comment(&mut self, _: &ToggleComment, _: &mut Window, cx: &mut Context<Self>) {
        if self.lang.is_none() {
            return;
        }
        self.line_edit_each(|text, _, s| editing::toggle_comment(text, s.anchor, s.head, "//"), cx);
    }

    /// A line-oriented edit per selection (called in selection order), as
    /// one undo record. Selections sharing a line would collide, so then
    /// only the primary is edited.
    pub(super) fn line_edit_each(&mut self, mut f: impl FnMut(&str, usize, Selection) -> Option<editing::TextEdit>, cx: &mut Context<Self>) {
        let text = self.buffer.text();
        let sels = self.sels();
        let tes: Vec<Option<editing::TextEdit>> = sels.all().iter().enumerate().map(|(i, s)| f(&text, i, *s)).collect();
        if tes.iter().all(Option::is_none) {
            return;
        }
        let edits: Vec<MultiEdit> = sels
            .all()
            .iter()
            .zip(tes)
            .map(|(s, te)| match te {
                Some(te) => MultiEdit {
                    anchor_rel: te.anchor.saturating_sub(te.range.start),
                    cursor_rel: te.cursor.saturating_sub(te.range.start),
                    range: te.range,
                    text: te.text,
                },
                None => MultiEdit::keep(*s, &text[s.range()]),
            })
            .collect();
        let primary = sels.primary_index();
        if edits.len() > 1 && selections::overlapping(&edits) {
            let only = edits.into_iter().nth(primary).unwrap();
            self.set_sels(Selections::single(sels.primary()));
            self.buffer.break_undo_group();
            self.edit_multi(vec![only], 0, cx);
            self.buffer.break_undo_group();
            return;
        }
        self.buffer.break_undo_group();
        self.edit_multi(edits, primary, cx);
        self.buffer.break_undo_group();
    }

    /// Auto-closing pairs and `}` dedent for one typed character. True when
    /// handled.
    pub(super) fn typed_char(&mut self, ch: char, cx: &mut Context<Self>) -> bool {
        let single = self.lang != Some(Language::Rust);
        let unit = self.buffer.indent_unit();
        if self.is_multi() {
            let (smart, primary) = self.plan_each(|b, s| plan_typed(b, s, ch, single, true, unit));
            let (edits, primary) =
                if selections::overlapping(&smart) { self.plan_each(|_, s| MultiEdit::insert(s.range(), &ch.to_string())) } else { (smart, primary) };
            self.edit_multi(edits, primary, cx);
            return true;
        }
        if !self.selection().is_empty() {
            return false;
        }
        let c = self.cursor;
        let prev = self.buffer.slice(self.buffer.prev_boundary(c)..c).chars().next();
        let next = self.buffer.slice(c..self.buffer.next_boundary(c)).chars().next();
        match editing::pair_action(ch, prev, next, single) {
            PairAction::StepOver => {
                self.map_sels(false, false, |b, s, _| b.next_boundary(s.head), cx);
                true
            }
            PairAction::Insert(closer) => {
                let s = format!("{ch}{closer}");
                self.edit_multi(
                    vec![MultiEdit { range: c..c, text: s, anchor_rel: ch.len_utf8(), cursor_rel: ch.len_utf8() }],
                    0,
                    cx,
                );
                true
            }
            PairAction::None => {
                if ch != '}' {
                    return false;
                }
                let ls = self.buffer.line_start(c);
                let before = self.buffer.slice(ls..c);
                let Some(ind) = editing::close_brace_indent(&before, self.buffer.indent_unit()) else {
                    return false;
                };
                let s = format!("{ind}}}");
                self.edit(ls..c, &s, cx);
                true
            }
        }
    }

    /// The non-empty selections' text, one per line.
    pub(super) fn selected_text(&self) -> Option<String> {
        let parts: Vec<String> =
            self.sels().all().iter().filter(|s| !s.is_empty()).map(|s| self.buffer.slice(s.range())).collect();
        (!parts.is_empty()).then(|| parts.join("\n"))
    }
    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
        }
    }
    pub(super) fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
            self.edit_each(|_, s| MultiEdit::insert(s.range(), ""), cx);
        }
    }
    pub(super) fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
            let parts = selections::distribute(&t, self.sels().len());
            let mut parts = parts.into_iter();
            self.buffer.break_undo_group();
            self.edit_each(|_, s| MultiEdit::insert(s.range(), &parts.next().unwrap_or_default()), cx);
            self.buffer.break_undo_group();
        }
    }

    pub(super) fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(offs) = self.buffer.undo_all() {
            self.after_history(offs, cx);
        }
    }
    pub(super) fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(offs) = self.buffer.redo_all() {
            self.after_history(offs, cx);
        }
    }
    /// One caret per edit of the undone/redone record (the last is primary).
    pub(super) fn after_history(&mut self, offs: Vec<usize>, cx: &mut Context<Self>) {
        let len = self.buffer.len();
        let carets: Vec<Selection> = offs.iter().map(|o| Selection::caret((*o).min(len))).collect();
        let last = carets.len().saturating_sub(1);
        self.set_sels(Selections::from_parts(carets, last));
        self.goal_col = None;
        // Undo/redo ranges are not tracked: parse from scratch.
        if let Some(syntax) = &mut self.syntax {
            syntax.reset();
        }
        self.completion = None;
        self.lsp_full(cx);
        self.recompute();
        self.refresh_matches();
        self.reveal();
        self.schedule_anchors(cx);
        cx.notify();
    }
}
