use nimt_core::format::{AstFile, Node, NULL_INDEX};
use nimt_core::Language;

fn sample_ast() -> AstFile {
    let mut ast = AstFile::new(Language::TypeScript.id(), [0u8; 32]);
    ast.kind_table.intern("program");
    ast.kind_table.intern("function_declaration");
    let name_id = ast.strings.intern("main");
    ast.nodes.push(Node {
        kind: 0,
        flags: 0,
        identity: NULL_INDEX,
        parent: NULL_INDEX,
        first_child: 1,
        next_sibling: NULL_INDEX,
        subtree_hash: 0,
        span_start: 0,
        span_end: 100,
    });
    ast.nodes.push(Node {
        kind: 1,
        flags: 0,
        identity: name_id,
        parent: 0,
        first_child: NULL_INDEX,
        next_sibling: NULL_INDEX,
        subtree_hash: 0,
        span_start: 0,
        span_end: 50,
    });
    ast
}

#[test]
fn node_returns_some_for_valid_index() {
    let ast = sample_ast();
    assert!(ast.node(0).is_some());
    assert!(ast.node(1).is_some());
}

#[test]
fn node_returns_none_for_out_of_bounds() {
    let ast = sample_ast();
    assert!(ast.node(2).is_none());
    assert!(ast.node(NULL_INDEX).is_none());
}

#[test]
fn children_iterates_siblings() {
    let ast = sample_ast();
    let children: Vec<u32> = ast.children(0).collect();
    assert_eq!(children, vec![1]);
}

#[test]
fn children_empty_for_leaf() {
    let ast = sample_ast();
    let children: Vec<u32> = ast.children(1).collect();
    assert!(children.is_empty());
}

#[test]
fn identity_str_returns_name() {
    let ast = sample_ast();
    assert_eq!(ast.identity_str(&ast.nodes[1]), Some("main"));
}

#[test]
fn identity_str_returns_none_for_null() {
    let ast = sample_ast();
    assert_eq!(ast.identity_str(&ast.nodes[0]), None);
}

#[test]
fn kind_str_returns_kind_name() {
    let ast = sample_ast();
    assert_eq!(ast.kind_str(&ast.nodes[0]), Some("program"));
    assert_eq!(ast.kind_str(&ast.nodes[1]), Some("function_declaration"));
}

#[test]
fn children_iterates_multiple_siblings() {
    let mut ast = AstFile::new(Language::TypeScript.id(), [0u8; 32]);
    ast.kind_table.intern("program");
    ast.kind_table.intern("function_declaration");
    let foo = ast.strings.intern("foo");
    let bar = ast.strings.intern("bar");
    ast.nodes.push(Node {
        kind: 0, flags: 0, identity: NULL_INDEX, parent: NULL_INDEX,
        first_child: 1, next_sibling: NULL_INDEX, subtree_hash: 0,
        span_start: 0, span_end: 100,
    });
    ast.nodes.push(Node {
        kind: 1, flags: 0, identity: foo, parent: 0,
        first_child: NULL_INDEX, next_sibling: 2, subtree_hash: 0,
        span_start: 0, span_end: 40,
    });
    ast.nodes.push(Node {
        kind: 1, flags: 0, identity: bar, parent: 0,
        first_child: NULL_INDEX, next_sibling: NULL_INDEX, subtree_hash: 0,
        span_start: 41, span_end: 80,
    });
    let children: Vec<u32> = ast.children(0).collect();
    assert_eq!(children, vec![1, 2]);
}

#[test]
fn validate_passes_for_valid_ast() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = nimt_core::parser::parse(source, Language::TypeScript).unwrap();
    assert!(ast.validate().is_ok());
}

#[test]
fn validate_catches_bad_first_child() {
    let mut ast = sample_ast();
    ast.nodes[0].first_child = 999;
    assert!(ast.validate().is_err());
}

#[test]
fn validate_catches_bad_next_sibling() {
    let mut ast = sample_ast();
    ast.nodes[1].next_sibling = 999;
    assert!(ast.validate().is_err());
}

#[test]
fn validate_catches_bad_parent() {
    let mut ast = sample_ast();
    ast.nodes[1].parent = 999;
    assert!(ast.validate().is_err());
}

#[test]
fn validate_catches_bad_identity_index() {
    let mut ast = sample_ast();
    ast.nodes[1].identity = 999;
    assert!(ast.validate().is_err());
}

#[test]
fn validate_catches_bad_kind_index() {
    let mut ast = sample_ast();
    ast.nodes[0].kind = 999;
    assert!(ast.validate().is_err());
}

#[test]
fn validate_accepts_null_indices() {
    let ast = sample_ast();
    assert!(ast.validate().is_ok());
}

#[test]
fn parent_idx_returns_none_for_root() {
    let ast = sample_ast();
    assert_eq!(ast.nodes[0].parent_idx(), None);
}

#[test]
fn parent_idx_returns_some_for_child() {
    let ast = sample_ast();
    assert_eq!(ast.nodes[1].parent_idx(), Some(0));
}

#[test]
fn first_child_idx_returns_none_for_leaf() {
    let ast = sample_ast();
    assert_eq!(ast.nodes[1].first_child_idx(), None);
}

#[test]
fn first_child_idx_returns_some_for_parent() {
    let ast = sample_ast();
    assert_eq!(ast.nodes[0].first_child_idx(), Some(1));
}

#[test]
fn next_sibling_idx_returns_none_when_last() {
    let ast = sample_ast();
    assert_eq!(ast.nodes[1].next_sibling_idx(), None);
}

#[test]
fn identity_idx_returns_none_for_no_identity() {
    let ast = sample_ast();
    assert_eq!(ast.nodes[0].identity_idx(), None);
}

#[test]
fn identity_idx_returns_some_when_present() {
    let ast = sample_ast();
    assert!(ast.nodes[1].identity_idx().is_some());
}
