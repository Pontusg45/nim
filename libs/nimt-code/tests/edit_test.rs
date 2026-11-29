use nimt_code::edit::*;
use nimt_code::tools::Root;
use std::fs;

const TS: &str = "/** Adds. */
export function add(a: number, b: number): number {
  return a + b;
}

export class Cart {
  items: number[] = [];

  total(): number {
    return add(1, 2);
  }
}
";

const RS: &str = "/// Doubles.
fn double(x: i32) -> i32 {
    x * 2
}

struct S;

impl S {
    fn run(&self) -> i32 {
        double(2)
    }
}
";

fn proj(files: &[(&str, &str)]) -> (tempfile::TempDir, Root) {
    let d = tempfile::tempdir().unwrap();
    for (n, t) in files {
        fs::write(d.path().join(n), t).unwrap();
    }
    let r = Root::exact(d.path()).unwrap();
    (d, r)
}

fn read(d: &tempfile::TempDir, n: &str) -> String {
    fs::read_to_string(d.path().join(n)).unwrap()
}

#[test]
fn replace_symbol_ts_and_rust() {
    let (d, r) = proj(&[("a.ts", TS), ("a.rs", RS)]);
    let res = replace_symbol(&r, "a.ts", "Cart.total", "total(): number {\n  return 42;\n}", false).unwrap();
    assert!(res.changed);
    let t = read(&d, "a.ts");
    assert!(t.contains("  total(): number {\n    return 42;\n  }\n}"), "{t}");
    assert_eq!((res.start_line, res.end_line), (Some(9), Some(11)));
    assert!(res.diff.contains("return 42"), "{}", res.diff);

    // Doc comment is part of the span: replacing without it drops it.
    replace_symbol(&r, "a.rs", "double", "/// Triples.\nfn double(x: i32) -> i32 {\n    x * 3\n}", false).unwrap();
    let t = read(&d, "a.rs");
    assert!(t.starts_with("/// Triples.\nfn double") && !t.contains("Doubles"), "{t}");
    replace_symbol(&r, "a.rs", "double", "fn double(x: i32) -> i32 { x }", false).unwrap();
    assert!(!read(&d, "a.rs").contains("Triples"));
}

#[test]
fn refuses_syntax_breaking_replace() {
    let (d, r) = proj(&[("a.ts", TS)]);
    let e = replace_symbol(&r, "a.ts", "add", "export function add(a {", false).unwrap_err();
    assert!(e.contains("refused"), "{e}");
    assert_eq!(read(&d, "a.ts"), TS);
}

#[test]
fn dry_run_leaves_file_unchanged() {
    let (d, r) = proj(&[("a.ts", TS)]);
    let res = delete_symbol(&r, "a.ts", "Cart.total", true).unwrap();
    assert!(!res.changed && res.dry_run);
    assert!(res.diff.contains("-  total()"), "{}", res.diff);
    assert_eq!(read(&d, "a.ts"), TS);
}

#[test]
fn insert_after_before_inside() {
    let (d, r) = proj(&[("a.ts", TS), ("a.rs", RS)]);
    insert(&r, "a.ts", "export function sub(a: number): number {\n  return -a;\n}", InsertAt::After("add".into()), false).unwrap();
    let t = read(&d, "a.ts");
    assert!(t.contains("}\n\nexport function sub(a: number): number {\n  return -a;\n}\n\nexport class Cart"), "{t}");

    insert(&r, "a.ts", "reset(): void {\n  this.items = [];\n}", InsertAt::Inside("Cart".into(), true), false).unwrap();
    let t = read(&d, "a.ts");
    assert!(t.contains("  }\n\n  reset(): void {\n    this.items = [];\n  }\n}\n"), "{t}");
    insert(&r, "a.ts", "id = 1;", InsertAt::Inside("Cart".into(), false), false).unwrap();
    assert!(read(&d, "a.ts").contains("export class Cart {\n  id = 1;\n\n  items"), "{}", read(&d, "a.ts"));

    let res = insert(&r, "a.rs", "/// Halves.\nfn half(x: i32) -> i32 {\n    x / 2\n}", InsertAt::Before("double".into()), false).unwrap();
    let t = read(&d, "a.rs");
    assert!(t.starts_with("/// Halves.\nfn half(x: i32) -> i32 {\n    x / 2\n}\n\n/// Doubles."), "{t}");
    assert_eq!(res.start_line, Some(1));
    insert(&r, "a.rs", "fn two(&self) -> i32 {\n    2\n}", InsertAt::After("S.run".into()), false).unwrap();
    assert!(read(&d, "a.rs").contains("    }\n\n    fn two(&self) -> i32 {\n        2\n    }\n}"), "{}", read(&d, "a.rs"));
    // Inside a function body (statement), no blank line.
    insert(&r, "a.rs", "let y = 1;", InsertAt::Inside("double".into(), false), false).unwrap();
    assert!(read(&d, "a.rs").contains("fn double(x: i32) -> i32 {\n    let y = 1;\n    x * 2\n}"), "{}", read(&d, "a.rs"));
}

