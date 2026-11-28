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
    // One of the two moved relative to the other; its trivia change is folded in.
    let moves: Vec<_> = e.iter().filter(|x| matches!(x, Edit::Move { .. })).collect();
    assert_eq!(moves.len(), 1, "{e:?}");
    assert!(e.iter().all(|x| matches!(x, Edit::Move { new_parent: None, .. } | Edit::Update { trivia_only: true, .. })), "{e:?}");
}

#[test]
fn method_moved_between_classes() {
    let (_, ids_a, tb, ids_b, e) = run(
        "class A {
  m(x) { const y = x * 2; return y + 1; }
  k() {}
}
class B {
  z() {}
}
",
        "class A {
  k() {}
}
class B {
  z() {}
  m(x) { const y = x * 2; return y + 1; }
}
",
    );
    // A, m, (2 stmts), k, B, z
    let m_id = ids_a[1];
    assert!(ids_b.contains(&m_id));
    let n = ids_b.iter().position(|&i| i == m_id).unwrap();
    assert_eq!(tb.anchors[tb.anchors[n].parent.unwrap()].name.as_deref(), Some("B"));
    let b_id = ids_a[5];
    let z_id = ids_a[6];
    assert!(
        e.contains(&Edit::Move { id: m_id, new_parent: Some(b_id), after: Some(z_id), new_path: None }),
        "{e:?}"
    );
    assert!(!e.iter().any(|x| matches!(x, Edit::Insert { .. } | Edit::Delete { .. })), "{e:?}");
}

#[test]
fn statement_moved_between_functions() {
    let (_, ids_a, _, ids_b, e) = run(
        "function f() { prepare(config, 42); a(); }
function g() { b(); }
",
        "function f() { a(); }
function g() { prepare(config, 42); b(); }
",
    );
    let moved = ids_a[1];
    assert_eq!(ids_b[3], moved);
    assert!(e.iter().any(|x| matches!(x, Edit::Move { id, new_parent: Some(p), .. } if *id == moved && *p == ids_a[3])), "{e:?}");
}

#[test]
fn error_region_gives_opaque_edit() {
    let (_, ids_a, _, _, e) = run(
        "function f() {
  a();
  g(;
}
",
        "function f() {
  a();
  g(1;
}
",
    );
    let op = e.iter().find(|x| matches!(x, Edit::Opaque { .. })).unwrap_or_else(|| panic!("{e:?}"));
    let Edit::Opaque { text_hunks, .. } = op else { unreachable!() };
    assert_eq!(text_hunks.len(), 1);
    assert!(text_hunks[0].new_text.contains("g(1;"), "{text_hunks:?}");
    assert!(!e.iter().any(|x| matches!(x, Edit::Update { trivia_only: false, .. })), "{e:?} {ids_a:?}");
}

#[test]
fn change_matching_finds_cross_file_moves() {
    let a1 = tree("function keep() { x(); }
function mover(p) { const q = p + 1; return q; }
");
    let b1 = tree("function other() { y(); }
");
    let a2 = tree("function keep() { x(); }
");
    let b2 = tree("function other() { y(); }
function mover(p) { const q = p + 1; return q; }
");
    let cm = match_change(&[(Some(&a1), Some(&a2)), (Some(&b1), Some(&b2))]);
    // mover is anchor 2 in a1 and anchor 2 in b2.
    assert_eq!(cm.new_to_old[1][2].map(|x| (x.0, x.1)), Some((0, 2)));
    // Its statements follow it.
    assert_eq!(cm.new_to_old[1][3].map(|x| (x.0, x.1)), Some((0, 3)));
    let ids_a1: Vec<NodeId> = (0..a1.len() as u64).map(NodeId).collect();
    let ids_b1: Vec<NodeId> = (10..10 + b1.len() as u64).map(NodeId).collect();
    let mut k = 100;
    let ids = assign_change_ids(&[&ids_a1, &ids_b1], &cm, || {
        k += 1;
        NodeId(k)
    });
    assert_eq!(ids[1][2], ids_a1[2]);
    assert!(ids.iter().flatten().all(|i| i.0 < 100), "nothing new: {ids:?}");
}

#[test]
fn doc_comment_moves_with_function() {
    let (_, ids_a, tb, ids_b, e) = run(
        "/** F docs */\nfunction f() { a(); }\nfunction g() { b(); }\n",
        "function g() { b(); }\n\n/** F docs */\nfunction f() { a(); }\n",
    );
    assert_eq!(ids_b[2], ids_a[0]);
    assert_eq!(tb.anchors[2].name.as_deref(), Some("f"));
    assert!(e.iter().all(|x| matches!(x, Edit::Move { .. } | Edit::Update { trivia_only: true, .. })), "{e:?}");
}

#[test]
fn move_pass_never_reuses_an_old_anchor() {
    let other_new = tree("class Other { foo() { return 1111 + 2222; } }\n");
    let old_file = tree("class Old { foo() { return 1111 + 2222; } bar() { b(); } qux() { q(); } }\n");
    let new_file = tree("class New { foo() { return 1111 + 2222; } bar() { b(); } qux() { q(); } extra() {} }\n");
    let empty = tree("");
    for _ in 0..5 {
        let cm = match_change(&[(Some(&empty), Some(&other_new)), (Some(&old_file), None), (None, Some(&new_file))]);
        let mut seen = std::collections::HashSet::new();
        for (g, file) in cm.new_to_old.iter().enumerate() {
            for (n, x) in file.iter().enumerate() {
                if let Some((f, o, _)) = x {
                    assert!(seen.insert((*f, *o)), "old ({f},{o}) reused by new ({g},{n}): {cm:?}");
                }
            }
        }
    }
}

#[test]
fn change_matching_is_deterministic() {
    let q = tree("function foo() { return 1; }\n");
    let p = tree("function foo() { return 1; }\n");
    let first = format!("{:?}", match_change(&[(Some(&q), None), (Some(&p), Some(&p))]).new_to_old);
    for _ in 0..10 {
        let again = format!("{:?}", match_change(&[(Some(&q), None), (Some(&p), Some(&p))]).new_to_old);
        assert_eq!(first, again);
    }
    // The unchanged file keeps its own anchor.
    assert!(first.contains("Some((1, 0, Exact))"), "{first}");
}

#[test]
fn adding_a_child_does_not_update_parent() {
    let (_, _, _, _, e) = run("class K { a() {} }\n", "class K { a() {} b() {} }\n");
    assert!(matches!(e.as_slice(), [Edit::Insert { .. }]), "{e:?}");
    let (_, _, _, _, e) = run("function f() { a(); b(); }\n", "function f() { a(); }\n");
    assert!(matches!(e.as_slice(), [Edit::Delete { .. }]), "{e:?}");
}

#[test]
fn legacy_diff_sees_comments() {
    let a = parse("const a = 1;\n", Language::TypeScript).unwrap();
    let b = parse("const a = 1;\n// new comment\n", Language::TypeScript).unwrap();
    assert!(!nimt_diff::diff(&a, &b).edits.is_empty());
    assert!(!nimt_diff::diff(&b, &a).edits.is_empty());
}
