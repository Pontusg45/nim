use nimt_core::Language;
use nimt_core::parser::parse;

#[test]
fn function_gets_name_identity() {
    let ast = parse("function hello() {}", Language::TypeScript).unwrap();
    let func = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("function_declaration")
    }).unwrap();
    assert_eq!(ast.identity_str(func), Some("hello"));
}

#[test]
fn interface_gets_name_identity() {
    let ast = parse("interface User { name: string; }", Language::TypeScript).unwrap();
    let iface = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("interface_declaration")
    }).unwrap();
    assert_eq!(ast.identity_str(iface), Some("User"));
}

#[test]
fn variable_declaration_gets_name_identity() {
    let ast = parse("const x = 42;", Language::TypeScript).unwrap();
    let var_decl = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("variable_declarator")
    }).unwrap();
    assert_eq!(ast.identity_str(var_decl), Some("x"));
}

#[test]
fn leaf_node_gets_text_identity() {
    let ast = parse("const x = 42;", Language::TypeScript).unwrap();
    let num_node = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("number") && ast.identity_str(n) == Some("42")
    });
    assert!(num_node.is_some(), "leaf number node should have text as identity");
}

#[test]
fn structural_node_without_name_gets_no_identity() {
    let ast = parse("function hello() { return 1; }", Language::TypeScript).unwrap();
    let block = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("statement_block")
    }).unwrap();
    assert_eq!(ast.identity_str(block), None);
}

#[test]
fn class_gets_name_identity() {
    let ast = parse("class Dog {}", Language::TypeScript).unwrap();
    let class = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("class_declaration")
    }).unwrap();
    assert_eq!(ast.identity_str(class), Some("Dog"));
}

#[test]
fn arrow_function_in_const_gets_variable_name() {
    let ast = parse("const greet = () => {};", Language::TypeScript).unwrap();
    let var_decl = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("variable_declarator")
    }).unwrap();
    assert_eq!(ast.identity_str(var_decl), Some("greet"));
}

#[test]
fn type_alias_gets_name_identity() {
    let ast = parse("type ID = string;", Language::TypeScript).unwrap();
    let alias = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("type_alias_declaration")
    }).unwrap();
    assert_eq!(ast.identity_str(alias), Some("ID"));
}
