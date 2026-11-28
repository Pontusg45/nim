//! Structural selection: grow the selection to the enclosing syntax node
//! (spec §7.3, `alt-up` / `alt-down`).

use std::ops::Range;
use tree_sitter::Tree;

/// The smallest named node strictly larger than `sel` that contains it
/// (for an empty `sel`, the smallest named node around the cursor).
/// `None` when `sel` already covers the whole file.
pub fn expand(tree: &Tree, sel: Range<usize>) -> Option<Range<usize>> {
    let root = tree.root_node();
    let mut node = root.named_descendant_for_byte_range(sel.start, sel.end)?;
    loop {
        let r = node.byte_range();
        if r.start <= sel.start && sel.end <= r.end && r.len() > sel.len() {
            return Some(r);
        }
        node = node.parent()?;
    }
}

/// Selection history for `alt-down`: each expansion pushes the selection it
/// replaced; any other selection change clears it.
#[derive(Debug, Default, Clone)]
pub struct SelectionStack {
    stack: Vec<Range<usize>>,
    /// The selection the top entry expanded into.
    current: Option<Range<usize>>,
}

impl SelectionStack {
    /// Expand `sel`; returns the new selection.
    pub fn expand(&mut self, tree: &Tree, sel: Range<usize>) -> Option<Range<usize>> {
        if self.current.as_ref() != Some(&sel) {
            self.stack.clear();
        }
        let next = expand(tree, sel.clone())?;
        self.stack.push(sel);
        self.current = Some(next.clone());
        Some(next)
    }

    /// Undo the last expansion of `sel`.
    pub fn shrink(&mut self, sel: Range<usize>) -> Option<Range<usize>> {
        if self.current.as_ref() != Some(&sel) {
            self.stack.clear();
            return None;
        }
        let prev = self.stack.pop()?;
        self.current = Some(prev.clone());
        Some(prev)
    }
}
