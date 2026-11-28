use nimt_core::incremental::IncrementalParser;
use nimt_core::parser::parse;
use nimt_core::Language;

fn sexp(p: &IncrementalParser) -> String {
    p.tree().unwrap().root_node().to_sexp()
}

#[test]
fn edits_match_a_full_parse() {
    let mut text = String::from("function f(a) {\n  return a + 1;\n}\n\nlet x = 2;\n");
    let mut p = IncrementalParser::new(Language::TypeScript);
    p.reparse(&text);
    let edits: &[(usize, usize, &str)] = &[
        (27, 28, "2"),                       // 1 -> 2
        (0, 0, "// head\n"),                 // insert a line at the start
        (8, 8, "\nfunction g() {}\n"),       // multi-line insert
        (0, 8, ""),                          // delete
        (5, 40, "é"),                        // replace a big range with non-ASCII
    ];
    for &(s, e, new) in edits {
        let (s, e) = (s.min(text.len()), e.min(text.len()));
        let old = text.clone();
        text.replace_range(s..e, new);
        p.edit(&old, s..e, new);
        p.reparse(&text);
        let mut fresh = IncrementalParser::new(Language::TypeScript);
        fresh.reparse(&text);
        assert_eq!(sexp(&p), sexp(&fresh), "after replacing {s}..{e} with {new:?}");
        let a = p.ast(&text).unwrap();
        let b = parse(&text, Language::TypeScript).unwrap();
        assert_eq!(a.nodes.len(), b.nodes.len());
        assert_eq!(a.nodes[0].shape_hash, b.nodes[0].shape_hash);
        assert!(a.lossless);
    }
}
