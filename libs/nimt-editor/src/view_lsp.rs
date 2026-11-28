//! Language server features of `EditorView`: document sync, diagnostics,
//! go to definition, hover and completion. A child module of `view` so it
//! can reach the view's private state.

use super::*;
use crate::lsp::completion::{self, Item};
use crate::lsp::diag::{self, Severity};
use crate::lsp::manager::{doc_key, Edit};
use crate::lsp::nav::{self, Location};
use crate::lsp::pos::{self, Encoding};
use crate::lsp::sync::{ChangeEvent, Pt};
use crate::lsp::{self, LspEvent, LspManager, LspStatus};
use gpui::UnderlineStyle;
use std::path::Path;
use serde_json::{json, Value};

/// Go to these definition targets (the workspace opens them).
pub struct OpenLocations {
    pub locations: Vec<Location>,
    pub enc: Encoding,
}

impl gpui::EventEmitter<OpenLocations> for EditorView {}

pub(super) struct LspLink {
    mgr: Entity<LspManager>,
    path: PathBuf,
    root: PathBuf,
    lang: nimt_core::Language,
    pending: Vec<ChangeEvent>,
    /// Resend the whole text on the next flush (undo, reload).
    full: bool,
    /// Bumped per request; only the newest answer is used.
    seq: u64,
    _subs: Vec<Subscription>,
}

/// A hover / diagnostic message box.
pub(super) struct Popup {
    text: String,
    /// Buffer offset the box hangs under.
    at: usize,
    /// Shown only while the cursor stays here (`None`: mouse-driven).
    cursor: Option<usize>,
    severity: Option<Severity>,
}

pub(super) struct CompletionState {
    items: Vec<Item>,
    shown: Vec<usize>,
    selected: usize,
    /// Start of the text the chosen item replaces.
    start: usize,
    /// The popup is only valid while the cursor is exactly here.
    cursor: usize,
}

fn severity_color(s: Severity) -> u32 {
    match s {
        Severity::Error => theme::p().red,
        Severity::Warning => theme::p().yellow,
        Severity::Info => theme::p().accent,
        Severity::Hint => theme::p().dim,
    }
}

const MAX_SHOWN: usize = 50;
const VISIBLE_ROWS: usize = 8;

impl EditorView {
    /// Connect this (file) view to the language server for its language.
    pub fn attach_lsp(&mut self, root: &Path, cx: &mut Context<Self>) {
        if self.buffer.is_read_only() || self.diff.is_some() || self.travel.is_some() || self.lsp.is_some() {
            return;
        }
        let (Some(path), Some(lang)) = (self.buffer.path().map(doc_key), self.lang) else { return };
        let mgr = lsp::manager(cx);
        let id = cx.entity_id();
        let text = self.buffer.text();
        let (p, r) = (path.clone(), root.to_path_buf());
        mgr.update(cx, |m, mcx| m.attach(&p, lang, &r, id, text, mcx));
        let mgr2 = mgr.clone();
        let p2 = path.clone();
        let subs = vec![
            cx.subscribe(&mgr, |this: &mut Self, _, ev: &LspEvent, cx| this.on_lsp_event(ev, cx)),
            cx.on_release(move |_, cx| mgr2.update(cx, |m, mcx| m.detach(&p2, id, mcx))),
        ];
        self.lsp = Some(LspLink { mgr, path, root: root.to_path_buf(), lang, pending: Vec::new(), full: false, seq: 0, _subs: subs });
        self.lsp_refresh_marks(cx);
    }

    fn on_lsp_event(&mut self, ev: &LspEvent, cx: &mut Context<Self>) {
        match ev {
            LspEvent::Diagnostics(p) if self.lsp.as_ref().is_some_and(|l| &l.path == p) => self.lsp_refresh_marks(cx),
            LspEvent::Status => cx.notify(),
            // Ownership came to this view: the server has the old owner's text.
            LspEvent::Resync(p) if self.lsp.as_ref().is_some_and(|l| &l.path == p && l.mgr.read(cx).is_owner(p, cx.entity_id())) => {
                self.lsp_full(cx)
            }
            LspEvent::SettingsChanged => {
                let Some(link) = &self.lsp else { return };
                let (mgr, path, root, lang) = (link.mgr.clone(), link.path.clone(), link.root.clone(), link.lang);
                let (id, text) = (cx.entity_id(), self.buffer.text());
                mgr.update(cx, |m, mcx| m.attach(&path, lang, &root, id, text, mcx));
                if let Some(l) = &mut self.lsp {
                    l.pending.clear();
                    l.full = false;
                }
                self.lsp_refresh_marks(cx);
            }
            _ => {}
        }
    }

