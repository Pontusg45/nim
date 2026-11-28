use nimt_core::Language;
use nimt_editor::commands::{delete_anchor, move_anchor, CommandEdit, Direction};
use nimt_store::Locate;

fn apply(text: &str, e: &CommandEdit) -> String {
    let mut s = text.to_string();
    s.replace_range(e.range.clone(), &e.text);
    s
}

const SRC: &str = "function f() {\n  a();\n  b(1);\n  c();\n}\n";

#[test]
fn move_statement_up_and_down() {
    let at = SRC.find("b(1)").unwrap() + 2;
    let up = move_anchor(SRC, Language::TypeScript, at, Direction::Up).unwrap();
    let out = apply(SRC, &up);
    assert_eq!(out, "function f() {\n  b(1);\n  a();\n  c();\n}\n");
    assert_eq!(&out[up.cursor..up.cursor + 2], "1)");
    let (off, kind, locate) = up.intent.unwrap();
    assert_eq!(off, SRC.find("b(1)").unwrap());
    assert_eq!(kind, "expression_statement");
    assert!(matches!(locate, Locate::Shape(_)));

    let down = move_anchor(SRC, Language::TypeScript, at, Direction::Down).unwrap();
    let out = apply(SRC, &down);
    assert_eq!(out, "function f() {\n  a();\n  c();\n  b(1);\n}\n");
    assert_eq!(&out[down.cursor..down.cursor + 2], "1)");
}

#[test]
fn move_at_the_edge_does_nothing() {
    let at = SRC.find("a()").unwrap();
    assert!(move_anchor(SRC, Language::TypeScript, at, Direction::Up).is_none());
}

#[test]
fn move_declaration_keeps_doc_comment() {
    let src = "// one\nfunction one() {}\n\n// two\nfunction two() {}\n";
    let e = move_anchor(src, Language::TypeScript, src.find("two()").unwrap(), Direction::Up).unwrap();
    assert_eq!(apply(src, &e), "// two\nfunction two() {}\n\n// one\nfunction one() {}\n");
}

#[test]
fn rust_items_move() {
    let src = "fn a() {}\n\n#[test]\nfn b() {}\n";
    let e = move_anchor(src, Language::Rust, src.find("fn b").unwrap(), Direction::Up).unwrap();
    assert_eq!(apply(src, &e), "#[test]\nfn b() {}\n\nfn a() {}\n");
}

#[test]
fn delete_removes_whole_lines() {
    let at = SRC.find("b(1)").unwrap();
    let e = delete_anchor(SRC, Language::TypeScript, at).unwrap();
    assert_eq!(apply(SRC, &e), "function f() {\n  a();\n  c();\n}\n");
    let inline = "let o = { a: 1, b: 2 };\n";
    let e = delete_anchor(inline, Language::TypeScript, inline.find("b:").unwrap()).unwrap();
    assert_eq!(apply(inline, &e), "let o = { a: 1,  };\n");
}
