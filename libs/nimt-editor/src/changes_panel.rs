//! Sidebar panel: working-copy changes against HEAD, and a commit box.

use crate::theme;
use crate::changes::{commit_all, load_changes, ChangedFile};
use crate::input::{one_line, typed_text};
use gpui::{
    actions, div, prelude::*, px, rgb, Context, EventEmitter, FocusHandle, KeyDownEvent, MouseButton,
    SharedString, Task, Window,
};
use std::path::PathBuf;

actions!(nimt_changes, [CommitBackspace, CommitEnter, CommitPaste]);


/// Clicked a changed file: open this absolute path.
pub struct OpenChanged(pub PathBuf);
/// Clicked a changed file's "diff" link: open its structural diff.
pub struct OpenDiffFor(pub PathBuf);
/// A commit succeeded (HEAD moved).
pub struct Committed;

pub struct ChangesPanel {
    /// Any path inside the repo (the workspace root).
    start: Option<PathBuf>,
    root: Option<PathBuf>,
    files: Vec<ChangedFile>,
    message: String,
    note: Option<String>,
    busy: bool,
    /// Open tabs with unsaved edits (set by the workspace): commit snapshots
    /// the disk, so it waits until they are saved.
    unsaved: usize,
    focus: FocusHandle,
    task: Option<Task<()>>,
}

impl EventEmitter<OpenChanged> for ChangesPanel {}
impl EventEmitter<Committed> for ChangesPanel {}
impl EventEmitter<OpenDiffFor> for ChangesPanel {}

impl ChangesPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        ChangesPanel {
            start: None,
            root: None,
            files: Vec::new(),
            message: String::new(),
            note: None,
            busy: false,
            unsaved: 0,
            focus: cx.focus_handle(),
            task: None,
        }
    }

    pub fn set_start(&mut self, start: PathBuf, cx: &mut Context<Self>) {
        if self.start.as_ref() != Some(&start) {
            self.start = Some(start);
            self.refresh(cx);
        }
    }

    pub fn root(&self) -> Option<&std::path::Path> {
        self.root.as_deref()
    }

    pub fn files(&self) -> &[ChangedFile] {
        &self.files
    }

    /// Recompute the change list on a background thread.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(start) = self.start.clone() else { return };
        self.task = Some(cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { load_changes(&start) }).await;
            let _ = this.update(cx, |p, cx| {
                match res {
                    Ok((root, files)) => {
                        p.root = Some(root);
                        p.files = files;
                    }
                    Err(_) => {
                        // Not a repo (or unreadable): show nothing.
                        p.root = None;
                        p.files.clear();
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn focus_commit(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    pub fn set_unsaved(&mut self, n: usize, cx: &mut Context<Self>) {
        if n != self.unsaved {
            self.unsaved = n;
            cx.notify();
        }
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        let Some(start) = self.start.clone() else { return };
        if self.busy {
            return;
        }
        if self.unsaved > 0 {
            let n = self.unsaved;
            self.note = Some(format!("{n} open file(s) have unsaved changes: save them first (commit uses the files on disk)"));
            cx.notify();
            return;
        }
        let message = self.message.clone();
        self.busy = true;
        self.note = Some("committing...".to_string());
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { commit_all(&start, &message) }).await;
            let _ = this.update(cx, |p, cx| {
                p.busy = false;
                match res {
                    Ok(h) => {
                        p.message.clear();
                        p.note = Some(format!("committed {h}"));
                        cx.emit(Committed);
                    }
                    Err(e) => p.note = Some(e),
                }
                p.refresh(cx);
                cx.notify();
            });
        }));
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = typed_text(e) {
            self.message.push_str(t);
            cx.notify();
        }
    }
    fn backspace(&mut self, _: &CommitBackspace, _: &mut Window, cx: &mut Context<Self>) {
        self.message.pop();
        cx.notify();
    }
    fn enter(&mut self, _: &CommitEnter, _: &mut Window, cx: &mut Context<Self>) {
        self.commit(cx);
    }
    fn paste(&mut self, _: &CommitPaste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.message.push_str(&one_line(&t));
            cx.notify();
        }
    }
}

impl Render for ChangesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().flex_none();
        if self.files.is_empty() {
            let t = if self.root.is_some() { "no changes" } else { "not in a nimt repo" };
            list = list.child(div().px_2().text_color(rgb(theme::p().dim)).child(t));
        }
        for f in &self.files {
            let abs = self.root.as_ref().map(|r| r.join(&f.path));
            let diff_abs = abs.clone().filter(|_| f.status == 'M');
            let color = match f.status {
                'A' => theme::p().added,
                'D' => theme::p().deleted,
                _ => theme::p().modified,
            };
            let mut row = div().flex().flex_col().pb_1().child(
                div()
                    .px_2()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .hover(|s| s.bg(rgb(theme::p().hover)))
                    .when_some(abs, |d, abs| {
                        d.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |_, _, _, cx| cx.emit(OpenChanged(abs.clone()))),
                        )
                    })
                    .child(div().text_color(rgb(color)).child(SharedString::from(f.status.to_string())))
                    .child(div().flex_1().min_w_0().overflow_hidden().text_color(rgb(theme::p().fg)).child(SharedString::from(f.path.clone())))
                    .when_some(diff_abs, |d, abs| {
                        d.child(
                            div()
                                .flex_none()
                                .text_color(rgb(theme::p().accent))
                                .hover(|s| s.underline())
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.emit(OpenDiffFor(abs.clone()))
                                    }),
                                )
                                .child("diff"),
                        )
                    }),
            );
            for l in &f.lines {
                row = row.child(
                    div().pl(px(24.)).whitespace_nowrap().overflow_hidden().text_color(rgb(theme::p().dim)).child(SharedString::from(l.clone())),
                );
            }
            list = list.child(row);
        }
        let focused = self.focus.is_focused(window);
        let field = div()
            .key_context("CommitMsg")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::paste))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, _| window.focus(&this.focus)))
            .flex_1()
            .min_w_0()
            .px_1()
            .border_1()
            .border_color(rgb(if focused { theme::p().accent } else { theme::p().border }))
            .whitespace_nowrap()
            .overflow_hidden()
            .text_color(rgb(if self.message.is_empty() { theme::p().dim } else { theme::p().fg }))
            .child(if self.message.is_empty() {
                SharedString::from("commit message")
            } else {
                SharedString::from(self.message.clone())
            });
        let button = div()
            .px_2()
            .border_1()
            .border_color(rgb(theme::p().border))
            .text_color(rgb(theme::p().accent))
            .hover(|s| s.bg(rgb(theme::p().hover)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.commit(cx)))
            .child("Commit");
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div().px_2().py_1().text_color(rgb(theme::p().dim)).child(SharedString::from(format!("CHANGES ({})", self.files.len()))),
            )
            .child(crate::panels::scroll("changes", list))
            .children(self.note.clone().map(|n| div().px_2().text_color(rgb(theme::p().dim)).child(SharedString::from(n))))
            .child(div().flex().flex_row().gap_1().px_2().py_1().child(field).child(button))
    }
}