#[test]
fn insert_into_empty_body() {
    let (d, r) = proj(&[("e.rs", "struct A;\n\nimpl A {}\n")]);
    insert(&r, "e.rs", "fn f(&self) {}", InsertAt::Inside("A#3".into(), true), false).unwrap();
    assert_eq!(read(&d, "e.rs"), "struct A;\n\nimpl A {\n    fn f(&self) {}\n}\n");
    insert(&r, "e.rs", "fn g(&self) {}", InsertAt::Inside("A#3".into(), true), false).unwrap();
    assert!(read(&d, "e.rs").contains("fn f(&self) {}\n    fn g(&self) {}\n}"), "{}", read(&d, "e.rs"));
}

#[test]
fn delete_symbol_whole_lines() {
    let (d, r) = proj(&[("a.ts", TS), ("a.rs", RS)]);
    delete_symbol(&r, "a.ts", "add", false).unwrap();
    assert!(read(&d, "a.ts").starts_with("export class Cart"), "{}", read(&d, "a.ts"));
    delete_symbol(&r, "a.rs", "double", false).unwrap();
    assert!(read(&d, "a.rs").starts_with("struct S;"), "{}", read(&d, "a.rs"));
}

#[test]
fn rename_is_scope_aware_and_reports_other_files() {
    let (d, r) = proj(&[
        ("a.ts", "export function add(a: number): number {\n  const add = 1;\n  return a + add;\n}\nexport const x = add(2);\n"),
        ("b.ts", "import { add } from './a';\nadd(1);\n"),
    ]);
    let res = rename(&r, "a.ts", "add", "plus", false).unwrap();
    let t = read(&d, "a.ts");
    assert!(t.contains("function plus(") && t.contains("const add = 1") && t.contains("a + add") && t.contains("= plus(2)"), "{t}");
    assert_eq!(res.textual_matches.len(), 2);
    assert!(res.textual_matches.iter().all(|m| m.path == "b.ts" && !m.exact));
    assert_eq!(read(&d, "b.ts"), "import { add } from './a';\nadd(1);\n");
    assert!(rename(&r, "a.ts", "plus", "1bad", false).is_err());
}

