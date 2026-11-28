//! Diagnostics: parsing `publishDiagnostics`, turning them into byte-range
//! marks for the view, and keeping those marks aligned across edits.

use super::pos::{Encoding, LineIndex};
use serde_json::Value;
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

impl Severity {
    fn from_lsp(n: Option<u64>) -> Severity {
        match n {
            Some(2) => Severity::Warning,
            Some(3) => Severity::Info,
            Some(4) => Severity::Hint,
            _ => Severity::Error,
        }
    }
}

/// A diagnostic as the server sent it (positions in the server's encoding).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub start: (u32, u32),
    pub end: (u32, u32),
    pub severity: Severity,
    pub message: String,
    pub source: Option<String>,
}

fn pos_of(v: &Value) -> Option<(u32, u32)> {
    Some((v.get("line")?.as_u64()? as u32, v.get("character")?.as_u64()? as u32))
}

/// A publish computed for document version `published` is stale when the
/// document has moved on (servers that send no version are never stale).
pub fn is_stale(published: Option<i64>, current: i32) -> bool {
    published.is_some_and(|v| v < i64::from(current))
}

/// `(uri, version, diagnostics)` of a `textDocument/publishDiagnostics`
/// notification.
pub fn parse_publish(params: &Value) -> Option<(String, Option<i64>, Vec<Diagnostic>)> {
    let uri = params.get("uri")?.as_str()?.to_string();
    let list = params.get("diagnostics")?.as_array()?;
    let diags = list
        .iter()
        .filter_map(|d| {
            let r = d.get("range")?;
            Some(Diagnostic {
                start: pos_of(r.get("start")?)?,
                end: pos_of(r.get("end")?)?,
                severity: Severity::from_lsp(d.get("severity").and_then(Value::as_u64)),
                message: d.get("message")?.as_str()?.to_string(),
                source: d.get("source").and_then(Value::as_str).map(str::to_string),
            })
        })
        .collect();
    let version = params.get("version").and_then(Value::as_i64);
    Some((uri, version, diags))
}

/// A diagnostic placed on the buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
}

/// Byte ranges for `diags` in `text`. Empty ranges grow to the next
/// character (or the previous one at a line end) so they stay visible.
pub fn to_marks(diags: &[Diagnostic], text: &str, enc: Encoding) -> Vec<Mark> {
    let ix = LineIndex::new(text);
    diags
        .iter()
        .map(|d| {
            let mut s = ix.offset(d.start.0, d.start.1, enc);
            let mut e = ix.offset(d.end.0, d.end.1, enc).max(s);
            if e == s {
                match text[s..].chars().next().filter(|c| *c != '\n' && *c != '\r') {
                    Some(c) => e = s + c.len_utf8(),
                    None => {
                        if let Some(c) = text[..s].chars().next_back().filter(|c| *c != '\n') {
                            s -= c.len_utf8();
                        }
                    }
                }
            }
            let msg = match &d.source {
                Some(src) => format!("{src}: {}", d.message),
                None => d.message.clone(),
            };
            Mark { range: s..e, severity: d.severity, message: msg }
        })
        .collect()
}

/// (errors, warnings).
pub fn counts(marks: &[Mark]) -> (usize, usize) {
    let n = |s: Severity| marks.iter().filter(|m| m.severity == s).count();
    (n(Severity::Error), n(Severity::Warning))
}

/// Status bar text for the counts (`None` when clean).
pub fn counts_text(marks: &[Mark]) -> Option<String> {
    let (e, w) = counts(marks);
    match (e, w) {
        (0, 0) => None,
        (e, 0) => Some(format!("{e} error{}", if e == 1 { "" } else { "s" })),
        (0, w) => Some(format!("{w} warning{}", if w == 1 { "" } else { "s" })),
        (e, w) => Some(format!("{e} error{}, {w} warning{}", if e == 1 { "" } else { "s" }, if w == 1 { "" } else { "s" })),
    }
}

/// Keep marks aligned after `range` was replaced by `new_len` bytes.
pub fn shift(marks: &mut [Mark], range: &Range<usize>, new_len: usize) {
    let map = |o: usize| -> usize {
        if o <= range.start {
            o
        } else if o >= range.end {
            o - range.len() + new_len
        } else {
            range.start + new_len.min(o - range.start)
        }
    };
    for m in marks.iter_mut() {
        m.range = map(m.range.start)..map(m.range.end).max(map(m.range.start));
    }
}

/// The most severe mark covering `offset`.
pub fn at(marks: &[Mark], offset: usize) -> Option<&Mark> {
    marks.iter().filter(|m| m.range.start <= offset && offset < m.range.end).min_by_key(|m| m.severity)
}

/// The most severe mark touching `lines` (byte range of one line).
pub fn worst_in(marks: &[Mark], line: Range<usize>) -> Option<Severity> {
    marks
        .iter()
        .filter(|m| m.range.start <= line.end && m.range.end > line.start)
        .map(|m| m.severity)
        .min()
}

