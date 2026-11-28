use nimt_core::Language;
use nimt_editor::highlight::{HighlightClass, HighlightSpan, Highlighter};

fn has(spans: &[HighlightSpan], src: &str, text: &str, class: HighlightClass) -> bool {
    spans
        .iter()
        .any(|s| &src[s.range.clone()] == text && s.class == class)
}

#[test]
fn keywords_strings_comments() {
    let src = "const s = \"x\"; // c\n";
    let spans = Highlighter::new(Language::TypeScript).highlight(src);
    assert!(has(&spans, src, "const", HighlightClass::Keyword), "{spans:?}");
    assert!(has(&spans, src, "\"x\"", HighlightClass::String), "{spans:?}");
    assert!(has(&spans, src, "// c", HighlightClass::Comment), "{spans:?}");
}

#[test]
fn types_in_ts() {
    let src = "let n: number = 1;";
    let spans = Highlighter::new(Language::TypeScript).highlight(src);
    assert!(has(&spans, src, "number", HighlightClass::Type), "{spans:?}");
    assert!(has(&spans, src, "1", HighlightClass::Number), "{spans:?}");
}

#[test]
fn tsx_compiles_and_highlights() {
    let src = "const a = <div>hi</div>;";
    let spans = Highlighter::new(Language::Tsx).highlight(src);
    assert!(has(&spans, src, "const", HighlightClass::Keyword), "{spans:?}");
}

#[test]
fn spans_sorted_non_overlapping() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/sample.ts")).unwrap();
    let spans = Highlighter::new(Language::TypeScript).highlight(&src);
    assert!(!spans.is_empty());
    let mut end = 0;
    for s in &spans {
        assert!(s.range.start >= end, "overlap at {s:?}");
        assert!(s.range.start < s.range.end);
        assert!(src.is_char_boundary(s.range.start) && src.is_char_boundary(s.range.end));
        end = s.range.end;
    }
}

#[test]
fn syntax_error_does_not_panic() {
    let _ = Highlighter::new(Language::TypeScript).highlight("function (");
}

#[test]
fn rust_highlights() {
    let src = "fn main() { let s = \"x\"; } // c\n";
    let spans = Highlighter::new(Language::Rust).highlight(src);
    assert!(has(&spans, src, "fn", HighlightClass::Keyword), "{spans:?}");
    assert!(has(&spans, src, "\"x\"", HighlightClass::String), "{spans:?}");
    assert!(has(&spans, src, "// c", HighlightClass::Comment), "{spans:?}");
    assert!(has(&spans, src, "main", HighlightClass::Function), "{spans:?}");
}

fn clip(spans: &[HighlightSpan], r: std::ops::Range<usize>) -> Vec<HighlightSpan> {
    spans
        .iter()
        .filter(|s| s.range.start < r.end && s.range.end > r.start)
        .map(|s| HighlightSpan {
            range: s.range.start.max(r.start)..s.range.end.min(r.end),
            class: s.class,
        })
        .collect()
}

#[test]
fn highlight_range_matches_full_restricted() {
    let src = "// head\nconst a = \"str\\n\";\n/* multi\nline */ let n: number = 1;\nfunction f(x: string) { return `t${x}`; }\nclass C { p = 2; }\n";
    let h = Highlighter::new(Language::TypeScript);
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&(Language::TypeScript.spec().ts_language)()).unwrap();
    let tree = parser.parse(src, None).unwrap();
    let full = h.highlight_tree(&tree, src);
    let mut starts: Vec<usize> = vec![0];
    starts.extend(src.match_indices('\n').map(|(i, _)| i + 1));
    for &a in &starts {
        for &b in &starts {
            if a < b {
                assert_eq!(h.highlight_range(&tree, src, a..b), clip(&full, a..b), "{a}..{b}");
            }
        }
    }
    // mid-token boundaries too
    assert_eq!(h.highlight_range(&tree, src, 3..40), clip(&full, 3..40));
}

#[test]
fn rope_provider_equals_string_highlight() {
    use nimt_core::incremental::IncrementalParser;
    use nimt_editor::buffer::Buffer;
    use nimt_editor::highlight::{BufferText, Highlighter};
    let src = "// é✓\nfn main() {\n    let s = \"日本\";\n    let n = 42;\n}\n".repeat(200);
    let buf = Buffer::from_text(&src);
    let mut p = IncrementalParser::new(Language::Rust);
    p.reparse_with(|b| buf.chunk_from(b)).unwrap();
    let h = Highlighter::new(Language::Rust);
    let want = h.highlight_range(p.tree().unwrap(), &src, 0..src.len());
    let got = h.highlight_range_with(p.tree().unwrap(), buf.len(), BufferText(&buf), 0..src.len());
    assert_eq!(got, want);
    assert!(!got.is_empty());
}
