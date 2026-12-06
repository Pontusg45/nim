use super::*;

impl EditorView {
    /// The window's close hook: true to close now, false when a prompt
    /// took over (the window closes after the answer).
    pub fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.buffer.is_dirty() {
            return true;
        }
        self.request_close(false, window, cx)
    }

    /// Quit (`quit`) or close this window, asking first when there are
    /// unsaved changes. Returns true when it went ahead right away.
    pub fn request_close(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.request_close_then(move |window, cx| finish_close(quit, window, cx), window, cx)
    }

    /// Ask about unsaved changes, then run `then` (not run on Cancel or a
    /// failed save). Returns true when `then` ran right away.
    pub fn request_close_then(
        &mut self,
        then: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.request_close_then_or(then, |_, _| {}, window, cx)
    }

    /// Like `request_close_then`, with `cancel` run when the user answers
    /// Cancel/Stay or the save fails.
    pub fn request_close_then_or(
        &mut self,
        then: impl Fn(&mut Window, &mut App) + 'static,
        cancel: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.buffer.is_dirty() {
            then(window, cx);
            return true;
        }
        if self.prompting {
            return false;
        }
        self.prompting = true;
        let msg = format!("Save changes to {}?", self.name);
        let rx = window.prompt(
            gpui::PromptLevel::Warning,
            &msg,
            Some("Your changes will be lost if you don't save them."),
            &CLOSE_ANSWERS,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = rx.await.ok();
            let _ = this.update_in(cx, |v, window, cx| {
                v.prompting = false;
                match answer.map_or(CloseAction::Stay, close_action) {
                    CloseAction::Stay => cancel(window, cx),
                    CloseAction::Proceed => then(window, cx),
                    CloseAction::SaveThenProceed => {
                        v.save_formatted(window, cx, move |_, ok, window, cx| {
                            if ok {
                                then(window, cx);
                            } else {
                                cancel(window, cx);
                            }
                        });
                    }
                }
            });
        })
        .detach();
        false
    }
}
