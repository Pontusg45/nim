use gpui::{
    px, size, App, AppContext, Application, Bounds, KeyBinding, Focusable, WindowBounds, WindowOptions,
};
use nimt_core::Language;
use nimt_editor::buffer::Buffer;
use nimt_store::Repo;
use std::path::{Path, PathBuf};

use nimt_editor::view::*;

/// `None`: no gutter (no repo, or HEAD lookup failed with a warning).
/// `Some(None)`: in a repo but the file is not in HEAD (every line is Added).
fn load_head(file: &Path) -> Option<Option<String>> {
    let parent = match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let repo = Repo::open(&parent).ok()?;
    let warn = |what: &str| eprintln!("nimt-editor: no gutter: {what}");
    let rel = match repo.rel_path(file) {
        Ok(r) => r,
        Err(nimt_store::Error::OutsideRepo(_)) => {
            warn("file is outside the repository root");
            return None;
        }
        Err(e) => {
            warn(&format!("cannot resolve {}: {e}", file.display()));
            return None;
        }
    };
    match repo.read_file(None, &rel) {
        Ok(None) => Some(None),
        Ok(Some(bytes)) => match String::from_utf8(bytes) {
            Ok(s) => Some(Some(s)),
            Err(_) => {
                warn("HEAD version is not valid UTF-8");
                None
            }
        },
        Err(e) => {
            warn(&format!("reading HEAD failed: {e}"));
            None
        }
    }
}

fn main() {
    let Some(arg) = std::env::args().nth(1) else {
        eprintln!("usage: nimt-editor <file>");
        std::process::exit(2);
    };
    let file = PathBuf::from(arg);
    let buffer = if file.exists() {
        match Buffer::open(&file) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("nimt-editor: cannot read {}: {e}", file.display());
                std::process::exit(1);
            }
        }
    } else {
        Buffer::from_text("").with_path(&file)
    };
    let lang = Language::detect(&file);
    let head = load_head(&file);

    Application::new().run(move |cx: &mut App| {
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
            KeyBinding::new("f2", StartRename, None),
            KeyBinding::new("escape", CancelRename, None),
        ]);
        // Quit goes through the view so unsaved changes are asked about.
        cx.on_action(|_: &Quit, cx| {
            match cx.windows().into_iter().find_map(|w| w.downcast::<EditorView>()) {
                Some(w) => {
                    let _ = w.update(cx, |v, window, cx| v.request_close(true, window, cx));
                }
                None => cx.quit(),
            }
        });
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
                |_, cx| cx.new(|cx| EditorView::new(buffer, file, lang, head, cx)),
            )
            .unwrap();
        window
            .update(cx, |view, window, cx| {
                window.focus(&view.focus_handle(cx));
                let entity = cx.entity();
                window.on_window_should_close(cx, move |window, cx| {
                    entity.update(cx, |v, cx| v.should_close(window, cx))
                });
                cx.activate(true);
            })
            .unwrap();
    });
}
