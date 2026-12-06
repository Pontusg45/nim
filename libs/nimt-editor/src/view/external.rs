use super::*;

impl EditorView {
    // ---- external changes ----

    /// Compare the file's stamp with what we read; reload a clean buffer,
    /// or raise the "changed on disk" bar over a dirty one.
    pub fn check_external(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.buffer.path().map(|p| p.to_path_buf()) else { return };
        let now = FileStamp::of(&path);
        match reload::decide(self.stamp, now, self.buffer.is_dirty(), self.external) {
            Reaction::Nothing => {}
            Reaction::Reload => self.reload_from_disk(cx),
            Reaction::Prompt => {
                self.external = now;
                cx.notify();
            }
        }
    }

    /// Re-read HEAD for the gutter and the history panel.
    pub fn refresh_head(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.buffer.path().map(|p| p.to_path_buf()) else { return };
        self.head = crate::workspace::load_head(&path).map(|h| h.map(|t| Arc::new(HeadDoc::new(t))));
        let text = self.buffer.text();
        self.marks = self.compute_marks(&text);
        self.history.update(cx, |p, cx| p.invalidate(&text, cx));
        self.request_blame(cx);
        cx.notify();
    }

    /// Replace the buffer with the file on disk, keeping the cursor's
    /// line and column. Drops undo history and HEAD caches.
    pub fn reload_from_disk(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.buffer.path().map(|p| p.to_path_buf()) else { return };
        let stamp = FileStamp::of(&path);
        let nb = match Buffer::open(&path) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("nimt-editor: reload of {} failed: {e}", path.display());
                // Don't retry this version every tick; a later change retries.
                self.stamp = stamp;
                return;
            }
        };
        let (line, col) = self.buffer.line_col(self.cursor);
        self.buffer = nb;
        self.buffer.set_tab_size(settings::current().tab_size);
        self.stamp = stamp;
        self.external = None;
        self.rename = None;
        self.marked_range = None;
        self.sel_stack = SelectionStack::default();
        let off = self.buffer.offset_at(line, col);
        self.cursor = off;
        self.anchor = off;
        self.others.clear();
        self.goal_col = None;
        if let Some(syntax) = &mut self.syntax {
            syntax.reset();
        }
        self.completion = None;
        self.lsp_full(cx);
        self.recompute();
        self.refresh_matches();
        self.text_changed(cx);
        self.refresh_head(cx);
        self.schedule_anchors(cx);
        if std::env::var_os("NIMT_EDITOR_TRACE").is_some() {
            eprintln!("reload: {} reloaded from disk", self.name);
        }
        cx.emit(FileSynced);
        cx.notify();
    }

    pub(super) fn keep_mine(&mut self, cx: &mut Context<Self>) {
        self.stamp = self.buffer.path().and_then(FileStamp::of);
        self.external = None;
        cx.notify();
    }
}
