use nimt_core::format::{AstFile, Node, NULL_INDEX, LANG_TYPESCRIPT};

fn sample_ast() -> AstFile {
    let mut ast = AstFile::new(LANG_TYPESCRIPT, [0u8; 32]);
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
    let mut ast = AstFile::new(LANG_TYPESCRIPT, [0u8; 32]);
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
