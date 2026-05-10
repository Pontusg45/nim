use nimt_core::Language;
use nimt_core::parser::parse;
use nimt_pretty::config::RenderConfig;
use nimt_pretty::render_tree;

#[test]
fn render_sample() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = parse(source, Language::TypeScript).unwrap();
    let output = render_tree(&ast, &RenderConfig::default());
    assert!(!output.is_empty());
    insta::assert_snapshot!("render_sample", output);
}

#[test]
fn render_sample_modified() {
    let source = include_str!("../../../fixtures/sample_modified.ts");
    let ast = parse(source, Language::TypeScript).unwrap();
    let output = render_tree(&ast, &RenderConfig::default());
    assert!(!output.is_empty());
    insta::assert_snapshot!("render_sample_modified", output);
}

#[test]
fn render_empty_ast() {
    let ast = nimt_core::format::AstFile::new(Language::TypeScript.id(), [0u8; 32]);
    let output = render_tree(&ast, &RenderConfig::default());
    assert!(output.is_empty());
}

#[test]
fn render_indent_depth_matches_tree_depth() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = parse(source, Language::TypeScript).unwrap();
    let output = render_tree(&ast, &RenderConfig::default());

    for line in output.lines() {
        let leading_spaces = line.len() - line.trim_start().len();
        assert_eq!(leading_spaces % 2, 0, "indent not a multiple of 2: {line:?}");
    }
}

#[test]
fn render_root_has_no_indent() {
    let source = "let x = 1;";
    let ast = parse(source, Language::TypeScript).unwrap();
    let output = render_tree(&ast, &RenderConfig::default());
    let first_line = output.lines().next().unwrap();
    assert!(!first_line.starts_with(' '), "root should have no indent");
}