    fn lsp_refresh_marks(&mut self, cx: &mut Context<Self>) {
        let Some(link) = &self.lsp else { return };
        let m = link.mgr.read(cx);
        let marks = diag::to_marks(m.diagnostics(&link.path), &self.buffer.text(), m.encoding(&link.path));
        self.diag_marks = marks;
        cx.notify();
    }

    // ---- document sync ----

    /// Change events for `edits` (ascending, non-overlapping, in the current
    /// text), ordered for sequential application: last edit first.
    pub(super) fn lsp_events(&self, edits: &[(Range<usize>, &str)]) -> Vec<ChangeEvent> {
        if self.lsp.is_none() {
            return Vec::new();
        }
        let pt = |off: usize| {
            let (row, _) = self.buffer.point(off);
            Pt::new(row, &self.buffer.slice(self.buffer.line_start(off)..off.min(self.buffer.len())))
        };
        edits
            .iter()
            .rev()
            .map(|(r, t)| ChangeEvent { start: pt(r.start), end: pt(r.end), text: (*t).to_string() })
            .collect()
    }

    /// The buffer was edited: sync the server and keep marks aligned.
    pub(super) fn lsp_edited(&mut self, events: Vec<ChangeEvent>, edits: &[(Range<usize>, &str)], cx: &mut Context<Self>) {
        let Some(link) = &mut self.lsp else { return };
        link.pending.extend(events);
        for (r, t) in edits.iter().rev() {
            diag::shift(&mut self.diag_marks, r, t.len());
        }
        self.popup = None;
        self.lsp_flush(cx);
    }

    pub(super) fn lsp_full(&mut self, cx: &mut Context<Self>) {
        if let Some(link) = &mut self.lsp {
            link.full = true;
            self.lsp_flush(cx);
        }
    }

    fn lsp_flush(&mut self, cx: &mut Context<Self>) {
        let Some(link) = &mut self.lsp else { return };
        let edit = if std::mem::take(&mut link.full) {
            link.pending.clear();
            Edit::Full
        } else if link.pending.is_empty() {
            return;
        } else {
            Edit::Incremental(std::mem::take(&mut link.pending))
        };
        let (mgr, path, id) = (link.mgr.clone(), link.path.clone(), cx.entity_id());
        let buffer = &self.buffer;
        mgr.update(cx, |m, _| m.change(&path, id, edit, || buffer.text()));
    }

    pub(super) fn lsp_saved(&mut self, cx: &mut Context<Self>) {
        let Some(link) = &self.lsp else { return };
        let (mgr, path) = (link.mgr.clone(), link.path.clone());
        let buffer = &self.buffer;
        mgr.update(cx, |m, _| m.did_save(&path, || buffer.text()));
    }

    // ---- status ----

    /// (language server status text, diagnostics text, any errors)
    pub(super) fn lsp_status(&self, cx: &App) -> (Option<String>, Option<(String, bool)>) {
        let Some(link) = &self.lsp else { return (None, None) };
        let status = link.mgr.read(cx).status(&link.path).map(|(label, st)| st.text(label));
        let (errors, _) = diag::counts(&self.diag_marks);
        (status, diag::counts_text(&self.diag_marks).map(|t| (t, errors > 0)))
    }

    // ---- positions ----

    fn lsp_position(&self, offset: usize, enc: Encoding) -> Value {
        let (row, _) = self.buffer.point(offset);
        let prefix = self.buffer.slice(self.buffer.line_start(offset)..offset.min(self.buffer.len()));
        json!({"line": row, "character": pos::units(&prefix, enc)})
    }