#[test]
fn move_within_file_and_across_files_keeps_docs() {
    let (d, r) = proj(&[("a.rs", RS), ("b.rs", "fn other() {}\n"), ("a.ts", TS), ("b.ts", "export const z = 1;\n")]);
    move_symbol(&r, "a.rs", "double", None, Some("S#6"), true, false).unwrap();
    let t = read(&d, "a.rs");
    assert!(t.starts_with("struct S;\n\n/// Doubles.\nfn double"), "{t}");
    // Across files: appended.
    let res = move_symbol(&r, "a.rs", "double", Some("b.rs"), None, true, false).unwrap();
    assert!(!read(&d, "a.rs").contains("double(x"));
    assert_eq!(read(&d, "b.rs"), "fn other() {}\n\n/// Doubles.\nfn double(x: i32) -> i32 {\n    x * 2\n}\n");
    assert_eq!(res.path, "b.rs");
    assert_eq!(res.files, ["a.rs", "b.rs"]);
    // A method cannot become a top-level statement: refused, nothing written.
    let before = read(&d, "a.ts");
    assert!(move_symbol(&r, "a.ts", "Cart.total", Some("b.ts"), Some("z"), true, false).unwrap_err().contains("refused"));
    assert_eq!(read(&d, "a.ts"), before);
    move_symbol(&r, "a.ts", "add", Some("b.ts"), Some("z"), true, false).unwrap();
    let b = read(&d, "b.ts");
    assert!(b.contains("export const z = 1;\n\n/** Adds. */\nexport function add(a: number, b: number): number {\n  return a + b;\n}\n"), "{b}");
    // New destination file.
    move_symbol(&r, "a.ts", "Cart", Some("new.ts"), None, true, false).unwrap();
    // `add` now lives in b.ts: the moved class gets the import it needs.
    assert!(read(&d, "new.ts").starts_with("import { add } from \"./b\";\n\nexport class Cart {"), "{}", read(&d, "new.ts"));
}

#[test]
fn move_records_intent_in_nimt_repo() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.rs"), RS).unwrap();
    fs::write(d.path().join("b.rs"), "fn other() {}\n").unwrap();
    let repo = nimt_store::Repo::init(d.path()).unwrap();
    repo.commit("init", "t").unwrap();
    let r = Root::detect(Some(d.path())).unwrap();
    let res = move_symbol(&r, "a.rs", "double", Some("b.rs"), None, true, true).unwrap();
    assert_eq!(res.intent_recorded, None, "dry run records nothing");
    assert!(repo.intents().unwrap().is_empty());
    let res = move_symbol(&r, "a.rs", "double", Some("b.rs"), None, true, false).unwrap();
    assert_eq!(res.intent_recorded, Some(true));
    let intents = repo.intents().unwrap();
    assert_eq!(intents.len(), 1);
    assert_eq!(intents[0].path, "b.rs");
    assert_eq!(res.diff_kind, "structural", "{}", res.diff);
    assert!(res.diff.contains("double"), "{}", res.diff);
    // Not in a repo: no intent field.
    let (_d2, r2) = proj(&[("a.rs", RS), ("b.rs", "")]);
    assert_eq!(move_symbol(&r2, "a.rs", "double", Some("b.rs"), None, true, false).unwrap().intent_recorded, None);
}

#[test]
fn extract_function_by_lines() {
    let src = "function f(a: number) {\n  const x = a + 1;\n  console.log(x);\n  return a;\n}\n";
    let (d, r) = proj(&[("e.ts", src)]);
    let res = extract_function(&r, "e.ts", 2, 3, "bump", false).unwrap();
    let t = read(&d, "e.ts");
    assert!(t.contains("function bump(") && t.contains("bump(a)"), "{t}");
    assert!(res.start_line.is_some());
    assert!(extract_function(&r, "e.ts", 1, 2, "z", true).is_err());
}

#[test]
fn atomic_write_keeps_permissions() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let (d, r) = proj(&[("a.ts", TS)]);
        fs::set_permissions(d.path().join("a.ts"), fs::Permissions::from_mode(0o751)).unwrap();
        delete_symbol(&r, "a.ts", "add", false).unwrap();
        assert_eq!(fs::metadata(d.path().join("a.ts")).unwrap().permissions().mode() & 0o777, 0o751);
        let leftovers: Vec<_> = fs::read_dir(d.path()).unwrap().filter_map(|e| e.ok()).collect();
        assert_eq!(leftovers.len(), 1);
    }
}

#[test]
fn rename_accepts_line_selector() {
    let src = "struct W;\n\nimpl W {\n    fn go(&self) {}\n}\n";
    let (d, r) = proj(&[("w.rs", src)]);
    let res = rename(&r, "w.rs", "W#1", "V", false).unwrap();
    assert!(res.changed);
    assert!(read(&d, "w.rs").starts_with("struct V;"), "{}", read(&d, "w.rs"));
}

