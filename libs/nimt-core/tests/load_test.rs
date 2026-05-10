use nimt_core::Language;
use nimt_core::load::{load_ast, SourceFormat};

#[test]
fn load_from_source_string() {
    let source = "function hello() {}";
    let mut reader = source.as_bytes();
    let ast = load_ast(&mut reader, SourceFormat::Source(Language::TypeScript)).unwrap();
    assert!(!ast.nodes.is_empty());
}

#[test]
fn load_from_ast_binary() {
    let source = include_str!("../../../fixtures/sample.ts");
    let original = nimt_core::parser::parse(source, Language::TypeScript).unwrap();

    let mut buf = Vec::new();
    original.write_to(&mut buf).unwrap();

    let mut reader = buf.as_slice();
    let restored = load_ast(&mut reader, SourceFormat::AstBinary).unwrap();
    assert_eq!(original.nodes.len(), restored.nodes.len());
}

#[test]
fn load_source_empty() {
    let source = "";
    let mut reader = source.as_bytes();
    let ast = load_ast(&mut reader, SourceFormat::Source(Language::TypeScript)).unwrap();
    assert!(!ast.nodes.is_empty());
}

#[test]
fn load_ast_binary_invalid() {
    let garbage = b"not a valid ast file";
    let mut reader = garbage.as_slice();
    let result = load_ast(&mut reader, SourceFormat::AstBinary);
    assert!(result.is_err());
}
