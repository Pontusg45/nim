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