#[test]
fn refuses_new_error_even_when_count_is_unchanged() {
    let src = "fn a() {}\nfn b( {\n}\nfn c() {}\n";
    let (d, r) = proj(&[("e.rs", src)]);
    // `b` is already broken; swapping `a` for a differently broken fn keeps the count but adds an error.
    let before = read(&d, "e.rs");
    let e = replace_symbol(&r, "e.rs", "c", "fn c( {", false).unwrap_err();
    assert!(e.contains("refused"), "{e}");
    assert_eq!(read(&d, "e.rs"), before);
    // A clean edit next to the pre-existing error is still allowed.
    replace_symbol(&r, "e.rs", "a", "fn a() -> i32 { 1 }", false).unwrap();
}

#[test]
fn crlf_files_keep_crlf() {
    let src = "fn a() {\r\n    1;\r\n}\r\n\r\nfn b() {\r\n    2;\r\n}\r\n";
    let (d, r) = proj(&[("c.rs", src), ("dst.rs", "fn z() {}\r\n")]);
    replace_symbol(&r, "c.rs", "a", "fn a() {\n    9;\n}", false).unwrap();
    insert(&r, "c.rs", "fn m() {\n    3;\n}", InsertAt::After("b".into()), false).unwrap();
    move_symbol(&r, "c.rs", "m", Some("dst.rs"), None, true, false).unwrap();
    for f in ["c.rs", "dst.rs"] {
        let t = read(&d, f);
        assert_eq!(t.matches('\n').count(), t.matches("\r\n").count(), "{f}: {t:?}");
    }
    assert!(read(&d, "dst.rs").contains("fn m()"));
    // LF files stay LF.
    let (d, r) = proj(&[("l.rs", "fn a() {}\n")]);
    replace_symbol(&r, "l.rs", "a", "fn a() {\n    1;\n}", false).unwrap();
    assert!(!read(&d, "l.rs").contains('\r'));
}

#[test]
fn unknown_name_suggests_close_names() {
    let (_d, r) = proj(&[("a.ts", TS)]);
    let e = replace_symbol(&r, "a.ts", "tota", "x", true).unwrap_err();
    assert!(e.contains("no declaration named tota; did you mean") && e.contains("Cart.total"), "{e}");
    let e = delete_symbol(&r, "a.ts", "zzzzqq", true).unwrap_err();
    assert_eq!(e, "a.ts: no declaration named zzzzqq");
}

#[test]
fn diff_covers_only_this_edit_in_nimt_repo() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.rs"), RS).unwrap();
    let repo = nimt_store::Repo::init(d.path()).unwrap();
    repo.commit("init", "t").unwrap();
    let r = Root::detect(Some(d.path())).unwrap();
    let first = replace_symbol(&r, "a.rs", "double", "fn double(x: i32) -> i32 {\n    x * 3\n}", false).unwrap();
    assert_eq!(first.diff_kind, "structural", "{}", first.diff);
    let second = replace_symbol(&r, "a.rs", "S.run", "fn run(&self) -> i32 {\n    double(5)\n}", false).unwrap();
    assert_eq!(second.diff_kind, "structural", "{}", second.diff);
    assert!(second.diff.contains("\"2\" → \"5\""), "{}", second.diff);
    assert_eq!(second.diff.lines().count(), 2, "earlier edit leaked: {}", second.diff);
}

const CART: &str = "export function checkout(items: number[]): number {
  const base = items.length;
  const total = base * 2;
  if (total > 10) {
    return total - 1;
  }
  return total;
}
";

