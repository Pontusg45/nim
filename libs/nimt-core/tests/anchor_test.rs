use nimt_core::anchor::{anchor_tree, AnchorTree, OwnItem};
use nimt_core::format::{FLAG_ANCHOR, FLAG_ERROR, FLAG_EXTRA, FLAG_NAMED};
use nimt_core::parser::parse;
use nimt_core::Language;

fn tree(src: &str) -> AnchorTree {
    anchor_tree(&parse(src, Language::TypeScript).unwrap())
}

fn root_shape(src: &str) -> u64 {
    parse(src, Language::TypeScript).unwrap().nodes[0].shape_hash
}

#[test]
fn shape_hash_sees_anonymous_operators() {
    assert_ne!(root_shape("let x = a + b;\n"), root_shape("let x = a - b;\n"));
}

#[test]
fn shape_hash_ignores_trivia_and_comments() {
    let base = root_shape("function f(a) { return a + 1; }\n");
    assert_eq!(base, root_shape("function  f(a)\n{\n  return a+1;\n}\n"));
    assert_eq!(base, root_shape("// note\nfunction f(a) { /* x */ return a + 1; }\n"));
}

#[test]
fn flags_are_set() {
    let ast = parse("// c\nfunction f() { g(; }\n", Language::TypeScript).unwrap();
    assert!(ast.nodes.iter().all(|n| n.flags & FLAG_NAMED != 0));
    assert!(ast.nodes.iter().any(|n| n.flags & FLAG_EXTRA != 0 && ast.kind_str(n) == Some("comment")));
    assert!(ast.nodes.iter().any(|n| n.flags & FLAG_ERROR != 0));
    let anchors: Vec<_> = ast
        .nodes
        .iter()
        .filter(|n| n.flags & FLAG_ANCHOR != 0)
        .map(|n| ast.kind_str(n).unwrap())
        .collect();
    assert!(anchors.contains(&"function_declaration"));
    assert!(!anchors.contains(&"comment"));
    assert!(!anchors.contains(&"program"));
}

#[test]
fn declarations_and_statements_are_anchors() {
    let t = tree("export function f(a: number) {\n  const y = a;\n  if (y) { g(); }\n  return y;\n}\nclass C { m() { h(); } }\n");
    let kinds: Vec<_> = t.anchors.iter().map(|a| (a.kind.as_str(), a.name.as_deref())).collect();
    assert_eq!(
        kinds,
        vec![
            ("export_statement", Some("f")),
            ("function_declaration", Some("f")),
            ("lexical_declaration", Some("y")),
            ("if_statement", None),
            ("expression_statement", None),
            ("return_statement", None),
            ("class_declaration", Some("C")),
            ("method_definition", Some("m")),
            ("expression_statement", None),
        ]
    );
    assert_eq!(t.roots, vec![0, 6]);
    assert_eq!(t.anchors[1].parent, Some(0));
    assert_eq!(t.anchors[4].parent, Some(3));
    assert_eq!(t.anchors[1].children, vec![2, 3, 5]);
}

#[test]
fn own_items_use_child_placeholders() {
    let t = tree("function f() { a(); b(); }\n");
    let f = &t.anchors[0];
    let children: Vec<_> = f.own.iter().filter(|i| matches!(i, OwnItem::Child(_))).collect();
    assert_eq!(children, vec![&OwnItem::Child(1), &OwnItem::Child(2)]);
}

#[test]
fn content_vs_own_hashes() {
    let a = tree("function f() { a(); }\n");
    let b = tree("function f() { b(); }\n");
    let c = tree("function f() {\n  a();\n}\n");
    // Body statement change: f's own content unchanged, subtree content changed.
    assert_eq!(a.anchors[0].own_content, b.anchors[0].own_content);
    assert_ne!(a.anchors[0].content_hash, b.anchors[0].content_hash);
    // Reformat: content differs, shape equal.
    assert_ne!(a.anchors[0].content_hash, c.anchors[0].content_hash);
    assert_eq!(a.anchors[0].shape_hash, c.anchors[0].shape_hash);
    assert_eq!(a.anchors[0].own_shape, c.anchors[0].own_shape);
}

#[test]
fn error_region_marks_enclosing_anchor() {
    let t = tree("function ok() { a(); }\nfunction bad() { g(; }\n");
    assert!(!t.anchors[0].error);
    assert!(t.anchors.iter().any(|a| a.error));
}


