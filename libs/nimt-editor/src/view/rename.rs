use super::*;

impl EditorView {
    pub(super) fn start_rename(&mut self, _: &StartRename, _: &mut Window, cx: &mut Context<Self>) {
        self.begin_rename(self.cursor, cx);
    }

    /// Start an F2-style rename session on the identifier at `offset`.
    pub(super) fn begin_rename(&mut self, offset: usize, cx: &mut Context<Self>) {
        let Some(lang) = self.lang else { return };
        let text = self.buffer.text();
        let Some(r) = identifier_at(&text, lang, offset) else { return };
        let target = rename_target(&text, lang, offset);
        self.rename =
            Some(RenameSession { old_name: text[r.clone()].to_string(), start: r.start, end: r.end, target, old_text: text });
        self.set_selection(r, cx);
    }

    pub(super) fn cancel_rename(&mut self, _: &CancelRename, _: &mut Window, cx: &mut Context<Self>) {
        if self.dismiss_popups(cx) {
            return;
        }
        self.rename = None;
        // Escape also drops the extra cursors.
        if self.is_multi() {
            self.others.clear();
            self.anchor = self.cursor;
            cx.notify();
        }
    }

    /// Enter during a rename: rename the other occurrences to what the
    /// edited one now says, and record the intent for the declaration.
    pub(super) fn finish_rename(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(lang)) = (self.rename.take(), self.lang) else { return };
        let text = self.buffer.text();
        // The occurrence must still be exactly the session's region.
        let Some(r) = identifier_at(&text, lang, s.start).filter(|r| *r == (s.start..s.end)) else { return };
        let new_name = text[r].to_string();
        if new_name == s.old_name {
            return;
        }
        if let Some((off, kind)) = &s.target {
            let locate = nimt_store::Locate::Name(new_name.clone());
            let recorded = self.history.update(cx, |p, _| p.record_intent(&s.old_text, *off, kind, locate));
            if std::env::var_os("NIMT_EDITOR_TRACE").is_some() {
                eprintln!("rename: {} -> {new_name} ({kind} at {off}), intent recorded: {recorded}", s.old_name);
            }
        }
        // Resolve scopes in the text before the retyping (its occurrence still
        // has the old name), then shift the sites into the current text.
        let delta = (s.end - s.start) as isize - s.old_name.len() as isize;
        let sites = (s.old_text.get(s.start..s.start + s.old_name.len()) == Some(s.old_name.as_str()))
            .then(|| crate::scope::rename_sites(&s.old_text, lang, s.start))
            .flatten()
            .map(|v| {
                v.into_iter()
                    .map(|r| if r.start == s.start { s.start..s.end } else if r.start > s.start {
                        (r.start as isize + delta) as usize..(r.end as isize + delta) as usize
                    } else { r })
                    .collect::<Vec<_>>()
            });
        let cmd = match sites {
            Some(hits) => replace_ranges(&text, &hits, &new_name, self.cursor),
            None => rename_all(&text, lang, &s.old_name, &new_name, self.cursor),
        };
        self.apply_command(cmd, cx);
    }
}
