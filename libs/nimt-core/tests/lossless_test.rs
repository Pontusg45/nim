use nimt_core::format::AstFile;
use nimt_core::parser::parse;
use nimt_core::source::render_source;
use nimt_core::Language;
use std::path::Path;

const SAMPLE: &str = include_str!("../../../fixtures/sample.ts");
const SAMPLE_MOD: &str = include_str!("../../../fixtures/sample_modified.ts");

fn rt(src: &str, lang: Language) {
    let ast = parse(src, lang).unwrap();
    assert_eq!(render_source(&ast).as_deref(), Some(src), "source: {src:?}");
}

#[test]
fn round_trip_fixtures() {
    rt(SAMPLE, Language::TypeScript);
    rt(SAMPLE_MOD, Language::TypeScript);
}

#[test]
fn round_trip_edge_cases() {
    for src in [
        "",
        "   \n\t\n",
        "const a = 1;\r\nconst b = 2;\r\n",
        "\u{FEFF}let x = 1;\n",
        "let x = 1",
        "const ålder = \"é\"; // kommentar\n",
        "/* a */ let /* b */ y = 2 /* c */;\n",
    ] {
        rt(src, Language::TypeScript);
    }
    rt("const e = <div a=\"b\">{x} text</div>;\n", Language::Tsx);
}

#[test]
fn round_trip_syntax_error() {
    let src = "function (\nconst = ;\n";
    let ast = parse(src, Language::TypeScript).unwrap();
    assert!(ast.lossless);
    assert_eq!(render_source(&ast).as_deref(), Some(src));
}

#[test]
fn named_nodes_unchanged() {
    let ast = parse(SAMPLE, Language::TypeScript).unwrap();
    assert_eq!(ast.nodes.len(), 65);
    for n in &ast.nodes {
        let k = ast.kind_str(n).unwrap();
        assert!(!["(", ")", ";", "const", "{", "}", "="].contains(&k), "anonymous kind {k}");
    }
}

#[test]
fn tokens_cover_anonymous() {
    let ast = parse("a + b;", Language::TypeScript).unwrap();
    let texts: Vec<&str> = ast.tokens.iter().map(|t| ast.strings.get(t.text).unwrap()).collect();
    assert_eq!(texts, ["a", "+", "b", ";"]);
    let plus = &ast.tokens[1];
    assert!(!plus.named);
    let owner = &ast.nodes[plus.owner as usize];
    assert_eq!(ast.kind_str(owner), Some("binary_expression"));
}

#[test]
fn binary_v2_round_trip() {
    let ast = parse(SAMPLE, Language::TypeScript).unwrap();
    let mut buf = Vec::new();
    ast.write_to(&mut buf).unwrap();
    let back = AstFile::read_from(&mut buf.as_slice()).unwrap();
    assert_eq!(back.tokens, ast.tokens);
    assert_eq!(back.trailing, ast.trailing);
    assert_eq!(back.lossless, ast.lossless);
    assert_eq!(render_source(&back).as_deref(), Some(SAMPLE));
}

#[test]
fn reads_v1_files() {
    let ast = parse(SAMPLE, Language::TypeScript).unwrap();
    let mut buf = Vec::new();
    ast.write_to(&mut buf).unwrap();
    let section = 1 + 4 + ast.tokens.len() * 15 + 4;
    buf.truncate(buf.len() - section);
    buf[4..6].copy_from_slice(&1u16.to_le_bytes());
    let back = AstFile::read_from(&mut buf.as_slice()).unwrap();
    assert!(!back.lossless);
    assert!(back.tokens.is_empty());
    assert_eq!(render_source(&back), None);
}

#[test]
fn detect_language() {
    assert_eq!(Language::detect(Path::new("a.ts")), Some(Language::TypeScript));
    assert_eq!(Language::detect(Path::new("a.tsx")), Some(Language::Tsx));
    assert_eq!(Language::detect(Path::new("a.mts")), Some(Language::TypeScript));
    assert_eq!(Language::detect(Path::new("a.cts")), Some(Language::TypeScript));
    assert_eq!(Language::detect(Path::new("a.js")), Some(Language::JavaScript));
    assert_eq!(Language::detect(Path::new("a.py")), None);
    assert_eq!(Language::detect(Path::new("Makefile")), None);
}

#[test]
fn round_trip_javascript() {
    rt(include_str!("../../../fixtures/sample.jsx"), Language::JavaScript);
    for src in [
        "",
        "const a = 1;\r\nconst b = 2;\r\n",
        "let x = 1",
        "/* a */ let /* b */ y = 2 /* c */;\n",
        "const e = <div a=\"b\">{x} text</div>;\n",
        "function (\nconst = ;\n",
        "export * from './a.mjs';\nconst { a, b: c } = require('./m.cjs');\n",
    ] {
        rt(src, Language::JavaScript);
    }
    for f in ["a.js", "a.jsx", "a.mjs", "a.cjs"] {
        assert_eq!(Language::detect(Path::new(f)), Some(Language::JavaScript));
    }
    assert_eq!(Language::JavaScript.id(), 4);
    assert!(matches!(Language::from_id(4), Ok(Language::JavaScript)));
}
