use nimt_code::edit::*;
use nimt_code::tools::{references, RefTarget, Root};
use std::fs;

fn proj(files: &[(&str, &str)]) -> (tempfile::TempDir, Root) {
    let d = tempfile::tempdir().unwrap();
    for (n, t) in files {
        let p = d.path().join(n);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, t).unwrap();
    }
    let r = Root::exact(d.path()).unwrap();
    (d, r)
}

fn read(d: &tempfile::TempDir, n: &str) -> String {
    fs::read_to_string(d.path().join(n)).unwrap()
}

// ---------------------------------------------------------------------------
// exact references

#[test]
fn ts_references_follow_imports_and_aliases() {
    let (_d, r) = proj(&[
        ("lib.ts", "export function helper(x: number) { return x; }\nexport const other = 1;\n"),
        ("barrel.ts", "export { helper as h2 } from \"./lib\";\n"),
        ("a.ts", "import { helper } from \"./lib\";\nexport const a = helper(1);\n"),
        ("b.ts", "import { helper as hh } from \"./lib\";\nexport const b = hh(2) + hh(3);\n"),
        ("c.ts", "import { h2 } from \"./barrel\";\nexport const c = h2(4);\n"),
        ("d.ts", "import * as L from \"./lib\";\nexport const d = L.helper(5);\n"),
        ("e.ts", "function helper() {}\nhelper();\n"),
        ("f.ts", "import { helper } from \"some-package\";\nhelper();\n"),
    ]);
    let res = references(&r, "lib.ts", RefTarget::Name("helper".into()), 100).unwrap();
    let ex = |p: &str| res.references.iter().filter(|s| s.path == p && s.exact).count();
    let tx = |p: &str| res.references.iter().filter(|s| s.path == p && !s.exact).count();
    assert_eq!(ex("a.ts"), 2, "{:?}", res.references);
    assert_eq!(ex("b.ts"), 4, "{:?}", res.references); // import name + alias + two `hh` uses
    assert_eq!(ex("barrel.ts"), 1);
    assert_eq!(ex("c.ts"), 2, "{:?}", res.references);
    assert_eq!(ex("d.ts"), 1);
    assert_eq!((ex("e.ts"), tx("e.ts")), (0, 2));
    assert_eq!((ex("f.ts"), tx("f.ts")), (0, 2));
}

#[test]
fn rust_references_follow_use_paths_and_reexports() {
    let (_d, r) = proj(&[
        ("src/lib.rs", "pub mod a;\npub mod b;\nmod c;\npub use a::helper as exported;\n"),
        ("src/a.rs", "pub fn helper() {}\n"),
        ("src/b.rs", "use crate::a::{helper, other};\nfn f() { helper(); }\n"),
        ("src/c.rs", "use crate::exported as h;\nfn g() { h(); crate::a::helper(); }\nfn helper() {}\n"),
        ("src/d.rs", "fn helper() {}\nfn z() { helper(); }\n"),
    ]);
    let res = references(&r, "src/a.rs", RefTarget::Name("helper".into()), 100).unwrap();
    let ex = |p: &str| res.references.iter().filter(|s| s.path == p && s.exact).count();
    let tx = |p: &str| res.references.iter().filter(|s| s.path == p && !s.exact).count();
    assert_eq!(ex("src/b.rs"), 2, "{:?}", res.references);
    assert_eq!(ex("src/c.rs"), 3, "{:?}", res.references); // import path, `h()`, `crate::a::helper`
    assert_eq!(tx("src/c.rs"), 1); // the unrelated local `fn helper`
    assert_eq!((ex("src/d.rs"), tx("src/d.rs")), (0, 2));
}

// ---------------------------------------------------------------------------
// move_symbol: TypeScript