    /// Move the cursor to an LSP position of this buffer.
    pub fn goto_lsp(&mut self, line: u32, character: u32, enc: Encoding, cx: &mut Context<Self>) {
        let line = (line as usize).min(self.buffer.line_count().saturating_sub(1));
        let text = self.buffer.line(line);
        let off = self.buffer.offset_at(line, 0) + pos::byte_at(&text, character as usize, enc);
        self.goto_offset(off, cx);
    }

    fn show_note(&mut self, text: &str, severity: Option<Severity>, cx: &mut Context<Self>) {
        self.popup = Some(Popup { text: text.to_string(), at: self.cursor, cursor: Some(self.cursor), severity });
        cx.notify();
    }

    fn unavailable_note(&mut self, cx: &mut Context<Self>) {
        let text = match &self.lsp {
            Some(l) => match l.mgr.read(cx).status(&l.path) {
                Some((_, LspStatus::Starting)) => "language server is still starting".to_string(),
                Some((label, st)) if st != LspStatus::Ready => st.text(label),
                _ => "language server is not available".to_string(),
            },
            None => "no language server for this file".to_string(),
        };
        self.show_note(&text, None, cx);
    }

    // ---- requests ----

    /// Send a position request at `offset`; `then` runs with the result if
    /// this is still the newest request. False when no server can answer.
    fn lsp_ask(
        &mut self,
        method: &'static str,
        offset: usize,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Value, Encoding, &mut Context<Self>) + 'static,
    ) -> bool {
        let Some(link) = self.lsp.as_mut() else { return false };
        link.seq += 1;
        let seq = link.seq;
        let (mgr, path) = (link.mgr.clone(), link.path.clone());
        let (enc, uri) = {
            let m = mgr.read(cx);
            (m.encoding(&path), m.uri(&path))
        };
        let Some(uri) = uri else { return false };
        let params = json!({"textDocument": {"uri": uri}, "position": self.lsp_position(offset, enc)});
        let Some((rx, enc)) = mgr.read(cx).request(&path, method, params) else { return false };
        cx.spawn(async move |this, cx| {
            let reply = rx.await;
            let _ = this.update(cx, |v, cx| {
                if v.lsp.as_ref().map(|l| l.seq) != Some(seq) {
                    return;
                }
                if let Ok(Ok(val)) = reply {
                    then(v, val, enc, cx);
                }
            });
        })
        .detach();
        true
    }

    pub(super) fn request_definition(&mut self, offset: usize, cx: &mut Context<Self>) {
        let ok = self.lsp_ask("textDocument/definition", offset, cx, |v, val, enc, cx| {
            let locations = nav::parse_locations(&val);
            if locations.is_empty() {
                v.show_note("No definition found", None, cx);
            } else {
                cx.emit(OpenLocations { locations, enc });
            }
        });
        if !ok {
            self.unavailable_note(cx);
        }
    }

    pub(super) fn goto_definition(&mut self, _: &GotoDefinition, _: &mut Window, cx: &mut Context<Self>) {
        self.request_definition(self.cursor, cx);
    }

    pub(super) fn hover_info(&mut self, _: &HoverInfo, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.cursor;
        let ok = self.lsp_ask("textDocument/hover", at, cx, move |v, val, _, cx| match nav::hover_text(&val) {
            Some(text) => {
                v.popup = Some(Popup { text, at, cursor: Some(at), severity: None });
                cx.notify();
            }
            None => v.show_note("No hover information", None, cx),
        });
        if !ok {
            self.unavailable_note(cx);
        }
    }

    pub(super) fn trigger_completion(&mut self, _: &TriggerCompletion, _: &mut Window, cx: &mut Context<Self>) {
        self.request_completion(true, cx);
    }

    fn request_completion(&mut self, explicit: bool, cx: &mut Context<Self>) {
        if self.is_multi() || self.lsp.is_none() {
            return;
        }
        self.completion = None;
        let cursor = self.cursor;
        let ok = self.lsp_ask("textDocument/completion", cursor, cx, move |v, val, enc, cx| {
            if v.cursor >= cursor {
                v.open_completion(completion::parse_response(&val), enc, cx);
            }
        });
        if !ok && explicit {
            self.unavailable_note(cx);
        }
    }

    fn open_completion(&mut self, items: Vec<Item>, enc: Encoding, cx: &mut Context<Self>) {
        let cursor = self.cursor;
        let (row, _) = self.buffer.point(cursor);
        let line_start = self.buffer.line_start(cursor);
        let from_edit = items
            .iter()
            .find_map(|i| i.edit_start)
            .filter(|(l, _)| *l as usize == row)
            .map(|(_, c)| line_start + pos::byte_at(&self.buffer.line(row), c as usize, enc))
            .filter(|s| *s <= cursor);
        let start = from_edit
            .unwrap_or_else(|| line_start + completion::word_start(&self.buffer.slice(line_start..cursor)));
        let prefix = self.buffer.slice(start..cursor);
        let shown = completion::filter(&items, &prefix, MAX_SHOWN);
        self.completion = (!shown.is_empty()).then_some(CompletionState { items, shown, selected: 0, start, cursor });
        cx.notify();
    }

    /// After a text edit: re-filter an open list, or open one on a trigger
    /// character.
    pub(super) fn lsp_typed(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(link) = &self.lsp else { return };
        let mut it = text.chars();
        if let (Some(c), None) = (it.next(), it.next()) {
            if !self.is_multi() && link.mgr.read(cx).triggers(&link.path).contains(&c) {
                return self.request_completion(false, cx);
            }
        }
        let Some(c) = &mut self.completion else { return };
        let cursor = self.cursor;
        let prefix = (cursor >= c.start).then(|| self.buffer.slice(c.start..cursor));
        let shown = match prefix {
            Some(p) if p.chars().all(completion::is_word_char) => completion::filter(&c.items, &p, MAX_SHOWN),
            _ => Vec::new(),
        };
        if shown.is_empty() {
            self.completion = None;
        } else {
            c.shown = shown;
            c.selected = 0;
            c.cursor = cursor;
        }
        cx.notify();
    }

    fn completion_valid(&self) -> bool {
        self.completion.as_ref().is_some_and(|c| c.cursor == self.cursor)
    }

    /// Up / down while the list is open.
    pub(super) fn completion_nav(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        if !self.completion_valid() {
            self.completion = None;
            return false;
        }
        let c = self.completion.as_mut().unwrap();
        let last = c.shown.len() as isize - 1;
        c.selected = (c.selected as isize + delta).clamp(0, last) as usize;
        cx.notify();
        true
    }

    /// Enter / tab while the list is open: insert the chosen item.
    pub(super) fn accept_completion(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.completion_valid() {
            self.completion = None;
            return false;
        }
        let c = self.completion.take().unwrap();
        let Some(item) = c.shown.get(c.selected).map(|&i| &c.items[i]) else { return false };
        let text = item.insert.clone();
        self.edit(c.start..self.cursor, &text, cx);
        true
    }

    /// Escape: close the list / message box. True if something was open.
    pub(super) fn dismiss_popups(&mut self, cx: &mut Context<Self>) -> bool {
        let had = self.completion.take().is_some() | self.popup.take().is_some();
        if had {
            cx.notify();
        }
        had
    }

    /// Mouse over text: show the message of a diagnostic under the pointer.
    pub(super) fn hover_diagnostic(&mut self, off: usize, cx: &mut Context<Self>) {
        if self.diag_marks.is_empty() && self.popup.is_none() {
            return;
        }
        match diag::at(&self.diag_marks, off) {
            Some(m) => {
                if self.popup.as_ref().is_some_and(|p| p.cursor.is_none() && p.text == m.message && p.at == m.range.start) {
                    return;
                }
                self.popup = Some(Popup { text: m.message.clone(), at: m.range.start, cursor: None, severity: Some(m.severity) });
                cx.notify();
            }
            None => {
                if self.popup.as_ref().is_some_and(|p| p.cursor.is_none()) {
                    self.popup = None;
                    cx.notify();
                }
            }
        }
    }

    // ---- rendering ----

    pub(super) fn underlines(&self, line_start: usize, text: &str) -> Vec<(Range<usize>, HighlightStyle)> {
        diag::line_underlines(&self.diag_marks, line_start, text.len())
            .into_iter()
            .filter(|(r, _)| text.is_char_boundary(r.start) && text.is_char_boundary(r.end))
            .map(|(r, sev)| {
                let color: Hsla = rgb(severity_color(sev)).into();
                (r, HighlightStyle { underline: Some(UnderlineStyle { thickness: px(1.), color: Some(color), wavy: true }), ..Default::default() })
            })
            .collect()
    }

    pub(super) fn gutter_dot(&self, line_start: usize, line_end: usize) -> Option<u32> {
        diag::worst_in(&self.diag_marks, line_start..line_end).map(severity_color)
    }

    /// Hover box and completion list, positioned under their anchor.
    pub(super) fn render_lsp_popups(&self, adv: Pixels) -> Vec<gpui::AnyElement> {
        let mut out = Vec::new();
        let top_line = self.scroll_line();
        let viewport = self.scroll.0.borrow().base_handle.bounds().size.height;
        let lh = line_height();
        // (left, top) under `offset`, or above it when there is no room.
        let anchor = |offset: usize, height: f32| -> Option<(Pixels, Pixels)> {
            let (row, col) = self.buffer.line_col(offset.min(self.buffer.len()));
            let rel = row.checked_sub(top_line)? as f32;
            let below = (rel + 1.) * lh;
            if viewport > px(0.) && px(rel * lh) > viewport {
                return None;
            }
            let top = if viewport > px(0.) && px(below + height) > viewport && rel * lh >= height {
                px(rel * lh - height)
            } else {
                px(below)
            };
            Some((px(self.text_left()) + adv * col as f32, top))
        };
        let panel = |left: Pixels, top: Pixels, edge: u32| {
            div()
                .absolute()
                .left(left)
                .top(top)
                .flex()
                .flex_col()
                .bg(rgb(theme::p().panel))
                .border_1()
                .border_color(rgb(edge))
                .rounded_md()
                .text_size(px(12.))
                .line_height(px(lh.min(18.)))
                .shadow_md()
        };
        if let Some(p) = self.popup.as_ref().filter(|p| p.cursor.is_none_or(|c| c == self.cursor)) {
            let lines: Vec<&str> = p.text.lines().take(20).collect();
            if let Some((left, top)) = anchor(p.at, lines.len() as f32 * lh.min(18.) + 8.) {
                let edge = p.severity.map_or(theme::p().border, severity_color);
                out.push(
                    panel(left, top, edge)
                        .max_w(px(560.))
                        .px_2()
                        .py_1()
                        .text_color(rgb(theme::p().fg))
                        .children(lines.into_iter().map(|l| div().whitespace_normal().child(SharedString::from(l.to_string()))))
                        .into_any_element(),
                );
            }
        }
        if let Some(c) = self.completion.as_ref().filter(|c| c.cursor == self.cursor) {
            let first = (c.selected + 1).saturating_sub(VISIBLE_ROWS);
            let rows: Vec<_> = c.shown.iter().enumerate().skip(first).take(VISIBLE_ROWS).collect();
            if let Some((left, top)) = anchor(c.start, rows.len() as f32 * lh.min(18.) + 4.) {
                out.push(
                    panel(left, top, theme::p().border)
                        .w(px(380.))
                        .children(rows.into_iter().map(|(row, &i)| {
                            let it = &c.items[i];
                            div()
                                .flex()
                                .flex_row()
                                .gap_2()
                                .px_2()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .when(row == c.selected, |d| d.bg(rgb(theme::p().hover)))
                                .child(div().flex_none().text_color(rgb(theme::p().fg)).child(SharedString::from(it.label.clone())))
                                .children(it.detail.as_ref().map(|d| {
                                    div().min_w_0().overflow_hidden().text_color(rgb(theme::p().dim)).child(SharedString::from(d.clone()))
                                }))
                        }))
                        .into_any_element(),
                );
            }
        }
        out
    }
}
