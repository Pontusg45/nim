//! Multi-cursor selection model and edit mapping. Pure: no gpui, no buffer.
//!
//! `Selections` is an ordered list of non-overlapping selections with one
//! primary. Text changes are described as one `MultiEdit` per selection
//! (ascending, in original coordinates); `final_selections` says where the
//! selections end up once all of them are applied.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn new(anchor: usize, head: usize) -> Selection {
        Selection { anchor, head }
    }
    pub fn caret(at: usize) -> Selection {
        Selection { anchor: at, head: at }
    }
    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }
    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
    pub fn range(&self) -> Range<usize> {
        self.start()..self.end()
    }
    pub fn reversed(&self) -> bool {
        self.head < self.anchor
    }
    fn from_range(r: Range<usize>, reversed: bool) -> Selection {
        if reversed { Selection::new(r.end, r.start) } else { Selection::new(r.start, r.end) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selections {
    sels: Vec<Selection>,
    primary: usize,
}

impl Selections {
    pub fn single(sel: Selection) -> Selections {
        Selections { sels: vec![sel], primary: 0 }
    }

    /// Build from any list (`primary` indexes it): sorted, with overlapping
    /// selections (and a caret touching another selection) merged.
    pub fn from_parts(sels: Vec<Selection>, primary: usize) -> Selections {
        if sels.is_empty() {
            return Selections::single(Selection::caret(0));
        }
        let primary = primary.min(sels.len() - 1);
        let mut items: Vec<(Selection, bool)> =
            sels.into_iter().enumerate().map(|(i, s)| (s, i == primary)).collect();
        items.sort_by_key(|(s, _)| (s.start(), s.end()));
        let mut out: Vec<(Selection, bool)> = Vec::with_capacity(items.len());
        for (next, np) in items {
            if let Some((cur, cp)) = out.last_mut() {
                let touch = next.start() == cur.end() && (cur.is_empty() || next.is_empty());
                if next.start() < cur.end() || touch {
                    let rev = if np { next.reversed() } else { cur.reversed() };
                    let r = cur.start()..cur.end().max(next.end());
                    let rev = rev && r.start != r.end;
                    *cur = Selection::from_range(r, rev);
                    *cp |= np;
                    continue;
                }
            }
            out.push((next, np));
        }
        let primary = out.iter().position(|(_, p)| *p).unwrap_or(0);
        Selections { sels: out.into_iter().map(|(s, _)| s).collect(), primary }
    }

    pub fn all(&self) -> &[Selection] {
        &self.sels
    }
    pub fn len(&self) -> usize {
        self.sels.len()
    }
    pub fn is_empty(&self) -> bool {
        self.sels.is_empty()
    }
    pub fn is_multi(&self) -> bool {
        self.sels.len() > 1
    }
    pub fn primary_index(&self) -> usize {
        self.primary
    }
    pub fn primary(&self) -> Selection {
        self.sels[self.primary]
    }

    /// Add `sel` and make it the primary.
    pub fn add(&self, sel: Selection) -> Selections {
        let mut v = self.sels.clone();
        v.push(sel);
        let p = v.len() - 1;
        Selections::from_parts(v, p)
    }

    pub fn collapse_to_primary(&self) -> Selections {
        Selections::single(self.primary())
    }

    /// Apply `f(index, selection)` to every selection, then re-normalize.
    pub fn map_each(&self, mut f: impl FnMut(usize, Selection) -> Selection) -> Selections {
        let v = self.sels.iter().enumerate().map(|(i, s)| f(i, *s)).collect();
        Selections::from_parts(v, self.primary)
    }

    /// The selections touching `[start, end]` (a line), cheaply, since the
    /// list is sorted and non-overlapping.
    pub fn in_range(&self, start: usize, end: usize) -> &[Selection] {
        let lo = self.sels.partition_point(|s| s.end() < start);
        let hi = self.sels.partition_point(|s| s.start() <= end);
        &self.sels[lo..hi.max(lo)]
    }

    pub fn overlaps(&self, r: &Range<usize>) -> bool {
        self.sels.iter().any(|s| s.range() == *r || (s.start() < r.end && r.start < s.end()))
    }

    /// Carry every selection through `edits` (ascending original ranges and
    /// the length of the text replacing each).
    pub fn map_through(&self, edits: &[(Range<usize>, usize)]) -> Selections {
        self.map_each(|_, s| {
            if s.is_empty() {
                Selection::caret(map_offset(s.head, edits, true))
            } else {
                let r = map_offset(s.start(), edits, false)..map_offset(s.end(), edits, true);
                Selection::from_range(r, s.reversed())
            }
        })
    }
}

/// Where `off` lands after `edits` (sorted, non-overlapping original ranges
/// with the inserted length). An offset inside a replaced range goes to its
/// start, or its end when `after`; at an insertion point `after` decides.
pub fn map_offset(off: usize, edits: &[(Range<usize>, usize)], after: bool) -> usize {
    let mut delta: isize = 0;
    for (r, ins) in edits {
        let shift = *ins as isize - r.len() as isize;
        if r.end < off || (r.end == off && !r.is_empty()) {
            delta += shift;
        } else if r.start > off {
            break;
        } else if r.is_empty() {
            if after {
                delta += shift;
            }
            break;
        } else if r.start == off {
            break;
        } else {
            let base = (r.start as isize + delta) as usize;
            return if after { base + ins } else { base };
        }
    }
    (off as isize + delta) as usize
}

/// One selection's replacement, plus where its selection lands relative to
/// the start of the replacement text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiEdit {
    pub range: Range<usize>,
    pub text: String,
    pub anchor_rel: usize,
    pub cursor_rel: usize,
}

impl MultiEdit {
    /// Replace `range` with `text`, leaving a caret after it.
    pub fn insert(range: Range<usize>, text: &str) -> MultiEdit {
        MultiEdit { range, text: text.to_string(), anchor_rel: text.len(), cursor_rel: text.len() }
    }
    /// Change nothing, but keep `sel` (whose current text is `text`).
    pub fn keep(sel: Selection, text: &str) -> MultiEdit {
        let s = sel.start();
        MultiEdit {
            range: sel.range(),
            text: text.to_string(),
            anchor_rel: sel.anchor - s,
            cursor_rel: sel.head - s,
        }
    }
}

/// Make ranges ascending and non-overlapping: a range starting before the
/// previous one ends is clamped to start there (deletions then union).
pub fn clamp_overlaps(edits: &mut [MultiEdit]) {
    let mut end = 0;
    for e in edits.iter_mut() {
        if e.range.start < end {
            e.range.start = end.min(e.range.end);
        }
        end = end.max(e.range.end);
    }
}

/// True when any edit starts before the previous one ends.
pub fn overlapping(edits: &[MultiEdit]) -> bool {
    edits.windows(2).any(|w| w[1].range.start < w[0].range.end)
}

/// The selections after applying all `edits` (ascending, non-overlapping).
pub fn final_selections(edits: &[MultiEdit]) -> Vec<Selection> {
    let mut delta: isize = 0;
    let mut out = Vec::with_capacity(edits.len());
    for e in edits {
        let start = (e.range.start as isize + delta) as usize;
        out.push(Selection::new(start + e.anchor_rel, start + e.cursor_rel));
        delta += e.text.len() as isize - e.range.len() as isize;
    }
    out
}

/// Clipboard text for `n` selections: one line each when the line count
/// matches (and n > 1), else the whole text at every selection.
pub fn distribute(clip: &str, n: usize) -> Vec<String> {
    let lines: Vec<&str> = clip.split('\n').collect();
    if n > 1 && lines.len() == n {
        lines.into_iter().map(|l| l.trim_end_matches('\r').to_string()).collect()
    } else {
        vec![clip.to_string(); n]
    }
}

/// The next occurrence (`matches` are all occurrences of the primary's
/// text, ascending) after the primary, wrapping, skipping ones already
/// selected.
pub fn next_occurrence(matches: &[Range<usize>], sels: &Selections) -> Option<Range<usize>> {
    let n = matches.len();
    let from = sels.primary().end();
    let first = matches.partition_point(|m| m.start < from);
    (0..n).map(|k| &matches[(first + k) % n]).find(|m| !sels.overlaps(m)).cloned()
}

/// Every occurrence selected; the primary is the one at (or after) the
/// current primary.
pub fn select_occurrences(matches: &[Range<usize>], primary: &Range<usize>) -> Option<Selections> {
    if matches.is_empty() {
        return None;
    }
    let p = matches
        .iter()
        .position(|m| m == primary)
        .unwrap_or_else(|| matches.partition_point(|m| m.start < primary.end) % matches.len());
    let v = matches.iter().map(|m| Selection::new(m.start, m.end)).collect();
    Some(Selections::from_parts(v, p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(a: usize, h: usize) -> Selection {
        Selection::new(a, h)
    }
    fn ranges(x: &Selections) -> Vec<(usize, usize)> {
        x.all().iter().map(|s| (s.anchor, s.head)).collect()
    }
    /// Apply edits to text the way the view would (reverse order).
    fn apply(text: &str, edits: &[MultiEdit]) -> String {
        let mut t = text.to_string();
        for e in edits.iter().rev() {
            t.replace_range(e.range.clone(), &e.text);
        }
        t
    }

    #[test]
    fn sorts_and_merges() {
        let x = Selections::from_parts(vec![s(10, 12), s(0, 3), s(2, 5)], 0);
        assert_eq!(ranges(&x), vec![(0, 5), (10, 12)]);
        // The primary (10..12) is still primary after sorting.
        assert_eq!(x.primary(), s(10, 12));
    }

    #[test]
    fn touching_ranges_stay_but_caret_merges() {
        assert_eq!(ranges(&Selections::from_parts(vec![s(0, 3), s(3, 6)], 0)), vec![(0, 3), (3, 6)]);
        assert_eq!(ranges(&Selections::from_parts(vec![s(0, 3), s(3, 3)], 0)), vec![(0, 3)]);
        assert_eq!(ranges(&Selections::from_parts(vec![s(4, 4), s(4, 4), s(7, 7)], 2)), vec![(4, 4), (7, 7)]);
    }

    #[test]
    fn merge_keeps_primary_and_direction() {
        let x = Selections::from_parts(vec![s(0, 5), s(8, 3), s(20, 20)], 1);
        assert_eq!(ranges(&x), vec![(8, 0), (20, 20)]);
        assert_eq!(x.primary_index(), 0);
        assert!(x.primary().reversed());
    }

    #[test]
    fn empty_input_is_a_caret() {
        assert_eq!(Selections::from_parts(vec![], 3).primary(), s(0, 0));
    }

    #[test]
    fn add_makes_primary() {
        let x = Selections::single(s(5, 5)).add(s(1, 1));
        assert_eq!(ranges(&x), vec![(1, 1), (5, 5)]);
        assert_eq!(x.primary_index(), 0);
        assert_eq!(x.collapse_to_primary().len(), 1);
        assert!(x.is_multi());
    }

    #[test]
    fn maps_offsets_through_edits() {
        // Replace 2..4 with 5 bytes, insert 3 bytes at 10, delete 12..14.
        let e = vec![(2..4, 5), (10..10, 3), (12..14, 0)];
        assert_eq!(map_offset(0, &e, true), 0);
        assert_eq!(map_offset(2, &e, true), 2); // start of replaced range
        assert_eq!(map_offset(3, &e, false), 2);
        assert_eq!(map_offset(3, &e, true), 7);
        assert_eq!(map_offset(4, &e, false), 7);
        assert_eq!(map_offset(6, &e, true), 9);
        assert_eq!(map_offset(10, &e, false), 13);
        assert_eq!(map_offset(10, &e, true), 16);
        assert_eq!(map_offset(13, &e, true), 18); // inside the deletion
        assert_eq!(map_offset(20, &e, true), 20 + 3 - 2 + 3);
    }

    #[test]
    fn maps_selections_and_merges_collisions() {
        let x = Selections::from_parts(vec![s(0, 2), s(4, 4), s(6, 9)], 1);
        let y = x.map_through(&[(0..0, 1), (5..5, 2)]);
        assert_eq!(ranges(&y), vec![(0, 3), (5, 5), (9, 12)]);
        assert_eq!(y.primary_index(), 1);
        // Deleting between two carets makes them collide.
        let x = Selections::from_parts(vec![s(2, 2), s(5, 5)], 1);
        let y = x.map_through(&[(2..5, 0)]);
        assert_eq!(ranges(&y), vec![(2, 2)]);
    }

    #[test]
    fn typing_at_several_cursors() {
        let text = "ab\ncd\nef";
        let x = Selections::from_parts(vec![s(1, 1), s(4, 4), s(7, 7)], 2);
        let edits: Vec<MultiEdit> = x.all().iter().map(|c| MultiEdit::insert(c.range(), "X")).collect();
        assert_eq!(apply(text, &edits), "aXb\ncXd\neXf");
        let f = Selections::from_parts(final_selections(&edits), x.primary_index());
        assert_eq!(ranges(&f), vec![(2, 2), (6, 6), (10, 10)]);
        assert_eq!(f.primary_index(), 2);
    }

    #[test]
    fn typing_replaces_selections() {
        let text = "foo bar foo";
        let x = Selections::from_parts(vec![s(0, 3), s(8, 11)], 0);
        let edits: Vec<_> = x.all().iter().map(|c| MultiEdit::insert(c.range(), "longer")).collect();
        assert_eq!(apply(text, &edits), "longer bar longer");
        assert_eq!(ranges(&Selections::from_parts(final_selections(&edits), 0)), vec![(6, 6), (17, 17)]);
    }

    #[test]
    fn backspace_at_adjacent_carets() {
        let text = "abcdef";
        let x = Selections::from_parts(vec![s(2, 2), s(3, 3), s(6, 6)], 0);
        let edits: Vec<_> = x.all().iter().map(|c| MultiEdit::insert(c.head - 1..c.head, "")).collect();
        assert_eq!(apply(text, &edits), "ade");
        assert_eq!(ranges(&Selections::from_parts(final_selections(&edits), 0)), vec![(1, 1), (3, 3)]);
    }

    #[test]
    fn overlapping_deletes_union() {
        // Two word-deletes that overlap: 0..5 and 3..8.
        let mut edits = vec![MultiEdit::insert(0..5, ""), MultiEdit::insert(3..8, "")];
        clamp_overlaps(&mut edits);
        assert_eq!(edits[1].range, 5..8);
        assert_eq!(apply("abcdefghij", &edits), "ij");
        let f = Selections::from_parts(final_selections(&edits), 0);
        assert_eq!(ranges(&f), vec![(0, 0)]);
    }

    #[test]
    fn detects_overlap() {
        let a = vec![MultiEdit::insert(0..3, ""), MultiEdit::insert(3..5, "x"), MultiEdit::insert(5..5, "y")];
        assert!(!overlapping(&a));
        let b = vec![MultiEdit::insert(0..4, ""), MultiEdit::insert(3..5, "x")];
        assert!(overlapping(&b));
    }

    #[test]
    fn keep_preserves_selection_shape() {
        let k = MultiEdit::keep(s(8, 4), "text");
        assert_eq!((k.anchor_rel, k.cursor_rel), (4, 0));
        let edits = vec![MultiEdit::insert(0..0, "ZZ"), k];
        assert_eq!(ranges(&Selections::from_parts(final_selections(&edits), 0)), vec![(2, 2), (10, 6)]);
    }

    #[test]
    fn paste_distribution() {
        assert_eq!(distribute("a\nb\nc", 3), vec!["a", "b", "c"]);
        assert_eq!(distribute("a\r\nb", 2), vec!["a", "b"]);
        assert_eq!(distribute("a\nb", 3), vec!["a\nb"; 3]);
        assert_eq!(distribute("a\nb", 1), vec!["a\nb"]);
        assert_eq!(distribute("one", 2), vec!["one", "one"]);
    }

    #[test]
    fn cmd_d_sequence() {
        let text = "foo bar foo baz foo";
        let m = crate::find::find_all(text, "foo", true);
        let mut x = Selections::single(s(0, 3));
        let r = next_occurrence(&m, &x).unwrap();
        assert_eq!(r, 8..11);
        x = x.add(s(r.start, r.end));
        let r = next_occurrence(&m, &x).unwrap();
        assert_eq!(r, 16..19);
        x = x.add(s(r.start, r.end));
        assert_eq!(ranges(&x), vec![(0, 3), (8, 11), (16, 19)]);
        assert_eq!(x.primary(), s(16, 19));
        // Everything selected: nothing more to add.
        assert_eq!(next_occurrence(&m, &x), None);
    }

    #[test]
    fn cmd_d_wraps_and_skips_selected() {
        let m = vec![0..3, 8..11, 16..19];
        let x = Selections::from_parts(vec![s(16, 19), s(8, 11)], 0);
        assert_eq!(next_occurrence(&m, &x), Some(0..3));
    }

    #[test]
    fn select_all_occurrences() {
        let m = vec![0..3, 8..11, 16..19];
        let x = select_occurrences(&m, &(8..11)).unwrap();
        assert_eq!(x.len(), 3);
        assert_eq!(x.primary(), s(8, 11));
        let y = select_occurrences(&m, &(12..12)).unwrap();
        assert_eq!(y.primary(), s(16, 19));
        assert!(select_occurrences(&[], &(0..0)).is_none());
    }

    #[test]
    fn in_range_slices_by_line() {
        let x = Selections::from_parts(vec![s(1, 1), s(5, 8), s(20, 20)], 0);
        assert_eq!(x.in_range(0, 4).len(), 1);
        assert_eq!(x.in_range(6, 10), &x.all()[1..2]);
        assert_eq!(x.in_range(9, 19).len(), 0);
        assert_eq!(x.in_range(0, 100).len(), 3);
    }
}
