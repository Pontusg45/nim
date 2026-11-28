//! Incremental re-parsing for editors (spec §3.5): the tree-sitter tree is
//! kept between edits, so a re-parse only redoes the changed region.

use std::ops::Range;
use tree_sitter::{InputEdit, Parser, Point, Tree};

use crate::format::AstFile;
use crate::Language;

pub struct IncrementalParser {
    parser: Parser,
    tree: Option<Tree>,
    language: Language,
}

/// Row/column (bytes) of `offset` in `text`.
fn point(text: &str, offset: usize) -> Point {
    let before = &text.as_bytes()[..offset.min(text.len())];
    let row = before.iter().filter(|&&b| b == b'\n').count();
    let col = before.iter().rev().take_while(|&&b| b != b'\n').count();
    Point { row, column: col }
}

impl IncrementalParser {
    pub fn new(language: Language) -> IncrementalParser {
        let mut parser = Parser::new();
        // The grammar comes from our own registry; a failure is a build bug.
        parser.set_language(&(language.spec().ts_language)()).expect("grammar ABI matches tree-sitter");
        IncrementalParser { parser, tree: None, language }
    }

    pub fn language(&self) -> Language {
        self.language
    }

    /// Record that `old_text[range]` was replaced by `new_text`. Call before
    /// `reparse` with the text after the edit.
    pub fn edit(&mut self, old_text: &str, range: Range<usize>, new_text: &str) {
        let start = point(old_text, range.start);
        let old_end = point(old_text, range.end);
        self.edit_points(range, new_text, (start.row, start.column), (old_end.row, old_end.column));
    }

    /// Like `edit`, but the caller supplies the (row, byte column) of the
    /// range start and end in the old text, so no old text is needed.
    pub fn edit_points(
        &mut self,
        range: Range<usize>,
        new_text: &str,
        start: (usize, usize),
        old_end: (usize, usize),
    ) {
        let Some(tree) = &mut self.tree else { return };
        let start_position = Point { row: start.0, column: start.1 };
        let old_end_position = Point { row: old_end.0, column: old_end.1 };
        // End point of the inserted text, relative to the start.
        let rows = new_text.bytes().filter(|&b| b == b'\n').count();
        let new_end_position = if rows == 0 {
            Point { row: start_position.row, column: start_position.column + new_text.len() }
        } else {
            let tail = new_text.len() - new_text.rfind('\n').map_or(0, |i| i + 1);
            Point { row: start_position.row + rows, column: tail }
        };
        tree.edit(&InputEdit {
            start_byte: range.start,
            old_end_byte: range.end,
            new_end_byte: range.start + new_text.len(),
            start_position,
            old_end_position,
            new_end_position,
        });
    }

    /// Forget the tree; the next `reparse` starts from scratch (e.g. after
    /// undo, whose edit ranges are not tracked).
    pub fn reset(&mut self) {
        self.tree = None;
    }

    /// Parse `text`, reusing the edited tree when there is one.
    pub fn reparse(&mut self, text: &str) -> Option<&Tree> {
        let tree = self.parser.parse(text, self.tree.as_ref())?;
        self.tree = Some(tree);
        self.tree.as_ref()
    }

    /// Like `reparse`, but the text comes from `chunk_at(byte)`: the bytes of
    /// the document starting at `byte` (any length >= 1, e.g. the rest of a
    /// rope chunk), or an empty slice at or past the end. Chunk boundaries may
    /// fall inside multi-byte characters. No `String` of the whole text needed.
    pub fn reparse_with<'a>(&mut self, mut chunk_at: impl FnMut(usize) -> &'a [u8]) -> Option<&Tree> {
        let tree = self.parser.parse_with(&mut |byte, _| chunk_at(byte), self.tree.as_ref())?;
        self.tree = Some(tree);
        self.tree.as_ref()
    }

    pub fn tree(&self) -> Option<&Tree> {
        self.tree.as_ref()
    }

    /// `AstFile` of the current tree (must match `text`).
    pub fn ast(&self, text: &str) -> Option<AstFile> {
        self.tree.as_ref().map(|t| crate::parser::ast_from_tree(t, text, self.language))
    }
}
