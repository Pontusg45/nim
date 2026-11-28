//! Document synchronization: change events built from the view's edits, and
//! the server's sync capabilities.

use super::pos::{units, Encoding};
use serde_json::{json, Value};

/// A point in both server encodings (the encoding is only known once the
/// server has answered `initialize`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pt {
    pub line: u32,
    pub utf8: u32,
    pub utf16: u32,
}

impl Pt {
    /// `prefix` is the text of `line` before the point.
    pub fn new(line: usize, prefix: &str) -> Pt {
        Pt { line: line as u32, utf8: units(prefix, Encoding::Utf8) as u32, utf16: units(prefix, Encoding::Utf16) as u32 }
    }

    pub fn json(&self, enc: Encoding) -> Value {
        let character = match enc {
            Encoding::Utf8 => self.utf8,
            Encoding::Utf16 => self.utf16,
        };
        json!({"line": self.line, "character": character})
    }
}

/// One replacement, with `start`/`end` in the document as it was before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeEvent {
    pub start: Pt,
    pub end: Pt,
    pub text: String,
}

impl ChangeEvent {
    pub fn json(&self, enc: Encoding) -> Value {
        json!({"range": {"start": self.start.json(enc), "end": self.end.json(enc)}, "text": self.text})
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncKind {
    None,
    Full,
    Incremental,
}

/// What the server wants from `textDocument/didChange` / `didSave`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncCaps {
    pub kind: SyncKind,
    pub save: bool,
}

impl SyncCaps {
    pub fn from_capabilities(caps: &Value) -> SyncCaps {
        match caps.get("textDocumentSync") {
            Some(Value::Number(n)) => SyncCaps { kind: kind_of(n.as_u64()), save: false },
            Some(Value::Object(o)) => SyncCaps {
                kind: kind_of(o.get("change").and_then(Value::as_u64)),
                save: match o.get("save") {
                    Some(Value::Bool(b)) => *b,
                    Some(Value::Object(_)) => true,
                    _ => false,
                },
            },
            _ => SyncCaps { kind: SyncKind::None, save: false },
        }
    }
}

fn kind_of(n: Option<u64>) -> SyncKind {
    match n {
        Some(1) => SyncKind::Full,
        Some(2) => SyncKind::Incremental,
        _ => SyncKind::None,
    }
}

/// Server trigger characters for completion.
pub fn completion_triggers(caps: &Value) -> Vec<char> {
    caps.pointer("/completionProvider/triggerCharacters")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str()?.chars().next()).collect())
        .unwrap_or_default()
}

/// `contentChanges` for an incremental `didChange`.
pub fn incremental_params(changes: &[ChangeEvent], enc: Encoding) -> Value {
    Value::Array(changes.iter().map(|c| c.json(enc)).collect())
}

/// `contentChanges` for a full-sync `didChange`.
pub fn full_params(text: &str) -> Value {
    json!([{"text": text}])
}

#[cfg(test)]
mod tests {
    use super::super::pos::LineIndex;
    use super::*;

    /// Build the change for replacing `range` of `text` with `new`.
    fn change(text: &str, range: std::ops::Range<usize>, new: &str) -> ChangeEvent {
        let ix = LineIndex::new(text);
        let pt = |off: usize| {
            let (line, _) = ix.position(off, Encoding::Utf8);
            Pt::new(line as usize, &text[ix.line_start(line as usize)..off])
        };
        ChangeEvent { start: pt(range.start), end: pt(range.end), text: new.to_string() }
    }

    /// Apply a change as a server would.
    fn apply(text: &str, c: &ChangeEvent, enc: Encoding) -> String {
        let ix = LineIndex::new(text);
        let at = |p: &Pt| {
            let ch = if enc == Encoding::Utf8 { p.utf8 } else { p.utf16 };
            ix.offset(p.line, ch, enc)
        };
        let (s, e) = (at(&c.start), at(&c.end));
        format!("{}{}{}", &text[..s], c.text, &text[e..])
    }

    #[test]
    fn point_in_both_encodings() {
        let p = Pt::new(3, "a😀é");
        assert_eq!((p.utf8, p.utf16), (7, 4));
        assert_eq!(p.json(Encoding::Utf16), json!({"line": 3, "character": 4}));
        assert_eq!(p.json(Encoding::Utf8), json!({"line": 3, "character": 7}));
    }

    #[test]
    fn single_edit_on_multibyte_line() {
        let text = "let s = \"日本😀\";\nnext\n";
        let from = text.find('😀').unwrap();
        let c = change(text, from..from + 4, "x\ny");
        assert_eq!(c.start, Pt { line: 0, utf8: 15, utf16: 11 });
        assert_eq!(c.end, Pt { line: 0, utf8: 19, utf16: 13 });
        for enc in [Encoding::Utf8, Encoding::Utf16] {
            assert_eq!(apply(text, &c, enc), "let s = \"日本x\ny\";\nnext\n");
        }
        let j = c.json(Encoding::Utf16);
        assert_eq!(j["range"]["end"], json!({"line": 0, "character": 13}));
        assert_eq!(j["text"], "x\ny");
    }

    #[test]
    fn multi_edit_applied_last_first_matches_sequential_application() {
        // The view applies ascending edits back to front: each change is
        // relative to the text with the later ones already applied.
        let text = "é1\n日2\nz3\n";
        let edits = [(0..3, "AAA"), (3..7, ""), (8..9, "😀\n")];
        let mut expect = text.to_string();
        let mut cur = text.to_string();
        let mut changes = Vec::new();
        for (r, new) in edits.iter().rev() {
            changes.push(change(&cur, r.clone(), new));
            cur.replace_range(r.clone(), new);
            expect = cur.clone();
        }
        let mut doc = text.to_string();
        for c in &changes {
            doc = apply(&doc, c, Encoding::Utf16);
        }
        assert_eq!(doc, expect);
        let mut doc = text.to_string();
        for c in &changes {
            doc = apply(&doc, c, Encoding::Utf8);
        }
        assert_eq!(doc, expect);
    }

    #[test]
    fn insert_at_end_and_delete_across_lines() {
        let text = "ab\ncd";
        let c = change(text, 5..5, "!");
        assert_eq!(apply(text, &c, Encoding::Utf16), "ab\ncd!");
        let c = change(text, 1..4, "");
        assert_eq!(apply(text, &c, Encoding::Utf16), "ad");
        assert_eq!((c.start.line, c.end.line), (0, 1));
    }

    #[test]
    fn capabilities() {
        assert_eq!(SyncCaps::from_capabilities(&json!({"textDocumentSync": 1})).kind, SyncKind::Full);
        let c = SyncCaps::from_capabilities(&json!({"textDocumentSync": {"change": 2, "save": {}}}));
        assert_eq!((c.kind, c.save), (SyncKind::Incremental, true));
        assert_eq!(SyncCaps::from_capabilities(&json!({})).kind, SyncKind::None);
        let t = completion_triggers(&json!({"completionProvider": {"triggerCharacters": [".", "::"]}}));
        assert_eq!(t, vec!['.', ':']);
    }
}
