use futures::StreamExt;
use gpui::{px, size, App, AppContext, Application, Bounds, KeyBinding, WindowBounds, WindowOptions};
use nimt_editor::recent::{most_recent_existing, recent_file, url_to_path};
use nimt_editor::changes_panel::{CommitBackspace, CommitEnter, CommitPaste};
use nimt_editor::project_search::*;
use nimt_editor::view::*;
use nimt_editor::workspace::*;
use std::path::PathBuf;

fn main() {
    let arg = std::env::args().nth(1).map(PathBuf::from);
    let (url_tx, mut url_rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
    let app = Application::new();
    app.on_open_urls(move |urls| {
        let _ = url_tx.unbounded_send(urls);
    });

    app.run(move |cx: &mut App| {
        // Load settings (and select the theme) before anything renders.
        let _ = nimt_editor::settings::current();
        cx.bind_keys([
            KeyBinding::new("left", Left, None),
            KeyBinding::new("right", Right, None),
            KeyBinding::new("up", Up, None),
            KeyBinding::new("down", Down, None),
            KeyBinding::new("shift-left", SelectLeft, None),
            KeyBinding::new("shift-right", SelectRight, None),
            KeyBinding::new("shift-up", SelectUp, None),
            KeyBinding::new("shift-down", SelectDown, None),
            KeyBinding::new("home", Home, None),
            KeyBinding::new("end", End, None),
            KeyBinding::new("backspace", Backspace, None),
            KeyBinding::new("delete", Delete, None),
            KeyBinding::new("enter", Enter, None),
            KeyBinding::new("tab", Tab, None),
            KeyBinding::new("alt-left", WordLeft, None),
            KeyBinding::new("alt-right", WordRight, None),
            KeyBinding::new("alt-shift-left", SelectWordLeft, None),
            KeyBinding::new("alt-shift-right", SelectWordRight, None),
            KeyBinding::new("cmd-left", LineStart, None),
            KeyBinding::new("cmd-right", LineEnd, None),
            KeyBinding::new("cmd-shift-left", SelectLineStart, None),
            KeyBinding::new("cmd-shift-right", SelectLineEnd, None),
            KeyBinding::new("cmd-up", DocStart, None),
            KeyBinding::new("cmd-down", DocEnd, None),
            KeyBinding::new("cmd-shift-up", SelectDocStart, None),
            KeyBinding::new("cmd-shift-down", SelectDocEnd, None),
            KeyBinding::new("pageup", PageUp, None),
            KeyBinding::new("pagedown", PageDown, None),
            KeyBinding::new("shift-pageup", SelectPageUp, None),
            KeyBinding::new("shift-pagedown", SelectPageDown, None),
            KeyBinding::new("alt-backspace", DeleteWordLeft, None),
            KeyBinding::new("cmd-backspace", DeleteToLineStart, None),
            KeyBinding::new("shift-tab", Dedent, None),
            KeyBinding::new("cmd-/", ToggleComment, None),
            KeyBinding::new("cmd-=", FontBigger, None),
            KeyBinding::new("cmd-+", FontBigger, None),
            KeyBinding::new("cmd-shift-=", FontBigger, None),
            KeyBinding::new("cmd--", FontSmaller, None),
            KeyBinding::new("cmd-0", FontReset, None),
            KeyBinding::new("cmd-a", SelectAll, None),
            KeyBinding::new("cmd-c", Copy, None),
            KeyBinding::new("cmd-x", Cut, None),
            KeyBinding::new("cmd-v", Paste, None),
            KeyBinding::new("cmd-z", Undo, None),
            KeyBinding::new("cmd-shift-z", Redo, None),
            KeyBinding::new("cmd-s", Save, None),
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("alt-up", ExpandSelection, None),
            KeyBinding::new("alt-down", ShrinkSelection, None),
            KeyBinding::new("alt-shift-up", MoveNodeUp, None),
            KeyBinding::new("alt-shift-down", MoveNodeDown, None),
            KeyBinding::new("cmd-shift-k", DeleteNode, None),
            KeyBinding::new("cmd-alt-m", ExtractFunction, None),
            KeyBinding::new("cmd-alt-left", SwapPrev, None),
            KeyBinding::new("cmd-alt-right", SwapNext, None),
            KeyBinding::new("cmd-alt-a", SelectSiblings, None),
            KeyBinding::new("cmd-shift-d", DuplicateStatement, None),
            KeyBinding::new("f2", StartRename, None),
            KeyBinding::new("f12", GotoDefinition, None),
            KeyBinding::new("f1", HoverInfo, None),
            KeyBinding::new("cmd-k cmd-i", HoverInfo, None),
            KeyBinding::new("ctrl-space", TriggerCompletion, None),
            KeyBinding::new("escape", CancelRename, None),
            KeyBinding::new("cmd-o", OpenFile, None),
            KeyBinding::new("cmd-w", CloseTab, None),
            KeyBinding::new("cmd-p", QuickOpen, None),
            KeyBinding::new("cmd-shift-]", NextTab, None),
            KeyBinding::new("cmd-shift-[", PrevTab, None),
            KeyBinding::new("cmd-d", AddNextOccurrence, None),
            KeyBinding::new("cmd-shift-l", SelectAllOccurrences, None),
            KeyBinding::new("alt-cmd-up", AddCursorAbove, None),
            KeyBinding::new("alt-cmd-down", AddCursorBelow, None),
            KeyBinding::new("cmd-f", Find, None),
            KeyBinding::new("cmd-g", FindNext, None),
            KeyBinding::new("cmd-shift-g", FindPrev, None),
            KeyBinding::new("ctrl-g", GotoLine, None),
            KeyBinding::new("cmd-shift-o", GotoSymbol, None),
            KeyBinding::new("enter", FindEnter, Some("FindBar")),
            KeyBinding::new("shift-enter", FindEnterPrev, Some("FindBar")),
            KeyBinding::new("tab", FindTab, Some("FindBar")),
            KeyBinding::new("backspace", FindBackspace, Some("FindBar")),
            KeyBinding::new("escape", FindClose, Some("FindBar")),
            KeyBinding::new("cmd-enter", FindReplaceAll, Some("FindBar")),
            KeyBinding::new("cmd-alt-c", FindToggleCase, Some("FindBar")),
            KeyBinding::new("cmd-v", FindPaste, Some("FindBar")),
            KeyBinding::new("enter", CommitEnter, Some("CommitMsg")),
            KeyBinding::new("backspace", CommitBackspace, Some("CommitMsg")),
            KeyBinding::new("cmd-v", CommitPaste, Some("CommitMsg")),
            KeyBinding::new("cmd-alt-b", ToggleBlame, None),
            KeyBinding::new("alt-z", ToggleSoftWrap, None),
            KeyBinding::new("cmd-alt-d", DiffWithHead, None),
            KeyBinding::new("cmd-[", OlderRevision, None),
            KeyBinding::new("cmd-]", NewerRevision, None),
            KeyBinding::new("cmd-alt-r", RestoreStatement, None),
            KeyBinding::new("cmd-\\", SplitPane, None),
            KeyBinding::new("cmd-1", FocusPane1, None),
            KeyBinding::new("cmd-2", FocusPane2, None),
            KeyBinding::new("cmd-3", FocusPane3, None),
            KeyBinding::new("ctrl-cmd-left", MoveTabLeft, None),
            KeyBinding::new("ctrl-cmd-right", MoveTabRight, None),
            KeyBinding::new("cmd-shift-e", ToggleFileTree, None),
            KeyBinding::new("cmd-b", ToggleFileTree, None),
            KeyBinding::new("cmd-shift-f", FindInProject, None),
            KeyBinding::new("up", SearchUp, Some("ProjectSearch")),
            KeyBinding::new("down", SearchDown, Some("ProjectSearch")),
            KeyBinding::new("enter", SearchConfirm, Some("ProjectSearch")),
            KeyBinding::new("escape", SearchClose, Some("ProjectSearch")),
            KeyBinding::new("backspace", SearchBackspace, Some("ProjectSearch")),
            KeyBinding::new("cmd-alt-c", SearchToggleCase, Some("ProjectSearch")),
            KeyBinding::new("cmd-v", SearchPaste, Some("ProjectSearch")),
            KeyBinding::new("cmd-alt-k", BookmarkSwitcher, None),
            KeyBinding::new("f8", NextConflict, None),
            KeyBinding::new("shift-f8", PrevConflict, None),
            KeyBinding::new("cmd-enter", SwitcherMerge, Some("Switcher")),
            KeyBinding::new("alt-enter", SwitcherCreate, Some("Switcher")),
            KeyBinding::new("up", SwitcherUp, Some("Switcher")),
            KeyBinding::new("down", SwitcherDown, Some("Switcher")),
            KeyBinding::new("enter", SwitcherConfirm, Some("Switcher")),
            KeyBinding::new("escape", SwitcherCancel, Some("Switcher")),
            KeyBinding::new("backspace", SwitcherBackspace, Some("Switcher")),
        ]);
        // Quit goes through the workspace so every dirty tab is asked about.
        cx.on_action(|_: &Quit, cx| {
            match cx.windows().into_iter().find_map(|w| w.downcast::<Workspace>()) {
                Some(w) => {
                    let _ = w.update(cx, |ws, window, cx| ws.request_quit(window, cx));
                }
                None => cx.quit(),
            }
        });
        // Stop language servers however the app quits.
        cx.on_app_quit(|cx| {
            nimt_editor::lsp::shutdown_all(cx);
            async {}
        })
        .detach();
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1220.), px(720.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| cx.new(Workspace::new),
            )
            .unwrap();
        let ws = window.entity(cx).unwrap();

        // Initial content: the argument, else the most recent file.
        let fallback = recent_file().and_then(|f| most_recent_existing(&f));
        ws.update(cx, |ws, cx| ws.start(arg, fallback, cx));

        // Files opened from Finder / `open -a`.
        let ws2 = ws.clone();
        cx.spawn(async move |cx| {
            while let Some(urls) = url_rx.next().await {
                let _ = cx.update(|cx| {
                    ws2.update(cx, |ws, cx| {
                        for u in &urls {
                            ws.open_path(&url_to_path(u), cx);
                        }
                    });
                    cx.activate(true);
                });
            }
        })
        .detach();

        window
            .update(cx, |_, window, cx| {
                let entity = cx.entity();
                window.on_window_should_close(cx, move |window, cx| {
                    entity.update(cx, |ws, cx| ws.should_close(window, cx))
                });
                cx.activate(true);
            })
            .unwrap();
    });
}
