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

#[test]
fn rename_all_identifiers_and_target() {
    use nimt_editor::commands::{identifier_at, rename_all, rename_target};
    let src = "export function total(xs) {\n  return xs.reduce(add, 0);\n}\nconst t = total([1]);\nconst s = \"total\";\n";
    let at = src.find("total(xs)").unwrap() + 2;
    let r = identifier_at(src, Language::TypeScript, at).unwrap();
    assert_eq!(&src[r], "total");
    let (off, kind) = rename_target(src, Language::TypeScript, at).unwrap();
    assert_eq!(kind, "function_declaration");
    assert_eq!(off, src.find("function").unwrap());
    let e = rename_all(src, Language::TypeScript, "total", "sum", src.len()).unwrap();
    let out = apply(src, &e);
    assert_eq!(out, src.replace("total(", "sum(").replace("function total", "function sum"));
    assert!(out.contains("\"total\""), "strings untouched");
    // From a use site, the target is still the declaration.
    let use_at = src.find("total([1])").unwrap();
    assert_eq!(rename_target(src, Language::TypeScript, use_at).unwrap().0, off);
}

#[test]
fn rename_rust_fn() {
    use nimt_editor::commands::{rename_all, rename_target};
    let src = "fn add(a: u32) -> u32 { a }\nfn main() { add(1); }\n";
    let (off, kind) = rename_target(src, Language::Rust, 4).unwrap();
    assert_eq!((off, kind.as_str()), (0, "function_item"));
    let e = rename_all(src, Language::Rust, "add", "plus", 0).unwrap();
    assert_eq!(apply(src, &e), "fn plus(a: u32) -> u32 { a }\nfn main() { plus(1); }\n");
}

#[test]
fn review_fixes() {
    use nimt_editor::commands::rename_all;
    // Struct field delete takes its comma.
    let src = "struct S {\n    a: u32,\n    b: u32,\n}\n";
    let e = delete_anchor(src, Language::Rust, src.find("a:").unwrap()).unwrap();
    assert_eq!(apply(src, &e), "struct S {\n    b: u32,\n}\n");
    // A statement's attribute moves with it.
    let src = "fn f() {\n    #[allow(unused)]\n    let a = 1;\n    let b = 2;\n}\n";
    let e = move_anchor(src, Language::Rust, src.find("let a").unwrap(), Direction::Down).unwrap();
    assert_eq!(apply(src, &e), "fn f() {\n    let b = 2;\n    #[allow(unused)]\n    let a = 1;\n}\n");
    // Moving a tail expression would break the block: refused.
    let src = "fn f() -> i32 {\n    let a = 1;\n    a\n}\n";
    assert!(move_anchor(src, Language::Rust, src.rfind("a\n").unwrap(), Direction::Up).is_none());
    // Lifetimes are not renamed.
    let src = "fn a<'a>(x: &'a str) -> &'a str { x }\n";
    let e = rename_all(src, Language::Rust, "a", "z", 0).unwrap();
    assert_eq!(apply(src, &e), "fn z<'a>(x: &'a str) -> &'a str { x }\n");
}

fn renamed(src: &str, lang: Language, at: usize, new: &str) -> String {
    let e = nimt_editor::commands::rename_at(src, lang, at, new).unwrap();
    apply(src, &e)
}

#[test]
fn scoped_rename_shadowed_local_untouched() {
    let src = "function f(x) { return x; }\nfunction g() { const x = 1; return x; }\n";
    let at = src.find("x)").unwrap();
    assert_eq!(
        renamed(src, Language::TypeScript, at, "y"),
        "function f(y) { return y; }\nfunction g() { const x = 1; return x; }\n"
    );
    // From a use site too.
    let at = src.find("return x").unwrap() + 7;
    assert_eq!(renamed(src, Language::TypeScript, at, "y"), renamed(src, Language::TypeScript, src.find("x)").unwrap(), "y"));
}

#[test]
fn scoped_rename_nested_block_shadowing() {
    let src = "function f() {\n  let a = 1;\n  { let a = 2; log(a); }\n  return a;\n}\n";
    let inner = src.find("a = 2").unwrap();
    assert_eq!(
        renamed(src, Language::TypeScript, inner, "b"),
        "function f() {\n  let a = 1;\n  { let b = 2; log(b); }\n  return a;\n}\n"
    );
    let outer = src.find("a = 1").unwrap();
    assert_eq!(
        renamed(src, Language::TypeScript, outer, "b"),
        "function f() {\n  let b = 1;\n  { let a = 2; log(a); }\n  return b;\n}\n"
    );
}

#[test]
fn scoped_rename_top_level_function_and_calls() {
    let src = "function total(xs) { return xs.length; }\nconst t = total([1]);\nfunction h(total) { return total; }\nobj.total();\n";
    let out = renamed(src, Language::TypeScript, src.find("total(xs)").unwrap(), "sum");
    assert_eq!(
        out,
        "function sum(xs) { return xs.length; }\nconst t = sum([1]);\nfunction h(total) { return total; }\nobj.total();\n"
    );
}

#[test]
fn scoped_rename_rust_let_shadowing() {
    let src = "fn f() {\n    let x = 1;\n    let x = x + 1;\n    x\n}\nfn g(x: u32) -> u32 { x }\n";
    let second = src.find("x = x").unwrap();
    assert_eq!(
        renamed(src, Language::Rust, second, "y"),
        "fn f() {\n    let x = 1;\n    let y = x + 1;\n    y\n}\nfn g(x: u32) -> u32 { x }\n"
    );
    let first = src.find("x = 1").unwrap();
    assert_eq!(
        renamed(src, Language::Rust, first, "y"),
        "fn f() {\n    let y = 1;\n    let x = y + 1;\n    x\n}\nfn g(x: u32) -> u32 { x }\n"
    );
    let param = src.find("x: u32").unwrap();
    assert_eq!(
        renamed(src, Language::Rust, param, "n"),
        "fn f() {\n    let x = 1;\n    let x = x + 1;\n    x\n}\nfn g(n: u32) -> u32 { n }\n"
    );
}

#[test]
fn close_prompt_answers() {
    use nimt_editor::view::{close_action, CloseAction, CLOSE_ANSWERS};
    assert_eq!(CLOSE_ANSWERS[0], "Save");
    assert_eq!(close_action(0), CloseAction::SaveThenProceed);
    assert_eq!(close_action(1), CloseAction::Proceed);
    assert_eq!(close_action(2), CloseAction::Stay);
}
