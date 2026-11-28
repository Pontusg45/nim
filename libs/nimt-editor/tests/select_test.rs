use nimt_core::incremental::IncrementalParser;
use nimt_core::Language;
use nimt_editor::select::{expand, SelectionStack};

const SRC: &str = "function f(a) {\n  return a + 1;\n}\n";

fn tree() -> tree_sitter::Tree {
    let mut p = IncrementalParser::new(Language::TypeScript);
    p.reparse(SRC).unwrap().clone()
}

fn text(r: std::ops::Range<usize>) -> &'static str {
    &SRC[r]
}

#[test]
fn expands_outward() {
    let t = tree();
    let at = SRC.find("a + 1").unwrap();
    let mut sel = at..at;
    let mut seen = Vec::new();
    while let Some(next) = expand(&t, sel.clone()) {
        assert!(next.len() > sel.len());
        seen.push(text(next.clone()));
        sel = next;
    }
    assert_eq!(seen[0], "a");
    assert!(seen.contains(&"a + 1"));
    assert!(seen.contains(&"return a + 1;"));
    assert_eq!(*seen.last().unwrap(), SRC);
}

#[test]
fn stack_shrinks_back() {
    let t = tree();
    let at = SRC.find("1;").unwrap();
    let mut st = SelectionStack::default();
    let s1 = st.expand(&t, at..at).unwrap();
    let s2 = st.expand(&t, s1.clone()).unwrap();
    assert_eq!(text(s2.clone()), "a + 1");
    assert_eq!(st.shrink(s2), Some(s1.clone()));
    assert_eq!(st.shrink(s1), Some(at..at));
    // A different selection clears the history.
    let s = st.expand(&t, at..at).unwrap();
    assert_eq!(st.shrink(0..3), None);
    assert_eq!(st.shrink(s), None);
}