/// Pieces of marks within one line, as `(range relative to line_start, severity)`.
pub fn line_underlines(marks: &[Mark], line_start: usize, len: usize) -> Vec<(Range<usize>, Severity)> {
    let end = line_start + len;
    let mut out: Vec<(Range<usize>, Severity)> = marks
        .iter()
        .filter(|m| m.range.start < end && m.range.end > line_start)
        .map(|m| (m.range.start.max(line_start) - line_start..m.range.end.min(end) - line_start, m.severity))
        .filter(|(r, _)| r.start < r.end)
        .collect();
    out.sort_by_key(|(r, s)| (r.start, *s));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn d(s: (u32, u32), e: (u32, u32), sev: Severity) -> Diagnostic {
        Diagnostic { start: s, end: e, severity: sev, message: "m".into(), source: None }
    }

    #[test]
    fn parses_publish() {
        let p = json!({"uri": "file:///a.rs", "diagnostics": [
            {"range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 5}},
             "severity": 2, "message": "unused", "source": "rustc"},
            {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "message": "bad"},
            {"nonsense": true}
        ]});
        let (uri, version, ds) = parse_publish(&p).unwrap();
        assert_eq!(uri, "file:///a.rs");
        assert_eq!(version, None);
        assert_eq!(ds.len(), 2);
        assert_eq!(ds[0].severity, Severity::Warning);
        assert_eq!(ds[0].source.as_deref(), Some("rustc"));
        assert_eq!(ds[1].severity, Severity::Error);
    }

    #[test]
    fn publishes_for_older_versions_are_stale() {
        let p = json!({"uri": "file:///a.rs", "version": 3, "diagnostics": []});
        assert_eq!(parse_publish(&p).unwrap().1, Some(3));
        assert!(is_stale(Some(3), 4));
        assert!(!is_stale(Some(4), 4));
        assert!(!is_stale(None, 9));
    }

    #[test]
    fn marks_use_server_encoding() {
        // "日😀x": utf-16 columns: 日 0..1, 😀 1..3, x 3..4
        let text = "ok\n日😀x\n";
        let ds = [d((1, 1), (1, 3), Severity::Error)];
        let m16 = to_marks(&ds, text, Encoding::Utf16);
        assert_eq!(&text[m16[0].range.clone()], "😀");
        let ds8 = [d((1, 3), (1, 7), Severity::Error)];
        let m8 = to_marks(&ds8, text, Encoding::Utf8);
        assert_eq!(&text[m8[0].range.clone()], "😀");
    }

    #[test]
    fn empty_ranges_stay_visible() {
        let text = "ab\ncd";
        let m = to_marks(&[d((0, 1), (0, 1), Severity::Error)], text, Encoding::Utf16);
        assert_eq!(&text[m[0].range.clone()], "b");
        // At a line end: the previous character.
        let m = to_marks(&[d((0, 2), (0, 2), Severity::Error)], text, Encoding::Utf16);
        assert_eq!(&text[m[0].range.clone()], "b");
        // Past the end of the document.
        let m = to_marks(&[d((9, 0), (9, 0), Severity::Error)], text, Encoding::Utf16);
        assert_eq!(&text[m[0].range.clone()], "d");
    }

    #[test]
    fn source_prefixes_message_and_counts_text() {
        let mut x = d((0, 0), (0, 1), Severity::Warning);
        x.source = Some("rustc".into());
        let marks = to_marks(&[x, d((0, 0), (0, 1), Severity::Error), d((0, 0), (0, 1), Severity::Hint)], "ab", Encoding::Utf16);
        assert_eq!(marks[0].message, "rustc: m");
        assert_eq!(counts(&marks), (1, 1));
        assert_eq!(counts_text(&marks).as_deref(), Some("1 error, 1 warning"));
        assert_eq!(counts_text(&marks[2..]), None);
    }

    #[test]
    fn shifting_across_edits() {
        let mk = |r: Range<usize>| Mark { range: r, severity: Severity::Error, message: String::new() };
        let mut ms = [mk(0..2), mk(5..8), mk(3..9)];
        // Insert 3 bytes at 4 (empty range).
        shift(&mut ms, &(4..4), 3);
        assert_eq!(ms[0].range, 0..2);
        assert_eq!(ms[1].range, 8..11);
        assert_eq!(ms[2].range, 3..12);
        // Delete 6..10.
        let mut ms = [mk(5..8), mk(12..14)];
        shift(&mut ms, &(6..10), 0);
        assert_eq!(ms[0].range, 5..6);
        assert_eq!(ms[1].range, 8..10);
    }

    #[test]
    fn lookups() {
        let marks = vec![
            Mark { range: 2..6, severity: Severity::Warning, message: "w".into() },
            Mark { range: 4..5, severity: Severity::Error, message: "e".into() },
        ];
        assert_eq!(at(&marks, 4).unwrap().message, "e");
        assert_eq!(at(&marks, 3).unwrap().message, "w");
        assert!(at(&marks, 6).is_none());
        assert_eq!(worst_in(&marks, 0..3), Some(Severity::Warning));
        assert_eq!(worst_in(&marks, 6..9), None);
        let u = line_underlines(&marks, 3, 10);
        assert_eq!(u, vec![(0..3, Severity::Warning), (1..2, Severity::Error)]);
    }
}
