use nimt_core::Language;
use nimt_core::parser::parse;
use nimt_core::search::{SearchQuery, search};

fn sample_ast() -> nimt_core::format::AstFile {
    let source = include_str!("../../../fixtures/sample.ts");
    parse(source, Language::TypeScript).unwrap()
}

#[test]
fn search_by_kind_finds_functions() {
    let ast = sample_ast();
    let query = SearchQuery {
        kind: Some("function_declaration".to_string()),
        identity: None,
        max_depth: None,
        max_results: None,
    };
    let results = search(&ast, &query);
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|m| m.kind == "function_declaration"));
    let identities: Vec<&str> = results.iter().filter_map(|m| m.identity.as_deref()).collect();
    assert!(identities.contains(&"getUser"));
    assert!(identities.contains(&"formatUser"));
}

#[test]
fn search_by_identity_finds_matching() {
    let ast = sample_ast();
    let query = SearchQuery {
        kind: None,
        identity: Some("User".to_string()),
        max_depth: None,
        max_results: None,
    };
    let results = search(&ast, &query);
    // Should match nodes whose identity contains "User":
    // User (type_identifier, interface_declaration), getUser, formatUser, etc.
    assert!(results.len() >= 3);
    assert!(results.iter().all(|m| {
        m.identity.as_ref().map_or(false, |id| id.contains("User"))
    }));
}

#[test]
fn both_filters_use_and_logic() {
    let ast = sample_ast();
    let query = SearchQuery {
        kind: Some("function_declaration".to_string()),
        identity: Some("getUser".to_string()),
        max_depth: None,
        max_results: None,
    };
    let results = search(&ast, &query);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].kind, "function_declaration");
    assert_eq!(results[0].identity.as_deref(), Some("getUser"));
}

#[test]
fn no_filters_returns_all_nodes() {
    let ast = sample_ast();
    let query = SearchQuery {
        kind: None,
        identity: None,
        max_depth: None,
        max_results: None,
    };
    let results = search(&ast, &query);
    assert_eq!(results.len(), ast.nodes.len());
}

#[test]
fn no_matches_returns_empty() {
    let ast = sample_ast();
    let query = SearchQuery {
        kind: Some("class_declaration".to_string()),
        identity: None,
        max_depth: None,
        max_results: None,
    };
    let results = search(&ast, &query);
    assert!(results.is_empty());
}

#[test]
fn matches_include_span_and_depth() {
    let ast = sample_ast();
    let query = SearchQuery {
        kind: Some("interface_declaration".to_string()),
        identity: None,
        max_depth: None,
        max_results: None,
    };
    let results = search(&ast, &query);
    assert_eq!(results.len(), 1);
    let m = &results[0];
    assert_eq!(m.kind, "interface_declaration");
    assert_eq!(m.identity.as_deref(), Some("User"));
    assert!(m.span_start < m.span_end, "span should be non-empty");
    assert_eq!(m.depth, 1, "interface_declaration is a direct child of program");
}

#[test]
fn identity_is_substring_match() {
    let ast = sample_ast();
    // "get" should match "getUser" identity
    let query = SearchQuery {
        kind: None,
        identity: Some("get".to_string()),
        max_depth: None,
        max_results: None,
    };
    let results = search(&ast, &query);
    assert!(!results.is_empty());
    assert!(results.iter().all(|m| {
        m.identity.as_ref().map_or(false, |id| id.contains("get"))
    }));
    // Should include at least the getUser function and its identifier child
    let has_get_user = results.iter().any(|m| m.identity.as_deref() == Some("getUser"));
    assert!(has_get_user);
}

#[test]
fn search_with_max_depth_limits_results() {
    let ast = parse("function foo() { return 1; }", Language::TypeScript).unwrap();
    let shallow = search(&ast, &SearchQuery {
        kind: None, identity: None, max_depth: Some(1), max_results: None,
    });
    let deep = search(&ast, &SearchQuery {
        kind: None, identity: None, max_depth: None, max_results: None,
    });
    assert!(shallow.len() < deep.len());
    assert!(shallow.iter().all(|m| m.depth <= 1));
}

#[test]
fn search_with_max_results_limits_count() {
    let source = "function a() {}\nfunction b() {}\nfunction c() {}";
    let ast = parse(source, Language::TypeScript).unwrap();
    let results = search(&ast, &SearchQuery {
        kind: Some("function_declaration".into()), identity: None,
        max_depth: None, max_results: Some(2),
    });
    assert_eq!(results.len(), 2);
}

#[test]
fn search_max_results_zero_returns_empty() {
    let ast = parse("function foo() {}", Language::TypeScript).unwrap();
    let results = search(&ast, &SearchQuery {
        kind: None, identity: None, max_depth: None, max_results: Some(0),
    });
    assert!(results.is_empty());
}
