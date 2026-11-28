//! Shared key handling for the small single-line text inputs (switcher,
//! find bar, commit message).

use gpui::KeyDownEvent;

/// The printable text a key press types, if any (no command/ctrl/alt chords).
pub fn typed_text(e: &KeyDownEvent) -> Option<&str> {
    let m = &e.keystroke.modifiers;
    if m.platform || m.control || m.alt {
        return None;
    }
    let ch = e.keystroke.key_char.as_deref()?;
    (!ch.is_empty() && !ch.chars().any(char::is_control)).then_some(ch)
}

/// Clipboard text reduced to one line (newlines become spaces).
pub fn one_line(s: &str) -> String {
    s.replace("\r\n", " ").replace(['\n', '\r'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flattens_newlines() {
        assert_eq!(one_line("a\nb\r\nc"), "a b c");
    }
}
