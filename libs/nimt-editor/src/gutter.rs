use nimt_core::parser::parse;
use nimt_core::Language;
use nimt_diff::{diff, Edit, NodeRef};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MarkKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GutterMark {
    pub line: usize,
    pub kind: MarkKind,
}

fn line_of(text: &str, offset: usize) -> usize {
    let off = offset.min(text.len());
    text.as_bytes()[..off].iter().filter(|&&b| b == b'\n').count()
}

fn span_lines(text: &str, n: &NodeRef) -> std::ops::RangeInclusive<usize> {
    let s = n.span_start as usize;
    let e = n.span_end as usize;
    let first = line_of(text, s);
    let last = if e > s { line_of(text, e - 1) } else { first };
    first..=last.max(first)
}

pub fn gutter_marks(head: Option<&str>, current: &str, lang: Language) -> Vec<GutterMark> {
    let line_count = line_of(current, current.len()) + 1;
    let Some(head) = head else {
        return (0..line_count)
            .map(|line| GutterMark {
                line,
                kind: MarkKind::Added,
            })
            .collect();
    };
    // `parse` only errs if tree-sitter fails to load the grammar or aborts
    // (cancellation/timeout); syntax errors still yield a tree. Show no marks then.
    let (Ok(old), Ok(new)) = (parse(head, lang), parse(current, lang)) else {
        return Vec::new();
    };
    let edits = diff(&old, &new).edits;

    let new_spans: Vec<(u32, u32)> = edits
        .iter()
        .filter_map(|e| match e {
            Edit::Insert { node, .. } | Edit::Update { node, .. } => {
                Some((node.span_start, node.span_end))
            }
            Edit::Delete { .. } => None,
        })
        .collect();

    // Precedence: Added > Modified > Deleted, except a line with both an
    // Added (Insert) and a Deleted mark is a leaf replacement: Modified.
    let mut marks: BTreeMap<usize, MarkKind> = BTreeMap::new();
    let mut had_added: BTreeSet<usize> = BTreeSet::new();
    let mut had_deleted: BTreeSet<usize> = BTreeSet::new();
    let mut put = |line: usize, kind: MarkKind| {
        match kind {
            MarkKind::Added => {
                had_added.insert(line);
            }
            MarkKind::Deleted => {
                had_deleted.insert(line);
            }
            MarkKind::Modified => {}
        }
        let e = marks.entry(line).or_insert(kind);
        if kind < *e {
            *e = kind;
        }
    };
    for e in &edits {
        match e {
            Edit::Insert { node, .. } => {
                for l in span_lines(current, node) {
                    put(l, MarkKind::Added);
                }
            }
            Edit::Update { node, .. } => {
                let (s, en) = (node.span_start, node.span_end);
                let has_inner = new_spans
                    .iter()
                    .any(|&(a, b)| a >= s && b <= en && (a, b) != (s, en));
                if !has_inner {
                    for l in span_lines(current, node) {
                        put(l, MarkKind::Modified);
                    }
                }
            }
            Edit::Delete { node } => {
                let l = line_of(head, node.span_start as usize).min(line_count - 1);
                put(l, MarkKind::Deleted);
            }
        }
    }
    for l in had_added.intersection(&had_deleted) {
        marks.insert(*l, MarkKind::Modified);
    }
    marks
        .into_iter()
        .map(|(line, kind)| GutterMark { line, kind })
        .collect()
}
