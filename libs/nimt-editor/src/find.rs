//! Literal find / replace over buffer text (cmd-f bar). Pure functions.

use std::ops::Range;

/// Non-overlapping matches of `needle` in `text`, in order. The case-insensitive
/// mode folds ASCII only, so byte offsets stay valid for any UTF-8 text.
pub fn find_all(text: &str, needle: &str, case_sensitive: bool) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let (hay, pat);
    let (h, p) = if case_sensitive {
        (text, needle)
    } else {
        hay = text.to_ascii_lowercase();
        pat = needle.to_ascii_lowercase();
        (hay.as_str(), pat.as_str())
    };
    h.match_indices(p).map(|(i, m)| i..i + m.len()).collect()
}

/// Index of the match to jump to: the first starting at or after `from`
/// (wrapping to the first), or with `forward == false` the last ending at or
/// before `from` (wrapping to the last).
pub fn step(matches: &[Range<usize>], from: usize, forward: bool) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    if forward {
        Some(matches.iter().position(|m| m.start >= from).unwrap_or(0))
    } else {
        Some(matches.iter().rposition(|m| m.end <= from).unwrap_or(matches.len() - 1))
    }
}

/// Index of the match equal to `sel`, if any.
pub fn current(matches: &[Range<usize>], sel: &Range<usize>) -> Option<usize> {
    matches.iter().position(|m| m == sel)
}

/// One edit replacing every match with `with`: the covered range of `text`
/// and its replacement (so a single buffer replace is a single undo record).
pub fn replace_all_edit(text: &str, matches: &[Range<usize>], with: &str) -> Option<(Range<usize>, String)> {
    let (first, last) = (matches.first()?, matches.last()?);
    let mut out = String::new();
    let mut at = first.start;
    for m in matches {
        out.push_str(&text[at..m.start]);
        out.push_str(with);
        at = m.end;
    }
    Some((first.start..last.end, out))
}

/// Matches overlapping `range` (a line), given sorted non-overlapping matches.
pub fn in_range<'a>(matches: &'a [Range<usize>], range: Range<usize>) -> &'a [Range<usize>] {
    let lo = matches.partition_point(|m| m.end <= range.start);
    let hi = matches.partition_point(|m| m.start < range.end);
    &matches[lo..hi.max(lo)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_literal_and_case() {
        assert_eq!(find_all("aBc abc ABC", "abc", true), vec![4..7]);
        assert_eq!(find_all("aBc abc ABC", "abc", false), vec![0..3, 4..7, 8..11]);
        assert_eq!(find_all("aaaa", "aa", true), vec![0..2, 2..4]);
        assert!(find_all("x", "", true).is_empty());
        // Multibyte text keeps byte offsets.
        assert_eq!(find_all("é-É-e", "e", false), vec![6..7]);
        assert_eq!(find_all("a.b a+b", ".", true), vec![1..2]);
    }

    #[test]
    fn stepping_wraps() {
        let m = vec![2..4, 10..12, 20..22];
        assert_eq!(step(&m, 0, true), Some(0));
        assert_eq!(step(&m, 4, true), Some(1));
        assert_eq!(step(&m, 21, true), Some(0)); // wraps
        assert_eq!(step(&m, 12, false), Some(1));
        assert_eq!(step(&m, 2, false), Some(2)); // wraps
        assert_eq!(step(&[], 0, true), None);
    }

    #[test]
    fn replace_all_is_one_edit() {
        let text = "foo bar foo baz foo";
        let m = find_all(text, "foo", true);
        let (r, s) = replace_all_edit(text, &m, "X").unwrap();
        assert_eq!(r, 0..19);
        let mut t = text.to_string();
        t.replace_range(r, &s);
        assert_eq!(t, "X bar X baz X");
        assert!(replace_all_edit(text, &[], "X").is_none());
        // Covers only the matched span.
        let m = find_all("..a..a..", "a", true);
        let (r, s) = replace_all_edit("..a..a..", &m, "bb").unwrap();
        assert_eq!((r, s.as_str()), (2..6, "bb..bb"));
    }

    #[test]
    fn range_slice() {
        let m = vec![2..4, 10..12, 20..22];
        assert_eq!(in_range(&m, 0..3), &m[0..1]);
        assert_eq!(in_range(&m, 4..10), &m[0..0]);
        assert_eq!(in_range(&m, 11..30), &m[1..3]);
        assert_eq!(current(&m, &(10..12)), Some(1));
    }
}