#[test]
fn ts_move_retargets_importers_and_reimports_in_source() {
    let (d, r) = proj(&[
        ("src.ts", "import { dep } from \"./dep\";\nimport fmt from \"./fmt\";\nimport { keep } from \"./keep\";\n\nexport function moved(x: number) {\n  return dep(fmt(x)) + keep();\n}\n\nexport function user() {\n  return moved(1) + keep();\n}\n"),
        ("dep.ts", "export const dep = (x: any) => x;\n"),
        ("fmt.ts", "export default (x: any) => x;\n"),
        ("keep.ts", "export const keep = () => 1;\n"),
        ("dst.ts", "import { existing } from \"./keep2\";\nexport const z = existing;\n"),
        ("sub/named.ts", "import { moved, user } from \"../src\";\nexport const n = moved(1) + user();\n"),
        ("alias.ts", "import { moved as mv } from \"./src\";\nexport const n = mv(1);\n"),
        ("merge.ts", "import { z } from \"./dst\";\nimport { moved } from \"./src\";\nexport const m = moved(z);\n"),
        ("only.ts", "import { moved } from \"./src\";\nexport const o = moved(1);\n"),
        ("keep2.ts", "export const existing = 1;\n"),
    ]);
    let res = move_symbol(&r, "src.ts", "moved", Some("dst.ts"), None, true, false).unwrap();
    assert!(res.changed);
    // Destination: deps copied (default, named), paths recomputed.
    let dst = read(&d, "dst.ts");
    assert!(dst.contains("import { dep } from \"./dep\";"), "{dst}");
    assert!(dst.contains("import fmt from \"./fmt\";"), "{dst}");
    assert!(dst.contains("import { keep } from \"./keep\";"), "{dst}");
    assert!(dst.contains("export function moved"), "{dst}");
    // Source: unused imports gone, `keep` still used, re-import of moved.
    let src = read(&d, "src.ts");
    assert!(!src.contains("dep") && !src.contains("fmt"), "{src}");
    assert!(src.contains("import { keep } from \"./keep\";"), "{src}");
    assert!(src.contains("import { moved } from \"./dst\";"), "{src}");
    assert!(!src.contains("function moved"), "{src}");
    // Importers.
    assert_eq!(read(&d, "sub/named.ts"), "import { user } from \"../src\";\nimport { moved } from \"../dst\";\nexport const n = moved(1) + user();\n");
    assert_eq!(read(&d, "alias.ts"), "import { moved as mv } from \"./dst\";\nexport const n = mv(1);\n");
    assert_eq!(read(&d, "merge.ts"), "import { z, moved } from \"./dst\";\nexport const m = moved(z);\n");
    assert_eq!(read(&d, "only.ts"), "import { moved } from \"./dst\";\nexport const o = moved(1);\n");
    assert!(res.files.contains(&"merge.ts".to_string()) && !res.files.contains(&"keep.ts".to_string()), "{:?}", res.files);
    assert!(res.imports_updated.iter().any(|n| n.contains("merge.ts")), "{:?}", res.imports_updated);
}

#[test]
fn ts_move_exports_when_needed_and_respects_update_imports_false() {
    let src = "function priv() { return 1; }\nexport function user() { return priv(); }\n";
    let (d, r) = proj(&[("a.ts", src), ("b.ts", "export const z = 1;\n")]);
    // Private and used from the source: becomes exported, source imports it.
    move_symbol(&r, "a.ts", "priv", Some("b.ts"), None, true, false).unwrap();
    assert!(read(&d, "b.ts").contains("export function priv"), "{}", read(&d, "b.ts"));
    assert!(read(&d, "a.ts").starts_with("import { priv } from \"./b\";"), "{}", read(&d, "a.ts"));

    let (d, r) = proj(&[("a.ts", src), ("b.ts", "export const z = 1;\n")]);
    move_symbol(&r, "a.ts", "priv", Some("b.ts"), None, false, false).unwrap();
    assert!(!read(&d, "b.ts").contains("export function priv"));
    assert!(!read(&d, "a.ts").contains("import"));
}

#[test]
fn ts_move_default_import_and_multiline_binding_removal() {
    let (d, r) = proj(&[
        ("a.ts", "export function f() { return 1; }\nexport function g() { return 2; }\n"),
        ("b.ts", "export const z = 1;\n"),
        ("u.ts", "import d, {\n  f,\n  g,\n} from \"./a\";\nexport const x = f() + g();\n"),
    ]);
    move_symbol(&r, "a.ts", "f", Some("b.ts"), None, true, false).unwrap();
    assert_eq!(read(&d, "u.ts"), "import d, {\n  g,\n} from \"./a\";\nimport { f } from \"./b\";\nexport const x = f() + g();\n");
}

