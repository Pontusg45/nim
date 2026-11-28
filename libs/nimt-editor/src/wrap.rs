//! Soft-wrap model: maps buffer lines to visual rows. Pure (no gpui), so it
//! is unit tested here. Columns are display columns: one per char, except a
//! tab, which counts `tab` columns (the view passes 1: tabs are not
//! expanded when painting).

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

/// The visual rows of one buffer line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineRows {
    /// Byte ranges within the line; never empty (an empty line has `0..0`).
    pub rows: Vec<Range<usize>>,
    /// Columns continuation rows (not the first) are indented by: the
    /// line's leading whitespace, capped at half the width.
    pub indent: usize,
}

fn char_cols(c: char, tab: usize) -> usize {
    if c == '\t' { tab.max(1) } else { 1 }
}

fn cols_of(text: &str, tab: usize) -> usize {
    text.chars().map(|c| char_cols(c, tab)).sum()
}

fn leading_cols(text: &str, tab: usize) -> usize {
    text.chars().take_while(|c| *c == ' ' || *c == '\t').map(|c| char_cols(c, tab)).sum()
}

/// Break `text` into rows of at most `cols` columns: after the last
/// whitespace that fits, else mid-token. `cols == 0` means no wrapping.
pub fn rows_for_line(text: &str, cols: usize, tab: usize) -> LineRows {
    if cols == 0 {
        return LineRows { rows: vec![0..text.len()], indent: 0 };
    }
    let indent = if cols >= 2 { leading_cols(text, tab).min(cols / 2) } else { 0 };
    let mut rows = Vec::new();
    let mut start = 0;
    let mut budget = cols;
    loop {
        let mut w = 0;
        let mut last_break: Option<usize> = None;
        let mut broke = false;
        for (i, c) in text[start..].char_indices() {
            let cw = char_cols(c, tab);
            if w > 0 && w + cw > budget {
                let p = start + i;
                let k = last_break.filter(|k| *k > start).unwrap_or(p);
                rows.push(start..k);
                start = k;
                broke = true;
                break;
            }
            w += cw;
            if c.is_whitespace() {
                last_break = Some(start + i + c.len_utf8());
            }
        }
        if !broke {
            rows.push(start..text.len());
            break;
        }
        budget = cols - indent;
    }
    LineRows { rows, indent }
}

/// Display column of byte `byte` of `text` within the row `range`
/// (`indent` is the row's own indent: 0 for a first row).
pub fn col_in_row(text: &str, range: &Range<usize>, indent: usize, byte: usize, tab: usize) -> usize {
    let b = byte.clamp(range.start, range.end).min(text.len());
    indent + cols_of(text.get(range.start..b).unwrap_or(""), tab)
}

/// Where a cursor sits at the end of a row: before a trailing whitespace
/// char of a non-last row (the break char), else at the row's end.
pub fn row_cursor_end(text: &str, range: &Range<usize>, last: bool) -> usize {
    if last {
        return range.end;
    }
    match text.get(range.start..range.end).unwrap_or("").chars().next_back() {
        Some(c) if c.is_whitespace() && range.end - c.len_utf8() >= range.start => range.end - c.len_utf8(),
        _ => range.end,
    }
}

/// Byte (within the line) at display column `x` of a row.
pub fn offset_in_row(text: &str, range: &Range<usize>, indent: usize, x: usize, last: bool, tab: usize) -> usize {
    let target = x.saturating_sub(indent);
    let limit = row_cursor_end(text, range, last);
    let mut acc = 0;
    let mut pos = range.start;
    for c in text.get(range.start..limit).unwrap_or("").chars() {
        let cw = char_cols(c, tab);
        if acc >= target || (acc + cw > target && (target - acc) * 2 < cw) {
            break;
        }
        acc += cw;
        pos += c.len_utf8();
    }
    pos
}

#[derive(Default, Clone)]
pub struct WrapMap {
    cols: usize,
    tab: usize,
    lines: Vec<Arc<LineRows>>,
    /// `first[l]` is the first visual row of line `l`; one extra entry holds
    /// the total.
    first: Vec<usize>,
    cache: HashMap<u64, Arc<LineRows>>,
}

