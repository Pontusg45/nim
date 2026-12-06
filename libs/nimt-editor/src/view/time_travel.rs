use super::*;

impl EditorView {
    // ---- diff tab ----

    /// A read-only structural diff tab; `path` is its (virtual) tab path.
    pub fn new_diff(data: DiffData, path: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut v = EditorView::new(Buffer::from_text("").read_only(), path, None, None, cx);
        v.history.update(cx, |p, _| p.disable("diff view"));
        v.name = data.title.clone();
        let live = data.live.clone();
        let dv = cx.new(|_| DiffView::new(data));
        let sub = cx.subscribe(&dv, move |_, dv, ev: &JumpToLine, cx| {
            let d = dv.read(cx).data();
            let node = d.new_nodes.get(ev.0).copied().flatten();
            cx.emit(OpenLiveAt { live: live.clone(), line: ev.0 + 1, node, at: d.to })
        });
        v._subscriptions.push(sub);
        v.diff = Some(dv);
        v
    }

    pub fn is_diff(&self) -> bool {
        self.diff.is_some()
    }

    /// cmd-alt-d: the working copy against HEAD.
    pub(super) fn diff_with_head(&mut self, _: &DiffWithHead, _: &mut Window, cx: &mut Context<Self>) {
        if self.travel.is_some() || self.diff.is_some() {
            return;
        }
        if let Some(live) = self.buffer.path().map(|p| p.to_path_buf()) {
            cx.emit(DiffRequest { live, from: None, to: None });
        }
    }

    /// Travel tab: this revision against the one before it.
    pub(super) fn diff_with_previous(&mut self, cx: &mut Context<Self>) {
        if let Some(st) = &self.travel {
            cx.emit(DiffRequest { live: st.travel.live.clone(), from: None, to: Some(st.travel.rev.change) });
        }
    }

    // ---- time travel ----

    /// A read-only tab showing the file as of `t.rev` (the live file is
    /// `t.live`).
    pub fn new_revision(t: Travel, cx: &mut Context<Self>) -> Self {
        let lang = Language::detect(std::path::Path::new(&t.rel));
        let short = t.rev.change.short();
        let file = PathBuf::from(format!("{}@{}", t.live.display(), &short[..8]));
        let mut v = EditorView::new(Buffer::from_text("").read_only(), file, lang, None, cx);
        v.history.update(cx, |p, _| p.disable("read-only snapshot"));
        let note = t.note.clone();
        v.travel = Some(TravelState { travel: t, hl: None, note });
        v.show_revision(cx);
        v
    }

    pub fn is_read_only(&self) -> bool {
        self.buffer.is_read_only()
    }

    /// Install the text of the current revision and jump to its statement.
    pub(super) fn show_revision(&mut self, cx: &mut Context<Self>) {
        let Some(st) = &mut self.travel else { return };
        let rev = &st.travel.rev;
        let live_name = st.travel.live.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.name = format!("{live_name} @ {}", &rev.change.short()[..8]);
        self.buffer = Buffer::from_text(&rev.text).read_only();
        self.buffer.set_tab_size(settings::current().tab_size);
        let span = rev.span;
        st.hl = span.map(|(s, e)| {
            let first = self.buffer.line_col(s).0;
            let last = self.buffer.line_col(e.saturating_sub(1).max(s)).0;
            first..last + 1
        });
        self.syntax = self.lang.map(IncrementalParser::new);
        self.sel_stack = SelectionStack::default();
        self.others.clear();
        self.recompute();
        self.text_changed(cx);
        self.goto_offset(span.map_or(0, |s| s.0), cx);
    }

    /// Step to an older (`delta` > 0) or newer change of the statement.
    pub(super) fn step_revision(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(st) = &mut self.travel else { return };
        st.note = None;
        match st.travel.step(delta) {
            Ok(true) => self.show_revision(cx),
            Ok(false) => st.note = Some(if delta > 0 { "oldest change".into() } else { "newest change".into() }),
            Err(e) => st.note = Some(e),
        }
        cx.notify();
    }

    pub(super) fn older_revision(&mut self, _: &OlderRevision, _: &mut Window, cx: &mut Context<Self>) {
        self.step_revision(1, cx);
    }

    pub(super) fn newer_revision(&mut self, _: &NewerRevision, _: &mut Window, cx: &mut Context<Self>) {
        self.step_revision(-1, cx);
    }

    pub(super) fn request_restore(&mut self, insert: bool, cx: &mut Context<Self>) {
        let Some(st) = &mut self.travel else { return };
        let (Some(id), Some((s, e))) = (st.travel.anchor, st.travel.rev.span) else {
            st.note = Some("no statement at this change".into());
            cx.notify();
            return;
        };
        let text = st.travel.rev.text.get(s..e).unwrap_or_default().to_string();
        let req = RestoreRequest { live: st.travel.live.clone(), id, text, old_offset: s, insert };
        cx.emit(req);
    }

    pub(super) fn restore_action(&mut self, _: &RestoreStatement, _: &mut Window, cx: &mut Context<Self>) {
        self.request_restore(false, cx);
    }

    pub(super) fn insert_action(&mut self, _: &InsertStatement, _: &mut Window, cx: &mut Context<Self>) {
        self.request_restore(true, cx);
    }

    /// Message shown in a revision tab's banner.
    pub fn set_travel_note(&mut self, note: Option<String>, cx: &mut Context<Self>) {
        if let Some(st) = &mut self.travel {
            st.note = note;
            cx.notify();
        }
    }

    /// Put a statement's old text into this (live) buffer: replace the
    /// anchor with the same id (one undo step), or with `req.insert` insert
    /// at the original position when it no longer exists.
    pub fn restore_statement(&mut self, req: &RestoreRequest, cx: &mut Context<Self>) -> Result<String, String> {
        if self.buffer.is_read_only() {
            return Err("read-only tab".into());
        }
        let text = self.buffer.text();
        self.history.update(cx, |p, cx| p.set_text(&text, cx));
        let found = self
            .history
            .read(cx)
            .working()
            .and_then(|(fa, _)| timetravel::restore_edit(fa, &text, req.id, &req.text));
        let (range, new, what) = match found {
            Some((r, t)) => (r, t, "restored statement"),
            None if req.insert => {
                let (r, t) = timetravel::insert_edit(&text, req.old_offset, &req.text);
                (r, t, "inserted statement")
            }
            None => return Err(NOT_IN_FILE.into()),
        };
        if text.get(range.clone()) == Some(new.as_str()) {
            return Ok("statement already matches".into());
        }
        self.buffer.break_undo_group();
        let start = range.start;
        self.edit(range, &new, cx);
        self.buffer.break_undo_group();
        self.anchor = start;
        self.cursor_moved(cx);
        Ok(what.into())
    }
}
