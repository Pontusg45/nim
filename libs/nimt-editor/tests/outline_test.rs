use nimt_core::Language;
use nimt_editor::outline::outline;

#[test]
fn nested_declarations_once_each() {
    let src = "export function f() {\n  return 1;\n}\nclass A {\n  run() {}\n  x = 1;\n}\nconst k = 2;\n";
    let items = outline(src, Language::TypeScript);
    let got: Vec<(usize, &str)> = items.iter().map(|i| (i.depth, i.name.as_str())).collect();
    assert!(got.contains(&(0, "f")), "{got:?}");
    assert_eq!(got.iter().filter(|(_, n)| *n == "f").count(), 1, "{got:?}");
    assert!(got.contains(&(0, "A")), "{got:?}");
    assert!(got.contains(&(1, "run")), "{got:?}");
    let f = items.iter().find(|i| i.name == "f").unwrap();
    assert!(src[f.offset..].starts_with("function f") || src[f.offset..].starts_with("export"), "{}", &src[f.offset..]);
}
