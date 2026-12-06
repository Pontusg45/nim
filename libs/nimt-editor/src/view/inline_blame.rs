use super::*;

impl EditorView {
    // ---- inline blame ----

    pub(super) fn text_left(&self) -> f32 {
        BAR_W + num_w() + if self.blame_on { blame_w() } else { 0. }
    }

    pub(super) fn toggle_blame(&mut self, _: &ToggleBlame, _: &mut Window, cx: &mut Context<Self>) {
        if self.travel.is_some() {
            return;
        }
        self.blame_on = !self.blame_on;
        if self.blame_on {
            self.request_blame(cx);
        } else {
            self.blame_cells.clear();
            self.blame_task = None;
            self.blame_debounce = None;
            self.blame_sched = blame::BlameSched::default();
        }
        cx.notify();
    }

    /// Ask for fresh blame: debounced (300 ms after the last request), and
    /// the compute itself is a no-op when HEAD and file are unchanged.
    pub(super) fn request_blame(&mut self, cx: &mut Context<Self>) {
        const DEBOUNCE: Duration = Duration::from_millis(300);
        if !self.blame_on || self.travel.is_some() {
            return;
        }
        self.blame_debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let _ = this.update(cx, |v, cx| v.start_blame(cx));
        }));
        if self.blame.is_none() {
            // First data: don't make the user wait for the debounce.
            self.start_blame(cx);
        }
    }

    /// Start a blame compute unless one is already running (then it is
    /// marked stale and reruns when it finishes).
    pub(super) fn start_blame(&mut self, cx: &mut Context<Self>) {
        if !self.blame_on || self.travel.is_some() || !self.blame_sched.request() {
            return;
        }
        self.run_blame(cx);
    }

    /// The compute proper; the caller has already marked it in flight.
    pub(super) fn run_blame(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.buffer.path().map(|p| p.to_path_buf()) else {
            self.blame_sched.finish(false);
            return;
        };
        let have = self.blame.as_ref().map(|b| b.head);
        self.blame_task = Some(cx.spawn(async move |this, cx| {
            let (res, before, after) = cx
                .background_executor()
                .spawn(async move {
                    let before = blame::head_of(&path);
                    let res = blame::compute(&path, have);
                    (res, before, blame::head_of(&path))
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                match res {
                    Ok(Some(d)) => {
                        v.blame = Some(Arc::new(d));
                        v.blame_sched.reset_log();
                    }
                    Ok(None) if before != have => v.blame = None,
                    Ok(None) => {}
                    Err(e) => {
                        if v.blame_sched.should_log(before) {
                            eprintln!("nimt-editor: blame failed: {e}");
                        }
                        v.blame = None;
                    }
                }
                v.rebuild_blame(cx);
                // HEAD moved while computing (or more requests came in): go again.
                if v.blame_sched.finish(before != after) {
                    v.run_blame(cx);
                }
            });
        }));
    }

    /// Recompute the per-line cells from the blame data and the working
    /// anchors, using the text those anchors were computed for.
    pub(super) fn rebuild_blame(&mut self, cx: &mut Context<Self>) {
        self.blame_cells = match (self.blame_on, &self.blame) {
            (true, Some(data)) => {
                let h = self.history.read(cx);
                match (h.working(), h.working_text()) {
                    (Some((fa, committed)), Some(text)) => blame::line_cells(data, fa, committed, &text, blame::now_secs()),
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        };
        cx.notify();
    }

    pub(super) fn blame_click(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(Some(cell)) = self.blame_cells.get(ix) else { return };
        if let Some(change) = cell.change {
            cx.emit(OpenRevision { change, anchor: cell.anchor });
        }
    }
}
