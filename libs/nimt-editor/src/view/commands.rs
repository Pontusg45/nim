use super::*;

impl EditorView {
    /// Apply a structural command as one undo step and record its intent.
    pub(super) fn apply_command(&mut self, cmd: Option<CommandEdit>, cx: &mut Context<Self>) {
        self.apply_command_with(cmd, Vec::new(), cx);
    }

    /// `apply_command`, recording `more` intents besides the edit's own.
    pub(super) fn apply_command_with(&mut self, cmd: Option<CommandEdit>, more: Vec<(usize, String, nimt_store::Locate)>, cx: &mut Context<Self>) {
        let Some(e) = cmd else { return };
        for (off, kind, locate) in e.intent.clone().into_iter().chain(more) {
            let text = self.buffer.text();
            let recorded = self.history.update(cx, |p, _| p.record_intent(&text, off, &kind, locate));
            if std::env::var_os("NIMT_EDITOR_TRACE").is_some() {
                eprintln!("command: {kind} at {off}, intent recorded: {recorded}");
            }
        }
        self.buffer.break_undo_group();
        self.edit(e.range, &e.text, cx);
        self.buffer.break_undo_group();
        self.cursor = e.cursor.min(self.buffer.len());
        self.anchor = self.cursor;
        self.cursor_moved(cx);
        cx.notify();
    }

    pub(super) fn move_node_up(&mut self, _: &MoveNodeUp, _: &mut Window, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        let cmd = move_anchor(&self.buffer.text(), lang, self.cursor, Direction::Up);
        self.apply_command(cmd, cx);
    }

    pub(super) fn move_node_down(&mut self, _: &MoveNodeDown, _: &mut Window, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        let cmd = move_anchor(&self.buffer.text(), lang, self.cursor, Direction::Down);
        self.apply_command(cmd, cx);
    }

    pub(super) fn extract_function(&mut self, _: &ExtractFunction, _: &mut Window, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        match refactor::extract_function(&self.buffer.text(), lang, self.selection()) {
            Ok(x) => {
                self.note = None;
                self.apply_command_with(Some(x.edit), x.intents, cx);
                self.begin_rename(x.rename_at, cx);
            }
            Err(m) => {
                self.note = Some(m);
                cx.notify();
            }
        }
    }

    pub(super) fn swap_with(&mut self, dir: Direction, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        match refactor::swap_siblings(&self.buffer.text(), lang, self.cursor, dir) {
            Ok(e) => {
                self.note = None;
                self.apply_command(Some(e), cx);
            }
            Err(m) => {
                self.note = Some(m);
                cx.notify();
            }
        }
    }

    pub(super) fn swap_prev(&mut self, _: &SwapPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.swap_with(Direction::Up, cx);
    }

    pub(super) fn swap_next(&mut self, _: &SwapNext, _: &mut Window, cx: &mut Context<Self>) {
        self.swap_with(Direction::Down, cx);
    }

    pub(super) fn select_siblings(&mut self, _: &SelectSiblings, _: &mut Window, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        if let Some(r) = refactor::select_siblings(&self.buffer.text(), lang, self.selection()) {
            self.set_selection(r, cx);
        }
    }

    pub(super) fn duplicate_statement(&mut self, _: &DuplicateStatement, _: &mut Window, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        let cmd = refactor::duplicate_statement(&self.buffer.text(), lang, self.selection(), self.cursor);
        self.apply_command(cmd, cx);
    }

    pub(super) fn delete_node(&mut self, _: &DeleteNode, _: &mut Window, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        let cmd = delete_anchor(&self.buffer.text(), lang, self.cursor);
        self.apply_command(cmd, cx);
    }
}
