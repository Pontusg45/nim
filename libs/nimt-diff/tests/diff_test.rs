use nimt_core::Language;
use nimt_core::parser::parse;
use nimt_diff::{diff, Edit};

#[test]
fn identical_files_produce_no_edits() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = parse(source, Language::TypeScript).unwrap();
    let result = diff(&ast, &ast);
    assert!(result.edits.is_empty());
}

#[test]
fn diff_fixtures_produces_edits() {
    let old = parse(
        include_str!("../../../fixtures/sample.ts"),
        Language::TypeScript,
    )
    .unwrap();
    let new = parse(
        include_str!("../../../fixtures/sample_modified.ts"),
        Language::TypeScript,
    )
    .unwrap();
    let result = diff(&old, &new);
    assert!(!result.edits.is_empty());
    insta::assert_debug_snapshot!("fixture_diff", result.edits);
}

#[test]
fn adding_function_produces_insert() {
    let old_source = "function foo() {}";
    let new_source = "function foo() {}\nfunction bar() {}";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    assert!(result.edits.iter().any(|e| matches!(e, Edit::Insert { node, .. } if node.identity.as_deref() == Some("bar"))));
}

#[test]
fn removing_function_produces_delete() {
    let old_source = "function foo() {}\nfunction bar() {}";
    let new_source = "function foo() {}";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    assert!(result.edits.iter().any(|e| matches!(e, Edit::Delete { node } if node.identity.as_deref() == Some("bar"))));
}

#[test]
fn both_empty_produces_no_edits() {
    let old = parse("", Language::TypeScript).unwrap();
    let new = parse("", Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    assert!(result.edits.is_empty());
}

#[test]
fn adding_interface_field_produces_insert() {
    let old_source = "interface Foo { a: number; }";
    let new_source = "interface Foo { a: number; b: string; }";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    assert!(!result.edits.is_empty());
    assert!(result.edits.iter().any(|e| matches!(e, Edit::Insert { .. })));
}

#[test]
fn diff_display_format() {
    let insert = Edit::Insert {
        parent: nimt_diff::NodeRef {
            kind: "program".into(),
            identity: None,
        },
        node: nimt_diff::NodeRef {
            kind: "function_declaration".into(),
            identity: Some("foo".into()),
        },
    };
    let display = format!("{insert}");
    assert!(display.contains("+"));
    assert!(display.contains("function_declaration"));
    assert!(display.contains("foo"));
}