#[test]
fn ts_move_rolls_back_when_a_rewrite_breaks_syntax() {
    // A broken importer (it already has an error): the rewrite adds another.
    let (d, r) = proj(&[
        ("a.ts", "export function f() { return 1; }\n"),
        ("b.ts", "export const z = 1;\n"),
        ("u.ts", "import { f } from \"./a\";\nexport const x = f(;\n"),
        ("v.ts", "import { f } from \"./a\";\nexport const y = f();\n"),
    ]);
    // u.ts keeps its own pre-existing error, so the move succeeds ...
    move_symbol(&r, "a.ts", "f", Some("b.ts"), None, true, true).unwrap();
    // ... but a rewrite that creates a new syntax error is refused and nothing is written:
    // an import spec that cannot be rendered into valid code is simulated by a broken source.
    let before = (read(&d, "a.ts"), read(&d, "v.ts"));
    let e = apply_edits(
        &r,
        &serde_json::from_value::<Vec<Op>>(serde_json::json!([
            {"op": "move_symbol", "path": "a.ts", "name": "f", "to_path": "b.ts"},
            {"op": "replace_symbol", "path": "b.ts", "name": "z", "new_text": "export const z = (;"}
        ]))
        .unwrap(),
        false,
    )
    .unwrap_err();
    assert!(e.contains("refused") && e.contains("nothing was written"), "{e}");
    assert_eq!((read(&d, "a.ts"), read(&d, "v.ts")), before);
    assert_eq!(read(&d, "b.ts"), "export const z = 1;\n");
}

// ---------------------------------------------------------------------------
// move_symbol: Rust

fn rust_proj() -> (tempfile::TempDir, Root) {
    proj(&[
        ("src/lib.rs", "pub mod a;\npub mod b;\npub mod c;\n"),
        ("src/a.rs", "use std::collections::HashMap;\nuse crate::c::Helper;\n\nfn moved(h: &Helper) -> HashMap<i32, i32> {\n    HashMap::new()\n}\n\npub fn stays() -> i32 {\n    moved(&Helper).len() as i32\n}\n"),
        ("src/b.rs", "pub fn nothing() {}\n"),
        ("src/c.rs", "pub struct Helper;\nuse crate::a::{stays, moved};\nuse crate::a::moved as mv;\npub fn go() { moved(&Helper); mv(&Helper); crate::a::moved(&Helper); }\n"),
        ("src/d.rs", "use crate::a::stays;\nuse crate::a::*;\nfn q() { moved(&crate::c::Helper); }\n"),
        ("src/e.rs", "pub fn e() { super::a::moved(&crate::c::Helper); }\n"),
    ])
}

#[test]
fn rust_move_rewrites_use_paths_and_visibility() {
    let (d, r) = rust_proj();
    fs::write(d.path().join("src/lib.rs"), "pub mod a;\npub mod b;\npub mod c;\npub mod d;\npub mod e;\n").unwrap();
    let res = move_symbol(&r, "src/a.rs", "moved", Some("src/b.rs"), None, true, false).unwrap();
    let b = read(&d, "src/b.rs");
    assert!(b.contains("pub(crate) fn moved"), "{b}");
    assert!(b.contains("use std::collections::HashMap;") && b.contains("use crate::c::Helper;"), "{b}");
    assert!(res.imports_updated.iter().any(|n| n.contains("pub(crate)")), "{:?}", res.imports_updated);
    let a = read(&d, "src/a.rs");
    assert!(!a.contains("HashMap") && !a.contains("use std"), "{a}");
    // Helper is still used by `stays`, so it stays imported; moved comes from b.
    assert!(a.contains("use crate::c::Helper;") && a.contains("use crate::b::moved;"), "{a}");
    let c = read(&d, "src/c.rs");
    assert!(c.contains("use crate::a::{stays};") || c.contains("use crate::a::stays;"), "{c}");
    assert!(c.contains("use crate::b::moved;\n"), "{c}");
    assert!(c.contains("use crate::b::moved as mv;"), "{c}");
    assert!(c.contains("crate::b::moved(&Helper)") && !c.contains("crate::a::moved"), "{c}");
    // glob importer gets an explicit use; qualified `super::a::moved` is rewritten.
    assert!(read(&d, "src/d.rs").contains("use crate::b::moved;"), "{}", read(&d, "src/d.rs"));
    assert!(read(&d, "src/e.rs").contains("crate::b::moved("), "{}", read(&d, "src/e.rs"));
}

