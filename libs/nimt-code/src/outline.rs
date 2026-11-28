//! Outline: declaration anchors of a buffer as a tree (spec §7.3).

use nimt_core::anchor::{anchor_tree, AnchorTree};
use nimt_core::parser::parse;
use nimt_core::Language;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineItem {
    /// Nesting depth among declarations.
    pub depth: usize,
    pub kind: String,
    pub name: String,
    /// Byte offset of the declaration's start.
    pub offset: usize,
}

/// Named declaration anchors of `text`, in document order. A wrapper that
/// borrows its child's name (`export function f`) is listed once, as the child.
pub fn outline(text: &str, lang: Language) -> Vec<OutlineItem> {
    let Ok(ast) = parse(text, lang) else { return Vec::new() };
    outline_from(&anchor_tree(&ast), lang)
}

/// `outline` from an already built anchor tree (so a pause parses once).
pub fn outline_from(tree: &AnchorTree, lang: Language) -> Vec<OutlineItem> {
    let spec = lang.spec();
    let a = &tree.anchors;
    let listed = |i: usize| {
        let Some(name) = &a[i].name else { return false };
        let wrapper =
            spec.names_via_child(&a[i].kind) && a[i].children.iter().any(|&c| a[c].name.as_ref() == Some(name));
        spec.is_decl(&a[i].kind) && !wrapper
    };
    (0..a.len())
        .filter(|&i| listed(i))
        .map(|i| {
            let depth = std::iter::successors(a[i].parent, |&p| a[p].parent).filter(|&p| listed(p)).count();
            OutlineItem {
                depth,
                kind: a[i].kind.clone(),
                name: a[i].name.clone().unwrap_or_default(),
                offset: a[i].span.0 as usize,
            }
        })
        .collect()
}
