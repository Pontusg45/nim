use nimt_core::Language;
use std::ops::Range;
use streaming_iterator::StreamingIterator;
use crate::buffer::Buffer;
use tree_sitter::{Node, Parser, Query, QueryCursor, TextProvider};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightClass {
    Keyword,
    String,
    Number,
    Comment,
    Function,
    Type,
    Property,
    Constant,
    Operator,
    Punctuation,
    Variable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    pub range: Range<usize>,
    pub class: HighlightClass,
}

/// Node text straight from a buffer's rope chunks (no whole-buffer `String`).
pub struct BufferText<'a>(pub &'a Buffer);

impl<'a> TextProvider<&'a [u8]> for BufferText<'a> {
    type I = Box<dyn Iterator<Item = &'a [u8]> + 'a>;

    fn text(&mut self, node: Node) -> Self::I {
        Box::new(self.0.chunks(node.byte_range()))
    }
}

pub struct Highlighter {
    ts_lang: tree_sitter::Language,
    query: Query,
    classes: Vec<Option<HighlightClass>>,
}

fn class_for(name: &str) -> Option<HighlightClass> {
    use HighlightClass::*;
    Some(match name.split('.').next()? {
        "keyword" => Keyword,
        "string" => String,
        "number" => Number,
        "comment" => Comment,
        "function" | "constructor" => Function,
        "type" => Type,
        "property" => Property,
        "constant" => Constant,
        "operator" => Operator,
        "punctuation" => Punctuation,
        "variable" => Variable,
        _ => return None,
    })
}

impl Highlighter {
    /// Panics if the combined highlight query does not compile for the grammar.
    pub fn new(lang: Language) -> Highlighter {
        let ts_lang: tree_sitter::Language = (lang.spec().ts_language)();
        let src = match lang {
            Language::TypeScript | Language::Tsx => format!(
                "{}\n{}",
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY
            ),
            Language::JavaScript => tree_sitter_javascript::HIGHLIGHT_QUERY.to_string(),
            Language::Rust => tree_sitter_rust::HIGHLIGHTS_QUERY.to_string(),
        };
        let query = Query::new(&ts_lang, &src)
            .unwrap_or_else(|e| panic!("highlight query failed to compile for {lang:?}: {e}"));
        let classes = query
            .capture_names()
            .iter()
            .map(|n| class_for(n))
            .collect();
        Highlighter {
            ts_lang,
            query,
            classes,
        }
    }

    pub fn highlight(&self, source: &str) -> Vec<HighlightSpan> {
        let mut parser = Parser::new();
        if parser.set_language(&self.ts_lang).is_err() {
            return Vec::new();
        }
        let Some(tree) = parser.parse(source, None) else {
            return Vec::new();
        };
        self.highlight_tree(&tree, source)
    }

    /// Highlight `source` from an existing (e.g. incrementally edited) tree.
    pub fn highlight_tree(&self, tree: &tree_sitter::Tree, source: &str) -> Vec<HighlightSpan> {
        self.highlight_range(tree, source, 0..source.len())
    }

    /// Highlight only `byte_range` of `source`. Spans use absolute offsets and
    /// are clipped to the range; the paint buffer is sized to the range.
    pub fn highlight_range(
        &self,
        tree: &tree_sitter::Tree,
        source: &str,
        byte_range: Range<usize>,
    ) -> Vec<HighlightSpan> {
        self.highlight_range_with(tree, source.len(), source.as_bytes(), byte_range)
    }

    /// `highlight_range` over any text provider (e.g. a rope's chunks) of
    /// `len` bytes.
    pub fn highlight_range_with<I: AsRef<[u8]>>(
        &self,
        tree: &tree_sitter::Tree,
        len: usize,
        text: impl TextProvider<I>,
        byte_range: Range<usize>,
    ) -> Vec<HighlightSpan> {
        let end = byte_range.end.min(len);
        let base = byte_range.start.min(end);

        // (start, end, pattern_index, class)
        let mut raw: Vec<(usize, usize, usize, HighlightClass, usize)> = Vec::new();
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(base..end);
        let mut caps = cursor.captures(&self.query, tree.root_node(), text);
        while let Some((m, idx)) = caps.next() {
            let cap = m.captures[*idx];
            let Some(class) = self.classes[cap.index as usize] else {
                continue;
            };
            let r = cap.node.byte_range();
            let (s, e) = (r.start.max(base), r.end.min(end));
            if s < e {
                raw.push((s, e, m.pattern_index, class, r.end - r.start));
            }
        }

        // Paint outer spans first, then inner ones over them; for identical
        // ranges the earliest pattern is painted last and so wins. Sort by the
        // unclipped length so nodes cut by the range keep their nesting order.
        raw.sort_by(|a, b| b.4.cmp(&a.4).then(b.2.cmp(&a.2)));
        let mut paint: Vec<Option<(usize, HighlightClass)>> = vec![None; end - base];
        for (id, (s, e, _, class, _)) in raw.iter().enumerate() {
            for p in &mut paint[*s - base..*e - base] {
                *p = Some((id, *class));
            }
        }

        let mut out: Vec<HighlightSpan> = Vec::new();
        let mut i = 0;
        while i < paint.len() {
            let Some((id, class)) = paint[i] else {
                i += 1;
                continue;
            };
            let start = i;
            while i < paint.len() && paint[i].map(|p| p.0) == Some(id) {
                i += 1;
            }
            out.push(HighlightSpan { range: base + start..base + i, class });
        }
        out
    }
}