#[test]
fn rust_move_into_importing_module_and_super_paths() {
    let (d, r) = proj(&[
        ("src/lib.rs", "pub mod a;\npub mod b;\n"),
        ("src/a.rs", "pub fn moved() -> i32 { 1 }\npub fn other() {}\n"),
        ("src/b.rs", "use super::a::moved;\nuse crate::a::{other, moved as m2};\npub fn go() -> i32 { moved() + m2() }\n"),
    ]);
    move_symbol(&r, "src/a.rs", "moved", Some("src/b.rs"), None, true, false).unwrap();
    let b = read(&d, "src/b.rs");
    // Now local: the use of it from the destination itself disappears.
    assert!(!b.contains("use super::a::moved") && !b.contains("moved as m2"), "{b}");
    assert!(b.contains("use crate::a::{other};") || b.contains("use crate::a::other;"), "{b}");
    assert!(b.contains("pub fn moved() -> i32"), "{b}");
    assert!(!b.contains("pub(crate)"), "{b}");
}

#[test]
fn rust_move_to_undeclared_module_only_notes() {
    let (d, r) = proj(&[
        ("src/lib.rs", "pub mod a;\n"),
        ("src/a.rs", "pub fn moved() {}\npub fn s() { moved(); }\n"),
    ]);
    let res = move_symbol(&r, "src/a.rs", "moved", Some("src/new.rs"), None, true, false).unwrap();
    assert!(res.imports_updated.iter().any(|n| n.contains("not declared")), "{:?}", res.imports_updated);
    assert!(read(&d, "src/new.rs").contains("fn moved"));
}

#[test]
fn rust_move_rolls_back_atomically() {
    let (d, r) = proj(&[
        ("src/lib.rs", "pub mod a;\npub mod b;\n"),
        ("src/a.rs", "pub fn moved() {}\n"),
        ("src/b.rs", "pub fn z() {}\n"),
    ]);
    let before = read(&d, "src/a.rs");
    let e = apply_edits(
        &r,
        &serde_json::from_value::<Vec<Op>>(serde_json::json!([
            {"op": "move_symbol", "path": "src/a.rs", "name": "moved", "to_path": "src/b.rs"},
            {"op": "replace_symbol", "path": "src/b.rs", "name": "z", "new_text": "pub fn z( {}"}
        ]))
        .unwrap(),
        false,
    )
    .unwrap_err();
    assert!(e.contains("nothing was written"), "{e}");
    assert_eq!(read(&d, "src/a.rs"), before);
    assert_eq!(read(&d, "src/b.rs"), "pub fn z() {}\n");
}

// ---------------------------------------------------------------------------
// review fixes

#[test]
fn ts_move_carries_dependencies_of_the_moved_code() {
    let (d, r) = proj(&[
        ("src.ts", "import { fmt as f } from \"./util/fmt\";\n\nconst LIMIT = 3;\nfunction local(x: number) { return x + LIMIT; }\n\nexport function moved(x: number) {\n  const LIMIT2 = 1;\n  return f(local(x) + LIMIT2);\n}\n\nexport const keep = LIMIT;\n"),
        ("util/fmt.ts", "export function fmt(x: number) { return String(x); }\n"),
        ("dest/d.ts", "export const z = 1;\n"),
    ]);
    let res = move_symbol(&r, "src.ts", "moved", Some("dest/d.ts"), None, true, false).unwrap();
    let dst = read(&d, "dest/d.ts");
    assert!(dst.contains("fmt as f") && dst.contains("\"../util/fmt\""), "{dst}");
    assert!(dst.contains("import { local } from \"../src\""), "{dst}");
    let src = read(&d, "src.ts");
    assert!(src.contains("export function local"), "{src}");
    assert!(res.imports_updated.iter().any(|n| n.contains("`local`")), "{:?}", res.imports_updated);
}

