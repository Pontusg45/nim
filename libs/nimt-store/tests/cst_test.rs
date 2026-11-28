use nimt_core::parser::parse;
use nimt_core::Language;
use nimt_store::*;
use tempfile::tempdir;

const SAMPLE: &str = include_str!("../../../fixtures/sample.ts");
const SAMPLE_MOD: &str = include_str!("../../../fixtures/sample_modified.ts");

fn count_objects(dir: &std::path::Path) -> usize {
    let mut n = 0;
    for e in std::fs::read_dir(dir.join("objects")).unwrap() {
        n += std::fs::read_dir(e.unwrap().path()).unwrap().count();
    }
    n
}

fn rt(src: &str, lang: Language) {
    let d = tempdir().unwrap();
    let s = Store::open(d.path()).unwrap();
    let ast = parse(src, lang).unwrap();
    let f = store_cst(&s, &ast).unwrap();
    assert_eq!(render_file(&s, &f).unwrap(), src.as_bytes(), "source: {src:?}");
}

#[test]
fn cst_round_trip_fixtures() {
    rt(SAMPLE, Language::TypeScript);
    rt(SAMPLE_MOD, Language::TypeScript);
    for src in [
        "",
        "   \n\t\n",
        "const a = 1;\r\nconst b = 2;\r\n",
        "\u{FEFF}let x = 1;\n",
        "let x = 1",
        "const ålder = \"é\"; // kommentar\n",
        "/* a */ let /* b */ y = 2 /* c */;\n",
        "function (\nconst = ;\n",
    ] {
        rt(src, Language::TypeScript);
    }
    rt("const e = <div a=\"b\">{x} text</div>;\n", Language::Tsx);
}

#[test]
fn shared_subtrees_dedupe() {
    let d = tempdir().unwrap();
    let s = Store::open(d.path()).unwrap();
    store_cst(&s, &parse(SAMPLE, Language::TypeScript).unwrap()).unwrap();
    let before = count_objects(d.path());
    let changed = SAMPLE.replace("export { getUser, formatUser };", "export { getUser };");
    assert_ne!(changed, SAMPLE);
    store_cst(&s, &parse(&changed, Language::TypeScript).unwrap()).unwrap();
    assert_eq!(count_objects(d.path()) - before, 2);
}

#[test]
fn not_lossless_errors() {
    let d = tempdir().unwrap();
    let s = Store::open(d.path()).unwrap();
    let mut ast = parse("let x = 1;", Language::TypeScript).unwrap();
    ast.lossless = false;
    assert!(matches!(store_cst(&s, &ast), Err(Error::NotLossless)));
}

#[test]
fn doc_comment_round_trip_and_object() {
    let src = "a();\n/** Doc. */\nexport function f() {\n  return 1;\n}\n// tail\n";
    rt(src, Language::TypeScript);
    let d = tempdir().unwrap();
    let s = Store::open(d.path()).unwrap();
    let ast = parse(src, Language::TypeScript).unwrap();
    let (_, anchors) = store_cst_anchors(&s, &ast).unwrap();
    let export = ast.nodes.iter().position(|n| ast.kind_str(n) == Some("export_statement")).unwrap();
    let Object::Node(obj) = s.get(&anchors[&(export as u32)]).unwrap() else { panic!() };
    let first = obj.items.iter().find_map(|i| match i {
        CstItem::Token { text, .. } | CstItem::TokenId { text, .. } => Some(text.clone()),
        _ => None,
    });
    assert_eq!(first.as_deref(), Some("/** Doc. */"));
}
