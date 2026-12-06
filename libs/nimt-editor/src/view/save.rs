use super::*;

impl EditorView {
    pub(super) fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        self.save_formatted(window, cx, |_, _, _, _| {});
    }

    /// Format (on the background executor, when configured and the file
    /// exists), then save, then call `done(saved, ..)`. The formatted text
    /// is applied only if the buffer is unchanged meanwhile; otherwise the
    /// buffer is saved as is and the status bar says so. Any formatter
    /// failure keeps the text and goes to the status bar.
    pub fn save_formatted(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.buffer.is_read_only() {
            return;
        }
        self.note = None;
        let job = self
            .buffer
            .path()
            .filter(|p| p.exists())
            .map(|p| p.to_path_buf())
            .and_then(|p| settings::format_command(&settings::current().format_on_save, &p).map(|c| (c, p)));
        let Some((cmd, path)) = job else {
            let ok = self.save_now(cx);
            done(self, ok, window, cx);
            return;
        };
        let old = self.buffer.text();
        let input = old.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { settings::run_format(&cmd, &input, settings::FORMAT_TIMEOUT, Some(&path)) })
                .await;
            let _ = this.update_in(cx, |v, window, cx| {
                match result {
                    Ok(new) if v.buffer.text() == old => {
                        if let Some((range, text)) = settings::minimal_edit(&old, &new) {
                            let (cursor, anchor) = (v.cursor, v.anchor);
                            v.buffer.break_undo_group();
                            v.edit(range.clone(), &text, cx);
                            v.buffer.break_undo_group();
                            v.cursor = settings::map_offset(cursor, &range, text.len());
                            v.anchor = settings::map_offset(anchor, &range, text.len());
                        }
                    }
                    Ok(_) => v.note = Some("format skipped: buffer changed while formatting".into()),
                    Err(e) => {
                        eprintln!("nimt-editor: {e}");
                        v.note = Some(e);
                    }
                }
                let ok = v.save_now(cx);
                done(v, ok, window, cx);
            });
        })
        .detach();
    }

    /// Re-apply settings that live in the view (tab size).
    pub fn apply_settings(&mut self, cx: &mut Context<Self>) {
        self.buffer.set_tab_size(settings::current().tab_size);
        cx.notify();
    }

    pub(super) fn font_bigger(&mut self, _: &FontBigger, _: &mut Window, cx: &mut Context<Self>) {
        settings::adjust_font(Some(1.));
        cx.notify();
    }
    pub(super) fn font_smaller(&mut self, _: &FontSmaller, _: &mut Window, cx: &mut Context<Self>) {
        settings::adjust_font(Some(-1.));
        cx.notify();
    }
    pub(super) fn font_reset(&mut self, _: &FontReset, _: &mut Window, cx: &mut Context<Self>) {
        settings::adjust_font(None);
        cx.notify();
    }

    /// Write the buffer to disk; false (and a message) on failure.
    pub(super) fn save_now(&mut self, cx: &mut Context<Self>) -> bool {
        if self.buffer.is_read_only() {
            return false;
        }
        // Never overwrite a newer file the user has not seen: ask first.
        if let Some(path) = self.buffer.path() {
            let now = FileStamp::of(path);
            if reload::save_blocked(self.stamp, now) {
                self.external = now;
                eprintln!("nimt-editor: {} changed on disk; save refused until reload / keep mine", self.name);
                cx.notify();
                return false;
            }
        }
        let ok = match self.buffer.save() {
            Ok(()) => {
                self.recompute();
                self.stamp = self.buffer.path().and_then(FileStamp::of);
                self.external = None;
                let text = self.buffer.text();
                self.history.update(cx, |p, cx| p.invalidate(&text, cx));
                self.request_blame(cx);
                self.lsp_saved(cx);
                cx.emit(FileSynced);
                true
            }
            Err(e) => {
                eprintln!("nimt-editor: save failed: {e}");
                false
            }
        };
        cx.notify();
        ok
    }
}
