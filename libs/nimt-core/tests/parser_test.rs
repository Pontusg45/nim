use nimt_core::format::LANG_TYPESCRIPT;
use nimt_core::parser::parse;

fn render_simple(ast: &nimt_core::format::AstFile) -> String {
    let mut out = String::new();
    render_node(ast, 0, 0, &mut out);
    out
}

fn render_node(ast: &nimt_core::format::AstFile, idx: u32, depth: usize, out: &mut String) {
    let Some(node) = ast.node(idx) else { return };
    let kind = ast.kind_str(node).unwrap_or("?");
    let indent = "  ".repeat(depth);
    match ast.identity_str(node) {
        Some(name) => out.push_str(&format!("{indent}{kind}: {name}\n")),
        None => out.push_str(&format!("{indent}{kind}\n")),
    }
    for child in ast.children(idx) {
        render_node(ast, child, depth + 1, out);
    }
}

#[test]
fn parse_sample_ts() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = parse(source, LANG_TYPESCRIPT).unwrap();
    assert!(ast.nodes.len() > 0);
    assert_eq!(ast.kind_str(&ast.nodes[0]), Some("program"));
    insta::assert_snapshot!("sample_tree", render_simple(&ast));
}

#[test]
fn parse_sample_modified_ts() {
    let source = include_str!("../../../fixtures/sample_modified.ts");
    let ast = parse(source, LANG_TYPESCRIPT).unwrap();
    assert!(ast.nodes.len() > 0);
    insta::assert_snapshot!("sample_modified_tree", render_simple(&ast));
}

#[test]
fn parse_extracts_identities() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = parse(source, LANG_TYPESCRIPT).unwrap();
    let identities: Vec<&str> = ast
        .nodes
        .iter()
        .filter_map(|n| ast.identity_str(n))
        .collect();
    assert!(identities.contains(&"User"));
    assert!(identities.contains(&"getUser"));
    assert!(identities.contains(&"formatUser"));
}

#[test]
fn parse_tsx_content() {
    let source = r#"
        const App = () => <div>Hello</div>;
        export default App;
    "#;
    let ast = parse(source, nimt_core::format::LANG_TSX).unwrap();
    assert!(ast.nodes.len() > 0);
    assert_eq!(ast.language, nimt_core::format::LANG_TSX);
}

#[test]
fn parse_empty_source() {
    let ast = parse("", LANG_TYPESCRIPT).unwrap();
    assert!(ast.nodes.len() > 0);
    assert_eq!(ast.kind_str(&ast.nodes[0]), Some("program"));
}

#[test]
fn parse_unsupported_language() {
    let result = parse("let x = 1;", 99);
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(err.contains("unsupported language"));
}
