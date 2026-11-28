use nimt_core::anchor::{anchor_tree, render_anchor_tree};
use nimt_core::parser::parse;
use nimt_core::source::render_source;
use nimt_core::Language;
use std::path::Path;

fn rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if p.is_dir() {
            if name != "target" && !name.starts_with('.') && name != "node_modules" {
                rs_files(&p, out);
            }
        } else if name.ends_with(".rs") {
            out.push(p);
        }
    }
}

#[test]
fn repo_rust_files_round_trip() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rs_files(&root, &mut files);
    assert!(files.len() > 20, "found {}", files.len());
    for f in files {
        let src = std::fs::read_to_string(&f).unwrap();
        let ast = parse(&src, Language::Rust).unwrap();
        assert!(ast.lossless, "{} not lossless", f.display());
        assert_eq!(render_source(&ast).as_deref(), Some(src.as_str()), "{}", f.display());
        assert_eq!(render_anchor_tree(&anchor_tree(&ast)), src, "{}", f.display());
    }
}

#[test]
fn rust_anchors() {
    let src = "/// Doc.\n#[derive(Debug)]\npub struct A { x: u32 }\n\nimpl A {\n    fn f(&self) -> u32 {\n        let y = 1;\n        self.x + y\n    }\n}\n\nuse std::fmt;\n";
    let ast = parse(src, Language::Rust).unwrap();
    let t = anchor_tree(&ast);
    let got: Vec<(String, Option<String>)> = t.anchors.iter().map(|a| (a.kind.clone(), a.name.clone())).collect();
    let has = |k: &str, n: Option<&str>| got.iter().any(|(gk, gn)| gk == k && gn.as_deref() == n);
    assert!(has("struct_item", Some("A")), "{got:?}");
    assert!(has("field_declaration", Some("x")), "{got:?}");
    assert!(has("impl_item", Some("A")), "{got:?}");
    assert!(has("function_item", Some("f")), "{got:?}");
    assert!(has("let_declaration", None), "{got:?}");
    assert!(has("use_declaration", Some("std::fmt")), "{got:?}");
    // f is nested in impl A
    let f = t.anchors.iter().position(|a| a.name.as_deref() == Some("f")).unwrap();
    let parent = t.anchors[f].parent.unwrap();
    assert_eq!(t.anchors[parent].kind, "impl_item");
    // The doc comment belongs to the struct's span or its attribute.
    let first = &t.anchors[t.roots[0]];
    assert_eq!(first.span.0, 0, "doc comment attached to the first item: {got:?}");
}