#[test]
fn edit_in_symbol_replaces_and_reports_ambiguity() {
    let (d, r) = proj(&[("a.ts", CART), ("a.rs", RS), ("c.ts", "export function a() {\n  return 1;\n}\n\nexport function b() {\n  return 1;\n}\n")]);
    let res = edit_in_symbol(&r, "a.ts", "checkout", "base * 2", "base * 3", None, false).unwrap();
    assert!(res.changed && res.diff.contains("base * 3"), "{}", res.diff);
    assert!(read(&d, "a.ts").contains("const total = base * 3;"));
    // Ambiguous: reports count and lines; nothing changed.
    let e = edit_in_symbol(&r, "a.ts", "checkout", "total", "t", None, false).unwrap_err();
    assert!(e.contains("ambiguous") && e.contains("4 matches") && e.contains("line 3") && e.contains("line 7"), "{e}");
    edit_in_symbol(&r, "a.ts", "checkout", "return total", "return base", Some(2), false).unwrap();
    assert!(read(&d, "a.ts").contains("return total - 1;") && read(&d, "a.ts").contains("  return base;"), "{}", read(&d, "a.ts"));
    // Missing / out-of-range occurrence.
    assert!(edit_in_symbol(&r, "a.ts", "checkout", "nope", "x", None, false).unwrap_err().contains("not found"));
    assert!(edit_in_symbol(&r, "a.ts", "checkout", "return", "x", Some(9), false).unwrap_err().contains("occurrence 9"));
    // Scoped to the declaration: `return 1` exists in both a and b, only b changes.
    edit_in_symbol(&r, "c.ts", "b", "return 1", "return 2", None, false).unwrap();
    assert_eq!(read(&d, "c.ts"), "export function a() {\n  return 1;\n}\n\nexport function b() {\n  return 2;\n}\n");
    // Rust, and the syntax refusal leaves the file alone.
    edit_in_symbol(&r, "a.rs", "double", "x * 2", "x * 4", None, false).unwrap();
    let before = read(&d, "a.rs");
    let e = edit_in_symbol(&r, "a.rs", "double", "x * 4", "x * (", None, false).unwrap_err();
    assert!(e.contains("refused"), "{e}");
    assert_eq!(read(&d, "a.rs"), before);
}

#[test]
fn edit_in_symbol_keeps_crlf() {
    let (d, r) = proj(&[("a.rs", "fn a() {\r\n    1;\r\n}\r\n")]);
    edit_in_symbol(&r, "a.rs", "a", "1;\n}", "2;\n}", None, false).unwrap();
    assert_eq!(read(&d, "a.rs"), "fn a() {\r\n    2;\r\n}\r\n");
}

#[test]
fn insert_after_statement_by_line_and_text_ts() {
    let (d, r) = proj(&[("a.ts", CART)]);
    insert(&r, "a.ts", "log(total);", InsertAt::After("checkout:3".into()), false).unwrap();
    assert!(read(&d, "a.ts").contains("  const total = base * 2;\n  log(total);\n  if (total > 10) {"), "{}", read(&d, "a.ts"));
    insert(&r, "a.ts", "audit();", InsertAt::BeforeText("checkout".into(), "const base".into()), false).unwrap();
    assert!(read(&d, "a.ts").contains("{\n  audit();\n  const base"), "{}", read(&d, "a.ts"));
    // A line inside a nested block anchors on the inner statement.
    insert(&r, "a.ts", "log(1);", InsertAt::Before("checkout:7".into()), false).unwrap();
    assert!(read(&d, "a.ts").contains("    log(1);\n    return total - 1;"), "{}", read(&d, "a.ts"));
    // Errors: line outside the declaration, text missing, plain names unchanged.
    assert!(insert(&r, "a.ts", "x;", InsertAt::After("checkout:99".into()), false).is_err());
    assert!(insert(&r, "a.ts", "x;", InsertAt::AfterText("checkout".into(), "zzz".into()), false).unwrap_err().contains("contains"));
    insert(&r, "a.ts", "export const k = 1;", InsertAt::After("checkout".into()), false).unwrap();
    assert!(read(&d, "a.ts").ends_with("}\n\nexport const k = 1;\n"), "{}", read(&d, "a.ts"));
}

