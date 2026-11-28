//! Go to line / go to symbol helpers (ctrl-g, cmd-shift-o).

use crate::fuzzy::rank;
use crate::outline::OutlineItem;

/// `LINE` or `LINE:COL`, 1-based; `None` when `q` is not a line spec.
pub fn parse_line_col(q: &str) -> Option<(usize, Option<usize>)> {
    let q = q.trim();
    let (l, c) = match q.split_once(':') {
        Some((l, c)) => (l.trim(), Some(c.trim())),
        None => (q, None),
    };
    let line: usize = l.parse().ok()?;
    let col = match c {
        Some("") | None => None,
        Some(c) => Some(c.parse::<usize>().ok()?),
    };
    Some((line.max(1), col.map(|c| c.max(1))))
}

/// Outline names qualified by their enclosing declarations (`Outer.inner`).
pub fn qualified_names(items: &[OutlineItem]) -> Vec<String> {
    let mut stack: Vec<&str> = Vec::new();
    items
        .iter()
        .map(|it| {
            stack.truncate(it.depth);
            let q = stack.iter().copied().chain(std::iter::once(it.name.as_str())).collect::<Vec<_>>().join(".");
            stack.push(&it.name);
            q
        })
        .collect()
}

/// Indices into `names` matching `query`, best first.
pub fn rank_symbols(query: &str, names: &[String], limit: usize) -> Vec<usize> {
    rank(query, names, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(depth: usize, name: &str) -> OutlineItem {
        OutlineItem { depth, kind: "k".into(), name: name.into(), offset: 0 }
    }

    #[test]
    fn parses_specs() {
        assert_eq!(parse_line_col("12"), Some((12, None)));
        assert_eq!(parse_line_col(" 12:4 "), Some((12, Some(4))));
        assert_eq!(parse_line_col("7:"), Some((7, None)));
        assert_eq!(parse_line_col("0:0"), Some((1, Some(1))));
        assert_eq!(parse_line_col("abc"), None);
        assert_eq!(parse_line_col(""), None);
        assert_eq!(parse_line_col("1:x"), None);
    }

    #[test]
    fn qualifies_by_depth() {
        let items = vec![item(0, "A"), item(1, "m"), item(2, "deep"), item(1, "n"), item(0, "B")];
        assert_eq!(qualified_names(&items), vec!["A", "A.m", "A.m.deep", "A.n", "B"]);
    }

    #[test]
    fn ranks_symbols() {
        let names: Vec<String> = ["Parser.parse", "Lexer.next", "parse_all"].iter().map(|s| s.to_string()).collect();
        let r = rank_symbols("parse", &names, 5);
        assert_eq!(r.len(), 2);
        assert!(!r.contains(&1));
    }
}