fn doc_owner(src: &str) -> Vec<(String, String)> {
    // (comment text, kind of its parent) for every comment.
    let ast = parse(src, Language::TypeScript).unwrap();
    ast.nodes
        .iter()
        .filter(|n| ast.kind_str(n) == Some("comment"))
        .map(|n| {
            let text = &src[n.span_start as usize..n.span_end as usize];
            let parent = ast.kind_str(&ast.nodes[n.parent as usize]).unwrap().to_string();
            (text.to_string(), parent)
        })
        .collect()
}

#[test]
fn doc_comments_attach_to_following_declaration() {
    let src = "a();\n/** Adds. */\n// more\nexport function add() {}\n\n// detached\n\nfunction b() {}\nc(); // trailing\nfunction d() {}\n";
    assert_eq!(
        doc_owner(src),
        vec![
            ("/** Adds. */".into(), "export_statement".into()),
            ("// more".into(), "export_statement".into()),
            ("// detached".into(), "program".into()),
            ("// trailing".into(), "program".into()),
        ]
    );
    let ast = parse(src, Language::TypeScript).unwrap();
    assert_eq!(nimt_core::source::render_source(&ast).as_deref(), Some(src));
    let t = anchor_tree(&ast);
    let add = t.anchors.iter().find(|a| a.kind == "export_statement").unwrap();
    assert_eq!(&src[add.span.0 as usize..add.span.0 as usize + 3], "/**");
}

#[test]
fn doc_comment_inside_class_body() {
    let src = "class C {\n  /** m doc */\n  m() {}\n}\n";
    assert_eq!(doc_owner(src), vec![("/** m doc */".into(), "method_definition".into())]);
}

#[test]
fn doc_comment_edit_is_trivia_only() {
    let a = tree("/** one */\nfunction f() { x(); }\n");
    let b = tree("/** two */\nfunction f() { x(); }\n");
    assert_ne!(a.anchors[0].content_hash, b.anchors[0].content_hash);
    assert_eq!(a.anchors[0].shape_hash, b.anchors[0].shape_hash);
    assert_eq!(a.anchors[0].own_shape, b.anchors[0].own_shape);
}

#[test]
fn line_owners_per_statement() {
    use nimt_core::anchor::line_owners;
    let src = "// doc\nfunction f() {\n  let a = 1;\n\n  return a;\n}\nconst s = `x\ny`;\n";
    let ast = parse(src, Language::TypeScript).unwrap();
    let t = anchor_tree(&ast);
    let lines = line_owners(&ast, &t);
    assert_eq!(lines.len(), src.lines().count());
    let name = |l: usize| -> Vec<String> {
        lines[l].iter().map(|&a| format!("{}:{}", t.anchors[a].kind, t.anchors[a].name.clone().unwrap_or_default())).collect()
    };
    let f = name(1);
    assert_eq!(name(0), f, "doc comment belongs to f");
    assert_eq!(f.len(), 1);
    assert!(f[0].starts_with("function_declaration"), "{f:?}");
    let let_line = name(2);
    assert_ne!(let_line, f);
    assert_eq!(name(3), name(4), "blank line goes to the next statement");
    assert_eq!(name(5), f, "closing brace is f's own token");
    assert_eq!(name(6), name(7), "multi-line template string");
}

#[test]
fn own_items_render_the_source() {
    use nimt_core::anchor::render_anchor_tree;
    for src in [
        "",
        "\n\n",
        "// header\nimport x from 'y';\n\nfunction f(a) {\n  if (a) { return 1; }\n  return 2;\n}\n\nclass A { m() { g(); } }\n// tail\n",
        "export const x = 1;\nlet y = { a: 1, b: 2 };\n  \n",
        "function f() { g(; }\n",
    ] {
        assert_eq!(render_anchor_tree(&tree(src)), src, "{src:?}");
    }
}

#[test]
fn javascript_anchors() {
    let src = "/** Doc. */\nexport function f(a) {\n  const x = a + 1;\n  return x;\n}\nclass C {\n  y = 1;\n  m() {}\n}\nconst o = { k: 1 };\n";
    let t = anchor_tree(&parse(src, Language::JavaScript).unwrap());
    let got: Vec<(&str, Option<&str>)> = t.anchors.iter().map(|a| (a.kind.as_str(), a.name.as_deref())).collect();
    for want in [
        ("export_statement", Some("f")),
        ("function_declaration", Some("f")),
        ("lexical_declaration", Some("x")),
        ("return_statement", None),
        ("class_declaration", Some("C")),
        ("field_definition", None),
        ("method_definition", Some("m")),
        ("lexical_declaration", Some("o")),
        ("pair", Some("k")),
    ] {
        assert!(got.contains(&want), "{want:?} missing in {got:?}");
    }
}