fn key(text: &str, cols: usize, tab: usize) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    cols.hash(&mut h);
    tab.hash(&mut h);
    h.finish()
}

impl WrapMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    /// Re-wrap `lines` at `cols` columns. Lines whose (text, width) was seen
    /// in the previous build reuse their rows; the cache keeps only what
    /// this build used.
    pub fn rebuild<S: AsRef<str>>(&mut self, lines: impl Iterator<Item = S>, cols: usize, tab: usize) {
        self.cols = cols;
        self.tab = tab;
        let mut next: HashMap<u64, Arc<LineRows>> = HashMap::new();
        self.lines.clear();
        self.first.clear();
        let mut total = 0;
        for l in lines {
            let text = l.as_ref();
            let k = key(text, cols, tab);
            let rows = match next.get(&k).or_else(|| self.cache.get(&k)) {
                Some(r) => r.clone(),
                None => Arc::new(rows_for_line(text, cols, tab)),
            };
            next.entry(k).or_insert_with(|| rows.clone());
            self.first.push(total);
            total += rows.rows.len();
            self.lines.push(rows);
        }
        self.first.push(total);
        self.cache = next;
    }

    pub fn total_rows(&self) -> usize {
        self.first.last().copied().unwrap_or(0)
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn rows_of_line(&self, line: usize) -> &LineRows {
        &self.lines[line.min(self.lines.len().saturating_sub(1))]
    }

    pub fn first_row(&self, line: usize) -> usize {
        self.first.get(line).copied().unwrap_or_else(|| self.total_rows())
    }

    /// (line, index of the row within the line) of a visual row (clamped).
    pub fn locate(&self, row: usize) -> (usize, usize) {
        if self.lines.is_empty() {
            return (0, 0);
        }
        let row = row.min(self.total_rows().saturating_sub(1));
        let line = self.first[..self.lines.len()].partition_point(|&f| f <= row) - 1;
        (line, row - self.first[line])
    }

    /// (line, byte range, indent, is-last-row-of-line) of a visual row.
    pub fn row(&self, row: usize) -> (usize, Range<usize>, usize, bool) {
        let (line, i) = self.locate(row);
        let lr = &self.lines[line];
        (line, lr.rows[i].clone(), if i > 0 { lr.indent } else { 0 }, i + 1 == lr.rows.len())
    }

    /// (visual row, display column) of byte `byte` of line `line`. A byte on
    /// a wrap boundary belongs to the row that starts there.
    pub fn to_visual(&self, line: usize, text: &str, byte: usize) -> (usize, usize) {
        let lr = self.rows_of_line(line);
        let i = lr.rows.iter().position(|r| byte < r.end).unwrap_or(lr.rows.len() - 1);
        let indent = if i > 0 { lr.indent } else { 0 };
        (self.first_row(line) + i, col_in_row(text, &lr.rows[i], indent, byte, self.tab))
    }

    /// (line, byte within the line) at display column `x` of visual `row`.
    pub fn from_visual(&self, row: usize, x: usize, text: &str) -> (usize, usize) {
        let (line, range, indent, last) = self.row(row);
        (line, offset_in_row(text, &range, indent, x, last, self.tab))
    }

    /// Move `delta` visual rows from (`line`, `byte`), keeping column `goal`
    /// (default: the current one). Returns (line, byte, goal).
    pub fn move_vertical(
        &self,
        text_of: &dyn Fn(usize) -> String,
        line: usize,
        byte: usize,
        delta: isize,
        goal: Option<usize>,
    ) -> (usize, usize, usize) {
        let (row, x) = self.to_visual(line, &text_of(line), byte);
        let goal = goal.unwrap_or(x);
        let last = self.total_rows().saturating_sub(1) as isize;
        let target = (row as isize + delta).clamp(0, last) as usize;
        let (tl, _) = self.locate(target);
        let (l, b) = self.from_visual(target, goal, &text_of(tl));
        (l, b, goal)
    }

    /// Home: the start of the visual row; when already there, the line start.
    pub fn home(&self, line: usize, byte: usize) -> usize {
        let lr = self.rows_of_line(line);
        let i = lr.rows.iter().position(|r| byte < r.end).unwrap_or(lr.rows.len() - 1);
        let s = lr.rows[i].start;
        if byte == s { 0 } else { s }
    }

    /// End: the end of the visual row; when already there, the line end.
    pub fn end(&self, line: usize, text: &str, byte: usize) -> usize {
        let lr = self.rows_of_line(line);
        let i = lr.rows.iter().position(|r| byte < r.end).unwrap_or(lr.rows.len() - 1);
        let e = row_cursor_end(text, &lr.rows[i], i + 1 == lr.rows.len());
        if byte == e { text.len() } else { e }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(t: &str, cols: usize) -> Vec<&str> {
        rows_for_line(t, cols, 1).rows.iter().map(|r| &t[r.clone()]).collect()
    }

    #[test]
    fn empty_and_short() {
        assert_eq!(rows_for_line("", 10, 1).rows, vec![0..0]);
        assert_eq!(texts("hello", 10), vec!["hello"]);
        assert_eq!(texts("0123456789", 10), vec!["0123456789"]);
    }

    #[test]
    fn breaks_at_words() {
        assert_eq!(texts("aaa bbb ccc", 8), vec!["aaa bbb ", "ccc"]);
        assert_eq!(texts("aaa bbbbbb ccc", 8), vec!["aaa ", "bbbbbb ", "ccc"]);
    }

    #[test]
    fn long_token_hard_breaks() {
        assert_eq!(texts("abcdefghijkl", 5), vec!["abcde", "fghij", "kl"]);
        assert_eq!(texts("ab cdefghijkl", 5), vec!["ab ", "cdefg", "hijkl"]);
    }

    #[test]
    fn multibyte_is_char_safe() {
        let t = "åäö日本語ééé";
        let rows = rows_for_line(t, 4, 1).rows;
        for r in &rows {
            assert!(t.is_char_boundary(r.start) && t.is_char_boundary(r.end));
            assert!(t[r.clone()].chars().count() <= 4);
        }
        assert_eq!(rows.last().unwrap().end, t.len());
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn tabs_count_tab_cols() {
        let t = "\tab\tcd";
        let rows = rows_for_line(t, 6, 4).rows;
        let widths: Vec<usize> = rows.iter().map(|r| cols_of(&t[r.clone()], 4)).collect();
        assert!(widths.iter().all(|w| *w <= 6 + 0), "{widths:?}");
        assert_eq!(rows.last().unwrap().end, t.len());
        // A tab wider than the row still makes progress.
        assert_eq!(rows_for_line("\t\t\t", 2, 4).rows.len(), 3);
    }

    #[test]
    fn continuation_indent() {
        let lr = rows_for_line("    aaaa bbbb cccc", 10, 1);
        assert_eq!(lr.indent, 4);
        // continuation rows have 6 columns
        assert!(lr.rows[1..].iter().all(|r| r.len() <= 6));
        // indent is capped so rows always have room
        assert_eq!(rows_for_line("          x", 4, 1).indent, 2);
    }

    #[test]
    fn row_map_and_roundtrip() {
        let lines = ["short", "aaa bbb ccc ddd eee", "", "日本語 日本語 日本語"];
        let mut m = WrapMap::new();
        m.rebuild(lines.iter(), 8, 1);
        assert_eq!(m.line_count(), 4);
        assert_eq!(m.first_row(0), 0);
        assert_eq!(m.first_row(1), 1);
        let n1 = m.rows_of_line(1).rows.len();
        assert_eq!(m.first_row(2), 1 + n1);
        assert_eq!(m.total_rows(), m.first_row(3) + m.rows_of_line(3).rows.len());
        for (l, text) in lines.iter().enumerate() {
            for (b, _) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
                let (row, x) = m.to_visual(l, text, b);
                let (l2, b2) = m.from_visual(row, x, text);
                let (row2, _) = m.to_visual(l2, lines[l2], b2);
                assert_eq!(l2, l);
                // A byte that is a row's end (non-last) maps into the next row;
                // everything else round-trips exactly (or onto the row's cursor end).
                assert_eq!(row2, row, "line {l} byte {b}");
                let (_, range, _, last) = m.row(row);
                if b <= row_cursor_end(text, &range, last) {
                    assert_eq!(b2, b, "line {l} byte {b}");
                }
            }
        }
        for row in 0..m.total_rows() {
            let (l, i) = m.locate(row);
            assert_eq!(m.first_row(l) + i, row);
        }
    }

    #[test]
    fn boundary_belongs_to_next_row() {
        let mut m = WrapMap::new();
        m.rebuild(["abcdefghij"].iter(), 5, 1);
        assert_eq!(m.to_visual(0, "abcdefghij", 5), (1, 0));
        assert_eq!(m.to_visual(0, "abcdefghij", 10), (1, 5));
        assert_eq!(m.to_visual(0, "abcdefghij", 4), (0, 4));
    }

    #[test]
    fn vertical_across_wrapped_lines_keeps_goal() {
        let lines = vec!["abcdefghij".to_string(), "xy".to_string(), "0123456789".to_string()];
        let text_of = |l: usize| lines[l].clone();
        let mut m = WrapMap::new();
        m.rebuild(lines.iter(), 5, 1); // rows: abcde fghij | xy | 01234 56789
        assert_eq!(m.total_rows(), 5);
        // line 0 byte 3 (row 0, x 3) -> down: row 1 x 3 -> byte 8
        let (l, b, g) = m.move_vertical(&text_of, 0, 3, 1, None);
        assert_eq!((l, b, g), (0, 8, 3));
        // down again: "xy" clamps to its end, goal stays 3
        let (l, b, g) = m.move_vertical(&text_of, l, b, 1, Some(g));
        assert_eq!((l, b, g), (1, 2, 3));
        // down: line 2 row 0 at x 3
        let (l, b, g) = m.move_vertical(&text_of, l, b, 1, Some(g));
        assert_eq!((l, b, g), (2, 3, 3));
        // down: line 2 row 1
        let (l, b, g) = m.move_vertical(&text_of, l, b, 1, Some(g));
        assert_eq!((l, b), (2, 8));
        // clamp at the end; up by several rows
        assert_eq!(m.move_vertical(&text_of, l, b, 10, Some(g)).1, 8);
        assert_eq!(m.move_vertical(&text_of, l, b, -4, Some(g)), (0, 3, 3));
        assert_eq!(m.move_vertical(&text_of, 0, 3, -1, None).1, 3);
    }

    #[test]
    fn home_end_visual_then_line() {
        let t = "aaaa bbbb cccc";
        let mut m = WrapMap::new();
        m.rebuild([t].iter(), 5, 1); // "aaaa ", "bbbb ", "cccc"
        // cursor in the middle row
        assert_eq!(m.home(0, 7), 5);
        assert_eq!(m.home(0, 5), 0);
        assert_eq!(m.end(0, t, 7), 9); // before the trailing space
        assert_eq!(m.end(0, t, 9), t.len());
        // last row: end is the line end
        assert_eq!(m.end(0, t, 11), t.len());
        assert_eq!(m.home(0, 0), 0);
    }

    #[test]
    fn rebuild_reuses_unchanged_lines() {
        let mut m = WrapMap::new();
        m.rebuild(["aaa bbb", "ccc ddd"].iter(), 4, 1);
        let before = m.lines[1].clone();
        m.rebuild(["aaa bbb edited", "ccc ddd"].iter(), 4, 1);
        assert!(Arc::ptr_eq(&before, &m.lines[1]));
        assert_eq!(m.cache.len(), 2);
        // a width change recomputes
        m.rebuild(["aaa bbb edited", "ccc ddd"].iter(), 40, 1);
        assert_eq!(m.total_rows(), 2);
    }

    #[test]
    fn click_past_row_end_stays_on_row() {
        let t = "aaaa bbbb";
        let mut m = WrapMap::new();
        m.rebuild([t].iter(), 5, 1);
        assert_eq!(m.from_visual(0, 50, t), (0, 4));
        assert_eq!(m.from_visual(1, 50, t), (0, 9));
    }
}
