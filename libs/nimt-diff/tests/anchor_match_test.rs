use nimt_core::anchor::{anchor_tree, AnchorTree};
use nimt_core::parser::parse;
use nimt_core::Language;
use nimt_diff::anchor::*;

fn tree(src: &str) -> AnchorTree {
    anchor_tree(&parse(src, Language::TypeScript).unwrap())
}

/// Diff `a` → `b` with fresh ids for `a` and matcher-carried ids for `b`.
fn run(a: &str, b: &str) -> (AnchorTree, Vec<NodeId>, AnchorTree, Vec<NodeId>, Vec<Edit>) {
    let (ta, tb) = (tree(a), tree(b));
    let ids_a: Vec<NodeId> = (0..ta.len() as u64).map(NodeId).collect();
    let mut next = 1000;
    let ids_b = assign_ids(&ids_a, &match_trees(&ta, &tb), || {
        next += 1;
        NodeId(next)
    });
    let e = edits(&ta, &ids_a, &tb, &ids_b);
    (ta, ids_a, tb, ids_b, e)
}

#[test]
fn unchanged_has_no_edits() {
    let src = "function f() { a(); }\nclass C { m() {} }\n";
    let (_, a, _, b, e) = run(src, src);
    assert_eq!(a, b);
    assert!(e.is_empty(), "{e:?}");
}

#[test]
fn rename_with_body_edit_keeps_id() {
    let (_, ids_a, tb, ids_b, e) = run(
        "function greet(name: string) {\n  const msg = 'hi ' + name;\n  log(msg);\n  return msg;\n}\n",
        "function hello(name: string) {\n  const msg = 'hi ' + name;\n  log(msg, 1);\n  return msg;\n}\n",
    );
    assert_eq!(ids_b[0], ids_a[0]);
    assert_eq!(tb.anchors[0].name.as_deref(), Some("hello"));
    assert!(e.contains(&Edit::Rename { id: ids_a[0], old: "greet".into(), new: "hello".into() }), "{e:?}");
    // The edited statement keeps its id and gets a token-level update.
    assert_eq!(ids_b[2], ids_a[2]);
    let upd = e.iter().find(|x| matches!(x, Edit::Update { id, .. } if *id == ids_a[2])).unwrap();
    let Edit::Update { tokens, trivia_only, .. } = upd else { unreachable!() };
    assert!(!trivia_only);
    assert!(!tokens.is_empty());
    // Function itself: rename only, no Update.
    assert!(!e.iter().any(|x| matches!(x, Edit::Update { id, .. } if *id == ids_a[0])), "{e:?}");
    assert_eq!(e.len(), 2, "{e:?}");
}

#[test]
fn exported_rename_reported_once() {
    let (_, _, _, _, e) = run(
        "export function greet() { a(); b(); c(); }\n",
        "export function hello() { a(); b(); c(); }\n",
    );
    let renames = e.iter().filter(|x| matches!(x, Edit::Rename { .. })).count();
    assert_eq!(renames, 1, "{e:?}");
}

#[test]
fn operator_change_is_token_update() {
    let (_, ids_a, _, _, e) = run("function f() { return a + b; }\n", "function f() { return a - b; }\n");
    assert_eq!(
        e,
        vec![Edit::Update {
            id: ids_a[1],
            tokens: vec![TokenChange { old: 2..3, new: 2..3, old_text: "+".into(), new_text: "-".into() }],
            trivia_only: false,
        }]
    );
}

#[test]
fn reformat_is_trivia_only() {
    let (_, ids_a, _, ids_b, e) = run("function f() { a(); }\n", "function f()\n{\n    a();\n}\n");
    assert_eq!(ids_a, ids_b);
    assert!(e.iter().all(|x| matches!(x, Edit::Update { trivia_only: true, .. })), "{e:?}");
}

#[test]
fn identical_statements_keep_distinct_ids() {
    let (_, ids_a, _, ids_b, e) = run("function f() { i++; i++; g(); }\n", "function f() { i++; g(); }\n");
    // One i++ deleted; g() keeps its id.
    assert_eq!(ids_b[2], ids_a[3]);
    assert_eq!(e.iter().filter(|x| matches!(x, Edit::Delete { .. })).count(), 1, "{e:?}");
}

#[test]
fn insert_and_delete_report_subtree_roots() {
    let (_, ids_a, _, ids_b, e) = run(
        "function f() { a(); }\nfunction g() { b(); c(); }\n",
        "function f() { a(); }\nfunction h(x) { if (x) { y(); } }\n",
    );
    assert_eq!(ids_b[0], ids_a[0]);
    assert!(e.contains(&Edit::Delete { id: ids_a[2] }), "{e:?}");
    assert!(e.contains(&Edit::Insert { id: ids_b[2], parent: None, after: Some(ids_a[0]) }), "{e:?}");
    assert_eq!(e.len(), 2, "{e:?}");
}

#[test]
fn reorder_matches_exactly() {
    let (_, ids_a, _, ids_b, e) = run(
        "function f() { a(); }\nfunction g() { b(); }\n",
        "function g() { b(); }\nfunction f() { a(); }\n",
    );
    assert_eq!(ids_b, vec![ids_a[2], ids_a[3], ids_a[0], ids_a[1]]);
    assert!(e.iter().all(|x| matches!(x, Edit::Update { trivia_only: true, .. })), "{e:?}");
}
