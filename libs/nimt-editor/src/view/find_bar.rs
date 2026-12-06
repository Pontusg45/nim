use super::*;

impl EditorView {
    // ---- find / replace ----

    pub(super) fn refresh_matches(&mut self) {
        if self.find.is_none() {
            return;
        }
        let text = self.buffer.text();
        if let Some(f) = &mut self.find {
            f.matches = find::find_all(&text, &f.query, f.case_sensitive);
        }
    }

    /// Select the match after (`forward`) or before the selection.
    pub(super) fn find_jump(&mut self, forward: bool, cx: &mut Context<Self>) {
        let sel = self.selection();
        let from = if forward { sel.end } else { sel.start };
        let Some(f) = &self.find else { return };
        if let Some(ix) = find::step(&f.matches, from, forward) {
            let r = f.matches[ix].clone();
            self.set_selection(r, cx);
        }
        cx.notify();
    }

    pub(super) fn open_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let sel = self.selection();
        let seed = (!sel.is_empty()).then(|| self.buffer.slice(sel.clone())).filter(|t| !t.contains('\n'));
        let f = self.find.get_or_insert_with(FindState::default);
        if let Some(t) = seed {
            f.query = t;
        }
        f.in_replace = false;
        self.refresh_matches();
        // Start the search at the selection's start so an exact match stays.
        let start = self.selection().start;
        if let Some(f) = &self.find {
            if let Some(ix) = find::step(&f.matches, start, true) {
                let r = f.matches[ix].clone();
                self.set_selection(r, cx);
            }
        }
        window.focus(&self.find_focus);
        cx.notify();
    }

    pub(super) fn close_find(&mut self, _: &FindClose, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.focus_handle);
        cx.notify();
    }

    pub(super) fn find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.find_jump(true, cx);
    }
    pub(super) fn find_prev(&mut self, _: &FindPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.find_jump(false, cx);
    }
    pub(super) fn find_enter_prev(&mut self, _: &FindEnterPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.find_jump(false, cx);
    }
    pub(super) fn find_tab(&mut self, _: &FindTab, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = &mut self.find {
            f.in_replace = !f.in_replace;
            cx.notify();
        }
    }
    pub(super) fn find_enter(&mut self, _: &FindEnter, _: &mut Window, cx: &mut Context<Self>) {
        if self.find.as_ref().is_some_and(|f| f.in_replace) {
            self.replace_one(cx);
        } else {
            self.find_jump(true, cx);
        }
    }
    pub(super) fn find_toggle_case(&mut self, _: &FindToggleCase, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_case(cx);
    }
    pub(super) fn toggle_case(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = &mut self.find {
            f.case_sensitive = !f.case_sensitive;
        }
        self.query_changed(cx);
    }

    /// The query changed: recompute matches and keep/select the nearest one.
    pub(super) fn query_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh_matches();
        let start = self.selection().start;
        let Some(f) = &self.find else { return };
        if let Some(ix) = find::step(&f.matches, start, true) {
            let r = f.matches[ix].clone();
            self.set_selection(r, cx);
        }
        cx.notify();
    }

    pub(super) fn find_input(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(f) = &mut self.find else { return };
        if f.in_replace {
            f.replace.push_str(text);
            cx.notify();
        } else {
            f.query.push_str(text);
            self.query_changed(cx);
        }
    }
    pub(super) fn find_key(&mut self, e: &gpui::KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = typed_text(e) {
            self.find_input(t, cx);
        }
    }
    pub(super) fn find_backspace(&mut self, _: &FindBackspace, _: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &mut self.find else { return };
        if f.in_replace {
            f.replace.pop();
            cx.notify();
        } else {
            f.query.pop();
            self.query_changed(cx);
        }
    }
    pub(super) fn find_paste(&mut self, _: &FindPaste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.find_input(&one_line(&t), cx);
        }
    }

    /// Replace the selected match (when the selection is one), then move on.
    pub(super) fn replace_one(&mut self, cx: &mut Context<Self>) {
        let sel = self.selection();
        let Some(f) = &self.find else { return };
        if find::current(&f.matches, &sel).is_some() {
            let with = f.replace.clone();
            self.buffer.break_undo_group();
            self.edit(sel, &with, cx);
            self.buffer.break_undo_group();
        }
        self.find_jump(true, cx);
    }

    pub(super) fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.find else { return };
        let text = self.buffer.text();
        let Some((range, new)) = find::replace_all_edit(&text, &f.matches, &f.replace) else { return };
        // One buffer replace: a single undo record.
        self.buffer.break_undo_group();
        self.edit(range.clone(), &new, cx);
        self.buffer.break_undo_group();
        self.anchor = range.start;
        self.cursor = range.start;
        self.cursor_moved(cx);
    }
    pub(super) fn find_replace_all(&mut self, _: &FindReplaceAll, _: &mut Window, cx: &mut Context<Self>) {
        self.replace_all(cx);
    }
}