#[test]
fn insert_after_statement_rust() {
    let src = "fn calc(x: i32) -> i32 {\n    let a = x + 1;\n    let b = a * 2;\n    b\n}\n";
    let (d, r) = proj(&[("a.rs", src)]);
    insert(&r, "a.rs", "let c = b + 1;", InsertAt::After("calc:3".into()), false).unwrap();
    assert!(read(&d, "a.rs").contains("    let b = a * 2;\n    let c = b + 1;\n    b\n"), "{}", read(&d, "a.rs"));
    insert(&r, "a.rs", "dbg!(a);", InsertAt::AfterText("calc".into(), "x + 1".into()), false).unwrap();
    assert!(read(&d, "a.rs").contains("    let a = x + 1;\n    dbg!(a);\n"), "{}", read(&d, "a.rs"));
}

fn ops(v: serde_json::Value) -> Vec<Op> {
    serde_json::from_value(v).unwrap()
}

#[test]
fn apply_edits_multi_file_success_with_evolving_names() {
    let (d, r) = proj(&[("a.ts", CART), ("b.rs", RS)]);
    let res = apply_edits(
        &r,
        &ops(serde_json::json!([
            {"op": "rename", "path": "a.ts", "name": "checkout", "new_name": "pay"},
            {"op": "edit_in_symbol", "path": "a.ts", "name": "pay", "old": "base * 2", "new": "base * 5"},
            {"op": "insert", "path": "a.ts", "text": "log(total);", "after": "pay:3"},
            {"op": "replace_symbol", "path": "b.rs", "name": "double", "new_text": "fn double(x: i32) -> i32 {\n    x * 3\n}"},
            {"op": "delete_symbol", "path": "b.rs", "name": "S.run"}
        ])),
        false,
    )
    .unwrap();
    assert!(res.changed && res.files.len() == 2, "{res:?}");
    assert!(res.diff.contains("a/a.ts") || res.diff.contains("a.ts"), "{}", res.diff);
    let a = read(&d, "a.ts");
    assert!(a.contains("function pay(") && a.contains("base * 5;\n  log(total);"), "{a}");
    let b = read(&d, "b.rs");
    assert!(b.contains("x * 3") && !b.contains("fn run"), "{b}");
    // dry run writes nothing.
    let before = read(&d, "a.ts");
    let res = apply_edits(&r, &ops(serde_json::json!([{"op": "rename", "path": "a.ts", "name": "pay", "new_name": "cash"}])), true).unwrap();
    assert!(!res.changed && read(&d, "a.ts") == before);
}

#[test]
fn apply_edits_rolls_back_when_last_op_breaks_syntax() {
    let (d, r) = proj(&[("a.ts", CART), ("b.rs", RS)]);
    let e = apply_edits(
        &r,
        &ops(serde_json::json!([
            {"op": "edit_in_symbol", "path": "a.ts", "name": "checkout", "old": "base * 2", "new": "base * 7"},
            {"op": "replace_symbol", "path": "b.rs", "name": "double", "new_text": "fn double(x: i32) -> i32 { x }"},
            {"op": "edit_in_symbol", "path": "b.rs", "name": "double", "old": "{ x }", "new": "{ x +"}
        ])),
        false,
    )
    .unwrap_err();
    assert!(e.contains("b.rs") && e.contains("#2") && e.contains("#3") && e.contains("nothing was written"), "{e}");
    assert_eq!(read(&d, "a.ts"), CART);
    assert_eq!(read(&d, "b.rs"), RS);
    // A failing op names itself and also writes nothing.
    let e = apply_edits(
        &r,
        &ops(serde_json::json!([
            {"op": "edit_in_symbol", "path": "a.ts", "name": "checkout", "old": "base * 2", "new": "base * 7"},
            {"op": "edit_in_symbol", "path": "a.ts", "name": "checkout", "old": "base * 2", "new": "x"}
        ])),
        false,
    )
    .unwrap_err();
    assert!(e.contains("op 2 (edit_in_symbol)") && e.contains("not found"), "{e}");
    assert_eq!(read(&d, "a.ts"), CART);
    assert!(apply_edits(&r, &[], false).is_err());
    assert!(serde_json::from_value::<Vec<Op>>(serde_json::json!([{"op": "bogus"}])).is_err());
}

