use nimt_core::anchor::{anchor_tree, AnchorTree};
use nimt_core::parser::parse;
use nimt_core::Language;
use nimt_diff::anchor::{assign_ids, match_trees, NodeId};
use nimt_diff::merge::{merge_change, ConflictKind, MergeInput, MergeSide, MergeResult};

fn tree(src: &str) -> AnchorTree {
    anchor_tree(&parse(src, Language::TypeScript).unwrap())
}

struct Side {
    tree: AnchorTree,
    ids: Vec<NodeId>,
}

/// Base gets ids 1.., each side carries them; new anchors get 1000+/2000+.
fn sides(base: &str, ours: &str, theirs: &str) -> (Side, Side, Side) {
    let bt = tree(base);
    let bi: Vec<NodeId> = (1..=bt.len() as u64).map(NodeId).collect();
    let carry = |src: &str, start: u64| {
        let t = tree(src);
        let mut n = start;
        let ids = assign_ids(&bi, &match_trees(&bt, &t), || {
            n += 1;
            NodeId(n)
        });
        Side { tree: t, ids }
    };
    let o = carry(ours, 1000);
    let t = carry(theirs, 2000);
    (Side { tree: bt, ids: bi }, o, t)
}

fn merge3(base: &str, ours: &str, theirs: &str) -> MergeResult {
    let (b, o, t) = sides(base, ours, theirs);
    fn s(x: &Side) -> Option<MergeSide<'_>> {
        Some(MergeSide { tree: &x.tree, ids: &x.ids })
    }
    merge_change(&[MergeInput { path: "a.ts", base: s(&b), ours: s(&o), theirs: s(&t) }])
}

fn clean(base: &str, ours: &str, theirs: &str) -> String {
    let r = merge3(base, ours, theirs);
    assert!(r.conflicts.is_empty(), "conflicts: {:?}", r.conflicts);
    r.files[0].1.as_ref().unwrap().text.clone()
}

const BASE: &str = "function f() {\n  return 1;\n}\n\nfunction g() {\n  return 2;\n}\n";

#[test]
fn edits_in_different_functions() {
    let ours = BASE.replace("return 1", "return 10");
    let theirs = BASE.replace("return 2", "return 20");
    assert_eq!(clean(BASE, &ours, &theirs), BASE.replace("return 1", "return 10").replace("return 2", "return 20"));
}

#[test]
fn edits_in_same_statement_different_tokens() {
    let base = "let x = a + b;\n";
    assert_eq!(clean(base, "let x = c + b;\n", "let x = a + d;\n"), "let x = c + d;\n");
}

#[test]
fn same_token_conflicts() {
    let r = merge3("let x = 1;\n", "let x = 2;\n", "let x = 3;\n");
    assert_eq!(r.conflicts.len(), 1);
    assert_eq!(r.conflicts[0].kind, ConflictKind::Content);
    assert!(r.conflicts[0].id.is_some());
}

#[test]
fn inserts_at_same_point_keep_both() {
    let ours = format!("{BASE}\nfunction h() {{}}\n");
    let theirs = format!("{BASE}\nfunction k() {{}}\n");
    let out = clean(BASE, &ours, &theirs);
    assert_eq!(out, format!("{BASE}\nfunction h() {{}}\n\nfunction k() {{}}\n"));
}

#[test]
fn statement_inserts_in_same_body() {
    let base = "function f() {\n  a();\n  b();\n}\n";
    let ours = "function f() {\n  a();\n  x();\n  b();\n}\n";
    let theirs = "function f() {\n  a();\n  b();\n  y();\n}\n";
    assert_eq!(clean(base, ours, theirs), "function f() {\n  a();\n  x();\n  b();\n  y();\n}\n");
}

#[test]
fn reformat_and_code_change() {
    let base = "let x = a + b;\n";
    // ours reformats, theirs changes a token
    assert_eq!(clean(base, "let x = a +  b;\n", "let x = a + c;\n"), "let x = a +  c;\n");
}

#[test]
fn delete_vs_modify_conflicts() {
    let ours = BASE.replace("function g() {\n  return 2;\n}\n", "").trim_end().to_string() + "\n";
    let theirs = BASE.replace("return 2", "return 20");
    let r = merge3(BASE, &ours, &theirs);
    assert!(r.conflicts.iter().any(|c| c.kind == ConflictKind::DeleteModify), "{:?}", r.conflicts);
}

#[test]
fn delete_vs_unchanged_deletes() {
    let ours = "function f() {\n  return 1;\n}\n";
    let theirs = BASE.replace("return 1", "return 10");
    assert_eq!(clean(BASE, ours, &theirs), "function f() {\n  return 10;\n}\n");
}

#[test]
fn ids_follow_document_order() {
    let ours = BASE.replace("return 1", "return 10");
    let theirs = format!("{BASE}\nfunction h() {{}}\n");
    let r = merge3(BASE, &ours, &theirs);
    let m = r.files[0].1.as_ref().unwrap();
    assert_eq!(m.ids.len(), tree(&m.text).len());
    assert_eq!(m.ids[..4], [NodeId(1), NodeId(2), NodeId(3), NodeId(4)]);
    assert!(m.ids[4].0 > 2000);
    assert_eq!(m.kinds[4], "function_declaration");
}

#[test]
fn cross_file_move_and_edit() {
    // theirs moves g into b.ts; ours edits g in a.ts.
    let base_a = tree(BASE);
    let base_ids: Vec<NodeId> = (1..=base_a.len() as u64).map(NodeId).collect();
    let ours_src = BASE.replace("return 2", "return 20");
    let ours_a = tree(&ours_src);
    let ours_ids = base_ids.clone();
    let theirs_a = tree("function f() {\n  return 1;\n}\n");
    let theirs_a_ids = vec![NodeId(1), NodeId(2)];
    let theirs_b = tree("function g() {\n  return 2;\n}\n");
    let theirs_b_ids = vec![NodeId(3), NodeId(4)];
    let s = |t: &'static AnchorTree, i: &'static [NodeId]| Some(MergeSide { tree: t, ids: i });
    let leak = |t: AnchorTree| -> &'static AnchorTree { Box::leak(Box::new(t)) };
    let li = |v: Vec<NodeId>| -> &'static [NodeId] { Box::leak(v.into_boxed_slice()) };
    let (ba, bi) = (leak(base_a), li(base_ids));
    let r = merge_change(&[
        MergeInput { path: "a.ts", base: s(ba, bi), ours: s(leak(ours_a), li(ours_ids)), theirs: s(leak(theirs_a), li(theirs_a_ids)) },
        MergeInput { path: "b.ts", base: None, ours: None, theirs: s(leak(theirs_b), li(theirs_b_ids)) },
    ]);
    assert!(r.conflicts.is_empty(), "{:?}", r.conflicts);
    assert_eq!(r.files[0].1.as_ref().unwrap().text, "function f() {\n  return 1;\n}\n");
    assert_eq!(r.files[1].1.as_ref().unwrap().text, "function g() {\n  return 20;\n}\n");
}
