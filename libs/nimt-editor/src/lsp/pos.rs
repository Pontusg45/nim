//! Conversions between byte offsets and LSP positions (line + character in
//! the negotiated encoding).

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16,
}

impl Encoding {
    /// From the server's `capabilities.positionEncoding` (absent: utf-16).
    pub fn from_capabilities(caps: &Value) -> Encoding {
        match caps.get("positionEncoding").and_then(Value::as_str) {
            Some("utf-8") => Encoding::Utf8,
            _ => Encoding::Utf16,
        }
    }
}

/// Length of `s` in `enc` units.
pub fn units(s: &str, enc: Encoding) -> usize {
    match enc {
        Encoding::Utf8 => s.len(),
        Encoding::Utf16 => s.chars().map(char::len_utf16).sum(),
    }
}

/// Byte index in `line` of the character at `units` (clamped to the line;
/// a position inside a character rounds down to its start).
pub fn byte_at(line: &str, units_in: usize, enc: Encoding) -> usize {
    let mut used = 0;
    for (i, c) in line.char_indices() {
        let w = match enc {
            Encoding::Utf8 => c.len_utf8(),
            Encoding::Utf16 => c.len_utf16(),
        };
        if used + w > units_in {
            return i;
        }
        used += w;
    }
    line.len()
}

/// Line starts of a text, for offset <-> position conversion.
pub struct LineIndex<'a> {
    text: &'a str,
    starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    pub fn new(text: &'a str) -> LineIndex<'a> {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        LineIndex { text, starts }
    }

    pub fn line_count(&self) -> usize {
        self.starts.len()
    }

    /// Text of `line` without its line break (empty past the end).
    pub fn line(&self, line: usize) -> &'a str {
        let Some(&s) = self.starts.get(line) else { return "" };
        let e = self.starts.get(line + 1).copied().unwrap_or(self.text.len());
        self.text[s..e].trim_end_matches(['\n', '\r'])
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.starts.get(line).copied().unwrap_or(self.text.len())
    }

    /// (line, character) of a byte offset.
    pub fn position(&self, offset: usize, enc: Encoding) -> (u32, u32) {
        let offset = offset.min(self.text.len());
        let line = self.starts.partition_point(|&s| s <= offset) - 1;
        let l = self.line(line);
        let col = (offset - self.starts[line]).min(l.len());
        let col = (0..=col).rev().find(|&c| l.is_char_boundary(c)).unwrap_or(0);
        (line as u32, units(&l[..col], enc) as u32)
    }

    /// Byte offset of (line, character); past the last line is the end of text.
    pub fn offset(&self, line: u32, character: u32, enc: Encoding) -> usize {
        let line = line as usize;
        if line >= self.starts.len() {
            return self.text.len();
        }
        self.starts[line] + byte_at(self.line(line), character as usize, enc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 'é' = 2 bytes / 1 utf16, '😀' = 4 bytes / 2 utf16, '日' = 3 bytes / 1 utf16
    const T: &str = "aé😀日z\nsecond\r\n日本\n";

    #[test]
    fn units_per_encoding() {
        assert_eq!(units("aé😀日z", Encoding::Utf8), 1 + 2 + 4 + 3 + 1);
        assert_eq!(units("aé😀日z", Encoding::Utf16), 1 + 1 + 2 + 1 + 1);
    }

    #[test]
    fn position_of_offsets() {
        let ix = LineIndex::new(T);
        let after_emoji = 1 + 2 + 4;
        assert_eq!(ix.position(after_emoji, Encoding::Utf8), (0, 7));
        assert_eq!(ix.position(after_emoji, Encoding::Utf16), (0, 4));
        let line2 = T.find("日本").unwrap();
        assert_eq!(ix.position(line2 + 3, Encoding::Utf16), (2, 1));
        assert_eq!(ix.position(line2 + 3, Encoding::Utf8), (2, 3));
        // Inside a character rounds down to its start.
        assert_eq!(ix.position(2, Encoding::Utf16), (0, 1));
        assert_eq!(ix.position(T.len(), Encoding::Utf16), (3, 0));
    }

    #[test]
    fn offset_of_positions_round_trips() {
        let ix = LineIndex::new(T);
        for enc in [Encoding::Utf8, Encoding::Utf16] {
            for (off, _) in T.char_indices().chain(std::iter::once((T.len(), ' '))) {
                // Between the \r and \n of a CRLF is not a position.
                if off > 0 && T.as_bytes()[off - 1] == b'\r' {
                    continue;
                }
                let (l, c) = ix.position(off, enc);
                assert_eq!(ix.offset(l, c, enc), off, "{enc:?} offset {off}");
            }
        }
    }

    #[test]
    fn offset_clamps_and_rounds() {
        let ix = LineIndex::new(T);
        // Past the end of a line: the end of that line (before the \r\n).
        let l1_end = T.find("second").unwrap() + "second".len();
        assert_eq!(ix.offset(1, 999, Encoding::Utf16), l1_end);
        assert_eq!(ix.offset(99, 0, Encoding::Utf16), T.len());
        // utf-16 column 3 is in the middle of the emoji (cols 2..4): rounds down.
        assert_eq!(ix.offset(0, 3, Encoding::Utf16), 3);
    }

    #[test]
    fn negotiation() {
        use serde_json::json;
        assert_eq!(Encoding::from_capabilities(&json!({"positionEncoding": "utf-8"})), Encoding::Utf8);
        assert_eq!(Encoding::from_capabilities(&json!({"positionEncoding": "utf-16"})), Encoding::Utf16);
        assert_eq!(Encoding::from_capabilities(&json!({})), Encoding::Utf16);
    }
}
