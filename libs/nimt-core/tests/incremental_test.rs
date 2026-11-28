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

/// Feed `text` in chunks of about `size` bytes, ending on character boundaries.
fn chunked<'a>(text: &'a str, size: usize) -> impl FnMut(usize) -> &'a [u8] {
    move |byte| {
        let b = text.as_bytes();
        if byte >= b.len() {
            return &[];
        }
        // Like a rope, never end a chunk inside a character (tree-sitter's
        // lexer does not stitch a character split across chunks).
        let mut end = (byte + size).min(b.len());
        while !text.is_char_boundary(end) {
            end += 1;
        }
        &b[byte..end]
    }
}

#[test]
fn reparse_with_chunks_matches_reparse() {
    let text = "// héllo ✓ 日本語\nfunction f(a: string) {\n  return \"é✓\" + a;\n}\nlet 変数 = 2;\n";
    for size in [1, 2, 3, 5, 7, 64, 1000] {
        let mut a = IncrementalParser::new(Language::TypeScript);
        a.reparse_with(chunked(text, size)).unwrap();
        let mut b = IncrementalParser::new(Language::TypeScript);
        b.reparse(text);
        assert_eq!(sexp(&a), sexp(&b), "chunk size {size}");
    }
}

#[test]
fn reparse_with_after_edit_matches_reparse() {
    let old = String::from("let a = \"é\";\nlet b = 1;\n");
    let mut p = IncrementalParser::new(Language::TypeScript);
    p.reparse_with(chunked(&old, 3)).unwrap();
    let new = old.replacen("let b = 1", "let b = \"✓\" + a", 1);
    let s = old.find("1;").unwrap();
    p.edit(&old, s..s + 1, "\"✓\" + a");
    p.reparse_with(chunked(&new, 2)).unwrap();
    let mut fresh = IncrementalParser::new(Language::TypeScript);
    fresh.reparse(&new);
    assert_eq!(sexp(&p), sexp(&fresh));
}