#[test]
fn ts_move_rewrites_namespace_users_and_reports_dynamic_imports() {
    let (d, r) = proj(&[
        ("src.ts", "export function moved() { return 1; }\nexport const other = 2;\n"),
        ("dest.ts", "export const z = 1;\n"),
        ("ns.ts", "import * as S from \"./src\";\nexport const a = S.moved() + S.other;\n"),
        ("clash.ts", "import * as S from \"./src\";\nconst moved = 5;\nexport const a = S.moved() + moved;\n"),
        ("dyn.ts", "export async function g() {\n  const m = await import(\"./src\");\n  return m.moved();\n}\n"),
    ]);
    let res = move_symbol(&r, "src.ts", "moved", Some("dest.ts"), None, true, false).unwrap();
    let ns = read(&d, "ns.ts");
    assert!(ns.contains("import { moved } from \"./dest\"") && ns.contains("= moved() + S.other"), "{ns}");
    let n = &res.imports_updated;
    assert!(n.iter().any(|x| x.contains("clash.ts") && x.contains("needs manual update")), "{n:?}");
    assert!(n.iter().any(|x| x.contains("dyn.ts") && x.contains("dynamic import") && x.contains("line 2")), "{n:?}");
}

#[test]
fn rust_move_rewrites_aliased_and_qualified_module_paths() {
    let (d, r) = proj(&[
        ("src/lib.rs", "pub mod a;\npub mod b;\npub mod c;\npub mod d;\n"),
        ("src/a.rs", "pub fn bar() {}\npub fn keep() {}\n"),
        ("src/b.rs", "pub fn nothing() {}\n"),
        ("src/c.rs", "use crate::a::{self as aa};\npub fn go() { aa::bar(); }\n"),
        ("src/d.rs", "use crate::a;\npub fn go() { a::bar(); crate::a::keep(); }\n"),
    ]);
    move_symbol(&r, "src/a.rs", "bar", Some("src/b.rs"), None, true, false).unwrap();
    assert!(read(&d, "src/c.rs").contains("crate::b::bar()"), "{}", read(&d, "src/c.rs"));
    let dd = read(&d, "src/d.rs");
    assert!(dd.contains("crate::b::bar()") && dd.contains("crate::a::keep()"), "{dd}");
}

#[test]
fn rust_move_exports_private_dependencies() {
    let (d, r) = proj(&[
        ("src/lib.rs", "pub mod a;\npub mod b;\n"),
        ("src/a.rs", "fn helper() -> i32 { 1 }\n\npub fn moved() -> i32 { helper() }\n"),
        ("src/b.rs", "pub fn nothing() {}\n"),
    ]);
    let res = move_symbol(&r, "src/a.rs", "moved", Some("src/b.rs"), None, true, false).unwrap();
    assert!(read(&d, "src/a.rs").contains("pub(crate) fn helper"), "{}", read(&d, "src/a.rs"));
    assert!(read(&d, "src/b.rs").contains("use crate::a::helper;"), "{}", read(&d, "src/b.rs"));
    assert!(res.imports_updated.iter().any(|n| n.contains("`helper`") && n.contains("pub(crate)")), "{:?}", res.imports_updated);
}

#[test]
fn references_follow_export_star_as_namespace() {
    let (_d, r) = proj(&[
        ("lib.ts", "export function helper() {}\n"),
        ("index.ts", "export * as LL from \"./lib\";\n"),
        ("use.ts", "import { LL } from \"./index\";\nLL.helper();\n"),
    ]);
    let res = references(&r, "lib.ts", RefTarget::Name("helper".into()), 100).unwrap();
    assert!(res.references.iter().any(|s| s.path == "use.ts" && s.exact), "{:?}", res.references);
}
