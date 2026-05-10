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
            span_start: 0,
            span_end: 100,
        },
        node: nimt_diff::NodeRef {
            kind: "function_declaration".into(),
            identity: Some("foo".into()),
            span_start: 10,
            span_end: 50,
        },
    };
    let display = format!("{insert}");
    assert!(display.contains("+"));
    assert!(display.contains("function_declaration"));
    assert!(display.contains("foo"));
    assert!(display.contains("[10..50]"));
}

#[test]
fn modifying_function_body_produces_update() {
    let old_source = "function greet() { return 'hello'; }";
    let new_source = "function greet() { return 'goodbye'; }";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    assert!(
        result.edits.iter().any(|e| matches!(
            e,
            Edit::Update { node, .. } if node.identity.as_deref() == Some("greet")
        )),
        "expected Update for greet, got: {:?}",
        result.edits
    );
}

#[test]
fn modifying_interface_field_produces_update() {
    let old_source = "interface Foo { a: number; }";
    let new_source = "interface Foo { a: string; }";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    assert!(
        result.edits.iter().any(|e| matches!(
            e,
            Edit::Update { node, .. } if node.identity.as_deref() == Some("Foo")
        )),
        "expected Update for Foo, got: {:?}",
        result.edits
    );
}

#[test]
fn update_populates_both_node_and_old_ref() {
    let old_source = "function greet() { return 'hello'; }";
    let new_source = "function greet() { return 'goodbye'; }";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    let update = result.edits.iter().find(|e| matches!(
        e,
        Edit::Update { node, .. } if node.identity.as_deref() == Some("greet")
    ));
    assert!(update.is_some(), "expected Update for greet");
    if let Some(Edit::Update { node, old: old_ref }) = update {
        assert_eq!(node.kind, "function_declaration");
        assert_eq!(old_ref.kind, "function_declaration");
        assert!(node.identity.is_some());
        assert!(old_ref.identity.is_some());
    }
}

#[test]
fn unchanged_function_produces_no_update() {
    let source = "function greet() { return 'hello'; }";
    let ast = parse(source, Language::TypeScript).unwrap();
    let result = diff(&ast, &ast);
    assert!(result.edits.is_empty());
}

#[test]
fn diff_many_functions_detects_insert_at_end() {
    let old_funcs: Vec<String> = (0..50)
        .map(|i| format!("function f{i}() {{}}"))
        .collect();
    let old_source = old_funcs.join("\n");

    let mut new_funcs = old_funcs.clone();
    new_funcs.push("function f50() {}".to_string());
    let new_source = new_funcs.join("\n");

    let old = parse(&old_source, Language::TypeScript).unwrap();
    let new = parse(&new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);

    assert!(result.edits.iter().any(|e| matches!(
        e,
        Edit::Insert { node, .. } if node.identity.as_deref() == Some("f50")
    )));
    let delete_count = result.edits.iter().filter(|e| matches!(e, Edit::Delete { .. })).count();
    assert_eq!(delete_count, 0, "no functions should be deleted");
}

#[test]
fn diff_many_functions_detects_delete_in_middle() {
    let old_funcs: Vec<String> = (0..50)
        .map(|i| format!("function f{i}() {{}}"))
        .collect();
    let old_source = old_funcs.join("\n");

    let new_funcs: Vec<String> = (0..50)
        .filter(|i| *i != 25)
        .map(|i| format!("function f{i}() {{}}"))
        .collect();
    let new_source = new_funcs.join("\n");

    let old = parse(&old_source, Language::TypeScript).unwrap();
    let new = parse(&new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);

    assert!(result.edits.iter().any(|e| matches!(
        e,
        Edit::Delete { node } if node.identity.as_deref() == Some("f25")
    )));
    let insert_count = result.edits.iter().filter(|e| matches!(e, Edit::Insert { .. })).count();
    assert_eq!(insert_count, 0, "no functions should be inserted");
}

#[test]
fn diff_unnamed_nodes_match_positionally() {
    let old_source = "function foo(a: number, b: string) {}";
    let new_source = "function foo(a: number, b: string, c: boolean) {}";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    assert!(result.edits.iter().any(|e| matches!(e, Edit::Insert { .. })));
    let delete_count = result.edits.iter().filter(|e| matches!(e, Edit::Delete { .. })).count();
    assert_eq!(delete_count, 0, "existing params should not be deleted");
}

#[test]
fn insert_edit_has_nonzero_span() {
    let old_source = "function foo() {}";
    let new_source = "function foo() {}\nfunction bar() {}";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    let insert = result.edits.iter().find(|e| matches!(e, Edit::Insert { node, .. } if node.identity.as_deref() == Some("bar"))).unwrap();
    if let Edit::Insert { node, .. } = insert {
        assert!(node.span_end > node.span_start, "insert span should be nonzero");
    }
}

#[test]
fn delete_edit_has_nonzero_span() {
    let old_source = "function foo() {}\nfunction bar() {}";
    let new_source = "function foo() {}";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    let delete = result.edits.iter().find(|e| matches!(e, Edit::Delete { node } if node.identity.as_deref() == Some("bar"))).unwrap();
    if let Edit::Delete { node } = delete {
        assert!(node.span_end > node.span_start, "delete span should be nonzero");
    }
}

#[test]
fn update_edit_has_spans_on_both_refs() {
    let old_source = "function greet() { return 'hello'; }";
    let new_source = "function greet() { return 'goodbye'; }";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    let update = result.edits.iter().find(|e| matches!(e, Edit::Update { node, .. } if node.identity.as_deref() == Some("greet"))).unwrap();
    if let Edit::Update { node, old: old_ref } = update {
        assert!(node.span_end > node.span_start);
        assert!(old_ref.span_end > old_ref.span_start);
    }
}
