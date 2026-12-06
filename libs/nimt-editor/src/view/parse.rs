use super::*;

impl EditorView {
    pub(super) fn text_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.buffer.text();
        let cursor = self.cursor;
        self.outline.update(cx, |p, cx| p.set_text(&text, cx));
        self.conflicts.update(cx, |p, cx| p.set_text(&text, cx));
        self.history.update(cx, |p, cx| {
            p.set_text(&text, cx);
            p.set_cursor(cursor, cx);
        });
    }

    pub(super) fn cursor_moved(&mut self, cx: &mut Context<Self>) {
        let cursor = self.cursor;
        self.history.update(cx, |p, cx| p.set_cursor(cursor, cx));
    }

    /// Reparse incrementally after a text change (every keystroke). Spans are
    /// dropped and recomputed lazily for the visible lines by `ensure_spans`.
    pub(super) fn recompute(&mut self) {
        self.text_rev += 1;
        self.spans.clear();
        self.span_range = 0..0;
        let (Some(_), Some(syntax)) = (self.highlighter.as_ref(), self.syntax.as_mut()) else {
            return;
        };
        let buffer = &self.buffer;
        if syntax.reparse_with(|byte| buffer.chunk_from(byte)).is_none() {
            syntax.reset();
        }
    }

    /// Make sure `spans` cover the given lines, highlighting those lines plus
    /// a margin when they are not already covered.
    pub(super) fn ensure_spans(&mut self, lines: Range<usize>) {
        const MARGIN: usize = 60;
        let count = self.buffer.line_count();
        let line_off = |b: &Buffer, l: usize| if l >= count { b.len() } else { b.offset_at(l, 0) };
        let need = line_off(&self.buffer, lines.start)..line_off(&self.buffer, lines.end);
        if self.span_range.start <= need.start && need.end <= self.span_range.end {
            return;
        }
        let (Some(h), Some(tree)) = (self.highlighter.as_ref(), self.syntax.as_ref().and_then(|s| s.tree())) else {
            return;
        };
        let range = line_off(&self.buffer, lines.start.saturating_sub(MARGIN))
            ..line_off(&self.buffer, lines.end + MARGIN);
        self.spans = h.highlight_range_with(tree, self.buffer.len(), BufferText(&self.buffer), range.clone());
        self.span_range = range;
    }

    pub(super) fn compute_marks(&self, text: &str) -> Vec<GutterMark> {
        match (&self.head, self.lang) {
            (Some(head), Some(lang)) => {
                gutter_marks_with(head.as_deref(), text, nimt_core::parser::parse(text, lang).ok().as_ref(), lang)
            }
            _ => Vec::new(),
        }
    }

    /// Gutter and side panels need a full parse and match: run them once
    /// typing pauses, the gutter diff on a background thread.
    pub(super) fn schedule_anchors(&mut self, cx: &mut Context<Self>) {
        const DEBOUNCE: Duration = Duration::from_millis(150);
        self.generation += 1;
        let generation = self.generation;
        let head = self.head.clone();
        let lang = self.lang;
        let outline_lang = self.outline.read(cx).lang();
        self.anchor_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let Ok(prep) = this.update(cx, |v, cx| {
                (v.generation == generation).then(|| {
                    let job = v.history.update(cx, |p, cx| p.job(cx));
                    (v.buffer.text(), job)
                })
            }) else {
                return;
            };
            let Some((text, job)) = prep else { return };
            let (marks, items, anchors) = cx
                .background_executor()
                .spawn(async move {
                    // One parse of the text feeds all three results.
                    let parsed = lang.and_then(|l| nimt_core::parser::parse(&text, l).ok());
                    let tree = parsed.as_ref().map(nimt_core::anchor::anchor_tree);
                    let marks = match (head, lang) {
                        (Some(head), Some(lang)) => gutter_marks_with(head.as_deref(), &text, parsed.as_ref(), lang),
                        _ => Vec::new(),
                    };
                    let items = match (outline_lang, lang, &tree) {
                        (Some(ol), Some(l), Some(t)) if ol == l => outline_from(t, l),
                        (Some(ol), _, _) => outline(&text, ol),
                        _ => Vec::new(),
                    };
                    let anchors = job.map(|j| match (&parsed, tree) {
                        (Some(ast), Some(t)) => j.run_parsed(&text, ast, t),
                        _ => j.run(&text),
                    });
                    (marks, items, anchors)
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                if v.generation != generation {
                    return;
                }
                v.marks = marks;
                let text = v.buffer.text();
                let cursor = v.cursor;
                v.outline.update(cx, |p, cx| p.set_items(items, cx));
                v.conflicts.update(cx, |p, cx| p.set_text(&text, cx));
                v.history.update(cx, |p, cx| {
                    if let Some(a) = anchors {
                        p.set_result(a, std::sync::Arc::from(text.as_str()), cx);
                    }
                    p.set_cursor(cursor, cx);
                });
                v.rebuild_blame(cx);
                cx.notify();
            });
        }));
    }
}
