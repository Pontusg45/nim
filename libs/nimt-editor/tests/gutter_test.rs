use nimt_core::Language;
use nimt_editor::gutter::{gutter_marks, GutterMark, MarkKind};

const L: Language = Language::TypeScript;

fn m(line: usize, kind: MarkKind) -> GutterMark {
    GutterMark { line, kind }
}

#[test]
fn no_head_all_added() {
    let marks = gutter_marks(None, "a;\nb;\nc;", L);
    assert_eq!(marks, vec![m(0, MarkKind::Added), m(1, MarkKind::Added), m(2, MarkKind::Added)]);
}

#[test]
fn identical_no_marks() {
    let s = "function f() {\n  return 1;\n}\n";
    assert!(gutter_marks(Some(s), s, L).is_empty());
}

#[test]
fn added_function_marks_its_lines() {
    let head = "function f() {\n  return 1;\n}\n";
    let cur = "function f() {\n  return 1;\n}\nfunction g() {\n  return 1;\n}\n";
    let marks = gutter_marks(Some(head), cur, L);
    for l in 3..=5 {
        assert!(marks.contains(&m(l, MarkKind::Added)), "{marks:?}");
    }
    assert!(marks.iter().all(|k| k.line >= 3), "{marks:?}");
}

#[test]
fn modified_body_marks_only_inner() {
    let head = "function f() {\n  return 1;\n}\n";
    let cur = "function f() {\n  return 2;\n}\n";
    let marks = gutter_marks(Some(head), cur, L);
    assert_eq!(marks, vec![m(1, MarkKind::Modified)]);
    assert!(marks.iter().all(|k| k.line != 0));
}

#[test]
fn deleted_function_marks_one_line() {
    let head = "function f() {\n  return 1;\n}\nfunction g() {\n  return 1;\n}\n";
    let cur = "function f() {\n  return 1;\n}\n";
    let marks = gutter_marks(Some(head), cur, L);
    assert_eq!(marks.len(), 1, "{marks:?}");
    assert_eq!(marks[0].kind, MarkKind::Deleted);
}

#[test]
fn operator_change_marks_line() {
    let head = "function f(a, b) {\n  return a + b;\n}\n";
    let cur = "function f(a, b) {\n  return a - b;\n}\n";
    let marks = gutter_marks(Some(head), cur, L);
    assert!(marks.contains(&m(1, MarkKind::Modified)), "{marks:?}");
}

#[test]
fn added_comment_marks_line() {
    let marks = gutter_marks(Some("const a = 1;\n"), "const a = 1;\n// note\n", L);
    assert!(marks.contains(&m(1, MarkKind::Added)), "{marks:?}");
}
