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

fn view(r: &MergeResult) -> &nimt_diff::merge::MergedText {
    r.files[0].1.as_ref().unwrap()
}

#[test]
fn content_conflict_region_holds_ours_and_sides() {
    let ours = BASE.replace("1;", "10;");
    let theirs = BASE.replace("1;", "11;").replace("2;", "20;");
    let r = merge3(BASE, &ours, &theirs);
    let v = view(&r);
    // g merged cleanly, f's statement shows ours in the view.
    assert_eq!(v.text, BASE.replace("1;", "10;").replace("2;", "20;"));
    assert_eq!(v.regions.len(), 1, "{:?}", v.regions);
    let reg = &v.regions[0];
    assert_eq!(&v.text[reg.start as usize..reg.end as usize], "\n  return 10;");
    assert_eq!(reg.ours.as_deref(), Some("\n  return 10;"));
    assert_eq!(reg.base.as_deref(), Some("\n  return 1;"));
    assert_eq!(reg.theirs.as_deref(), Some("\n  return 11;"));
    assert_eq!(v.ids.len(), tree(&v.text).len());
}

#[test]
fn delete_modify_regions() {
    let without_g = "function f() {\n  return 1;\n}\n";
    let modified_g = BASE.replace("2;", "20;");
    // ours deleted g, theirs modified it: view lacks g, region is empty.
    let r = merge3(BASE, without_g, &modified_g);
    let v = view(&r);
    assert_eq!(v.text, without_g);
    let reg = v.regions.iter().find(|x| x.ours.is_none()).unwrap_or_else(|| panic!("{:?} {:?}", v, r.conflicts));
    assert_eq!(reg.start, reg.end);
    assert!(reg.theirs.as_deref().unwrap().contains("return 20;"));
    assert_eq!(r.conflicts.iter().filter(|c| c.kind == ConflictKind::DeleteModify).count(), 1, "{:?}", r.conflicts);
    // ours modified g, theirs deleted it: view keeps ours' g.
    let r = merge3(BASE, &modified_g, without_g);
    let v = view(&r);
    assert_eq!(v.text, modified_g);
    let reg = &v.regions[0];
    assert!(reg.theirs.is_none() && reg.ours.as_deref().unwrap().contains("return 20;"));
}

#[test]
fn file_deleted_vs_modified_is_whole_file() {
    let (b, _o, t) = sides(BASE, BASE, &BASE.replace("2;", "20;"));
    fn s(x: &Side) -> Option<MergeSide<'_>> {
        Some(MergeSide { tree: &x.tree, ids: &x.ids })
    }
    let r = merge_change(&[MergeInput { path: "a.ts", base: s(&b), ours: None, theirs: s(&t) }]);
    let v = view(&r);
    assert_eq!(v.text, "");
    assert_eq!(v.regions.len(), 1);
    assert_eq!(v.regions[0].id, None);
    assert_eq!(v.regions[0].ours, None);
    assert!(v.regions[0].theirs.as_deref().unwrap().contains("return 20;"));
}

#[test]
fn line_merge_clean_and_conflict() {
    use nimt_diff::merge::merge_lines;
    let base = "a\nb\nc\nd\n";
    let m = merge_lines(base, "A\nb\nc\nd\n", "a\nb\nc\nD\n");
    assert_eq!(m.text, "A\nb\nc\nD\n");
    assert!(m.regions.is_empty());
    let m = merge_lines(base, "a\nX\nc\nd\n", "a\nY\nc\nd\n");
    assert_eq!(m.text, "a\nX\nc\nd\n");
    assert_eq!(m.regions.len(), 1);
    let r = &m.regions[0];
    assert_eq!(&m.text[r.start as usize..r.end as usize], "X\n");
    assert_eq!((r.base.as_deref(), r.theirs.as_deref()), (Some("b\n"), Some("Y\n")));
}

#[test]
fn move_into_block_and_edit() {
    // theirs moves b() into the if block; ours edits b().
    let base = "function f() {\n  if (x) {\n    a();\n  }\n  b(1);\n}\n";
    let ours = "function f() {\n  if (x) {\n    a();\n  }\n  b(2);\n}\n";
    let theirs = "function f() {\n  if (x) {\n    a();\n    b(1);\n  }\n}\n";
    assert_eq!(clean(base, ours, theirs), "function f() {\n  if (x) {\n    a();\n    b(2);\n  }\n}\n");
}

#[test]
fn move_vs_delete_conflicts() {
    let base = "function f() {\n  if (x) {\n    a();\n  }\n  b(1);\n}\n";
    let ours = "function f() {\n  if (x) {\n    a();\n  }\n}\n";
    let theirs = "function f() {\n  if (x) {\n    a();\n    b(1);\n  }\n}\n";
    let r = merge3(base, ours, theirs);
    assert!(r.conflicts.iter().any(|c| c.kind == ConflictKind::DeleteModify), "{:?}", r.conflicts);
}