#[test]
fn apply_edits_move_symbol_across_files() {
    let (d, r) = proj(&[("a.rs", RS), ("b.rs", "fn other() {}\n")]);
    apply_edits(&r, &ops(serde_json::json!([{"op": "move_symbol", "path": "a.rs", "name": "double", "to_path": "b.rs"}])), false).unwrap();
    assert!(read(&d, "b.rs").contains("/// Doubles.\nfn double") && !read(&d, "a.rs").contains("fn double"));
}

#[test]
fn line_anchor_on_blank_or_comment_line_stays_at_depth() {
    let src = "export function f() {\n  const a = 1;\n\n  // note\n  const b = 2;\n  if (a) {\n    log(a);\n\n  }\n}\n";
    let (d, r) = proj(&[("a.ts", src)]);
    // Blank line 3: the next statement at the same depth (`const b`), not a parent.
    let res = insert(&r, "a.ts", "x();", InsertAt::Before("f:3".into()), true).unwrap();
    assert!(res.note.as_deref().is_some_and(|n| n.contains("blank") && n.contains("next")), "{:?}", res.note);
    insert(&r, "a.ts", "x();", InsertAt::Before("f:3".into()), false).unwrap();
    assert!(read(&d, "a.ts").contains("  x();\n  // note\n  const b") || read(&d, "a.ts").contains("  x();\n  const b"), "{}", read(&d, "a.ts"));
    // Blank line inside the nested block with nothing after it: previous statement there.
    let (d2, r2) = proj(&[("a.ts", src)]);
    let res = insert(&r2, "a.ts", "y();", InsertAt::After("f:8".into()), false).unwrap();
    assert!(res.note.as_deref().is_some_and(|n| n.contains("previous")), "{:?}", res.note);
    assert!(read(&d2, "a.ts").contains("    log(a);\n    y();"), "{}", read(&d2, "a.ts"));
}

#[test]
fn statement_anchors_and_inside_work_for_arrow_and_function_expressions() {
    let src = "export const f = (x: number) => {\n  const a = x;\n  return a;\n};\nconst g = function () {\n  return 1;\n};\nconst h = (x: number) => x + 1;\n";
    let (d, r) = proj(&[("a.ts", src)]);
    insert(&r, "a.ts", "log(a);", InsertAt::After("f:2".into()), false).unwrap();
    insert(&r, "a.ts", "log(0);", InsertAt::Inside("g".into(), false), false).unwrap();
    let t = read(&d, "a.ts");
    assert!(t.contains("const a = x;\n  log(a);\n  return a;") && t.contains("function () {\n  log(0);\n  return 1;"), "{t}");
    let e = insert(&r, "a.ts", "z();", InsertAt::Inside("h".into(), true), false).unwrap_err();
    assert!(e.contains("expression-bodied"), "{e}");
}

#[test]
fn cross_file_move_diff_shows_a_move_and_falls_back_per_file() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.rs"), RS).unwrap();
    fs::write(d.path().join("b.rs"), "fn other() {}\n").unwrap();
    let repo = nimt_store::Repo::init(d.path()).unwrap();
    repo.commit("init", "t").unwrap();
    let r = Root::detect(Some(d.path())).unwrap();
    // Move into an existing file: a structural move edit, not delete + insert.
    let res = move_symbol(&r, "a.rs", "double", Some("b.rs"), None, true, true).unwrap();
    assert_eq!(res.diff_kind, "structural", "{}", res.diff);
    assert!(res.diff.contains("> ") && res.diff.contains("in b.rs"), "{}", res.diff);
    // Move into a new file: the new file keeps its line diff, the move is still reported.
    let res = move_symbol(&r, "a.rs", "double", Some("fresh.rs"), None, true, true).unwrap();
    assert!(res.diff.contains("> ") && res.diff.contains("+fn double"), "{}", res.diff);
    assert!(res.diff_kind == "structural" || res.diff_kind == "mixed", "{}", res.diff_kind);
}
