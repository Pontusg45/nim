use nimt_code::tools::*;
use std::fs;

const TS: &str = "/** A cart. */
export class Cart {
  items: number[] = [];
  /** Adds. */
  add(x: number): void {
    this.items.push(x);
  }
  checkout(total: number): number {
    const n = total + 1;
    return n;
  }
}
export function helper(a: number): number {
  return a * 2;
}
function dup() {}
";

const RS: &str = "/// A shop.
#[derive(Debug)]
pub struct Shop { n: u8 }
impl Shop {
    /// Make.
    pub fn new() -> Shop { Shop { n: 1 } }
    pub fn checkout(&self) -> u8 { self.n }
}
fn dup() {}
";

fn setup() -> (tempfile::TempDir, Root) {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir_all(d.path().join("src")).unwrap();
    fs::write(d.path().join("src/cart.ts"), TS).unwrap();
    fs::write(d.path().join("src/shop.rs"), RS).unwrap();
    fs::write(d.path().join("src/use.ts"), "import { helper } from './cart';\nexport const r = helper(2);\n").unwrap();
    fs::write(d.path().join("notes.txt"), "helper").unwrap();
    let root = Root::exact(d.path()).unwrap();
    (d, root)
}

fn names(n: &[OutlineNode]) -> Vec<String> {
    n.iter().map(|x| x.name.clone()).collect()
}

#[test]
fn outline_nesting_and_dir_walk() {
    let (_d, root) = setup();
    let o = outline(&root, "src", false, 100).unwrap();
    let paths: Vec<&str> = o.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["src/cart.ts", "src/shop.rs", "src/use.ts"]);
    let cart = &o.files[0].declarations[0];
    assert_eq!((cart.name.as_str(), cart.start_line, cart.end_line), ("Cart", 1, 12));
    assert_eq!(names(&cart.children), ["items", "add", "checkout"]);
    // Locals are not outline entries.
    assert!(cart.children[2].children.is_empty());
    assert!(cart.signature.is_none());
    assert_eq!(names(&o.files[1].declarations[1].children), ["new", "checkout"]);
    let one = outline(&root, "src/shop.rs", false, 100).unwrap();
    assert_eq!(one.files.len(), 1);
    let capped = outline(&root, "src", false, 2).unwrap();
    assert!(capped.truncated);
}

#[test]
fn skeleton_elides_bodies() {
    let (_d, root) = setup();
    let o = outline(&root, "src/cart.ts", true, 100).unwrap();
    let cart = &o.files[0].declarations[0];
    assert_eq!(cart.signature.as_deref(), Some("export class Cart { … }"));
    assert_eq!(cart.children[1].signature.as_deref(), Some("add(x: number): void { … }"));
    assert_eq!(o.files[0].declarations[1].signature.as_deref(), Some("export function helper(a: number): number { … }"));
    let r = outline(&root, "src/shop.rs", true, 100).unwrap();
    let sigs: Vec<_> = r.files[0].declarations.iter().map(|d| d.signature.clone().unwrap()).collect();
    assert_eq!(sigs[0], "pub struct Shop { … }");
    assert_eq!(sigs[1], "impl Shop { … }");
    assert_eq!(r.files[0].declarations[1].children[0].signature.as_deref(), Some("pub fn new() -> Shop { … }"));
    assert!(!serde_json::to_string(&o).unwrap().contains("this.items"));
}

#[test]
fn symbol_dotted_docs_and_ambiguity() {
    let (_d, root) = setup();
    let s = symbol(&root, "src/cart.ts", "Cart.add", 50).unwrap();
    assert_eq!((s.start_line, s.end_line), (Some(4), Some(7)));
    let t = s.text.unwrap();
    assert!(t.starts_with("/** Adds. */") && t.contains("this.items.push"), "{t}");
    // Unique suffix works.
    assert_eq!(symbol(&root, "src/cart.ts", "checkout", 50).unwrap().name.as_deref(), Some("Cart.checkout"));
    let r = symbol(&root, "src/shop.rs", "Shop.new", 50).unwrap();
    assert!(r.text.unwrap().starts_with("/// Make."));
    let a = symbol(&root, "src/shop.rs", "Shop", 50).unwrap();
    assert!(a.text.is_none());
    let kinds: Vec<&str> = a.candidates.iter().map(|c| c.kind.as_str()).collect();
    assert_eq!(kinds, ["struct_item", "impl_item"]);
    let cut = symbol(&root, "src/cart.ts", "Cart", 3).unwrap();
    assert!(cut.truncated && cut.text.unwrap().lines().count() == 3);
    assert!(symbol(&root, "src/cart.ts", "nope", 50).is_err());
}

#[test]
fn find_ranks_and_refreshes() {
    let (d, root) = setup();
    let f = find_symbol(&root, "checkout", 10);
    let got: Vec<&str> = f.results.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(&got[..2], ["Cart.checkout", "Shop.checkout"], "{got:?}");
    let f = find_symbol(&root, "helper", 10);
    assert_eq!(f.results[0].name, "helper");
    assert_eq!(f.results[0].path, "src/cart.ts");
    assert_eq!(find_symbol(&root, "checkout", 1).results.len(), 1);

    let mut idx = SymbolIndex::new(root.clone());
    assert!(idx.find("fresh", 5).results.is_empty());
    fs::write(d.path().join("src/new.ts"), "export function freshThing() {}\n").unwrap();
    assert_eq!(idx.find("fresh", 5).results[0].name, "freshThing");
    fs::remove_file(d.path().join("src/new.ts")).unwrap();
    assert!(idx.find("fresh", 5).results.is_empty());
}

#[test]
fn context_chain_and_statement() {
    let (_d, root) = setup();
    let c = context(&root, "src/cart.ts", 6).unwrap();
    let chain: Vec<&str> = c.chain.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(chain, ["Cart", "Cart.add"]);
    assert!(c.statement.unwrap().text.contains("this.items.push(x)"));
    let c = context(&root, "src/shop.rs", 7).unwrap();
    assert_eq!(c.chain.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Shop", "Shop.checkout"]);
    assert!(context(&root, "src/shop.rs", 999).is_err());
}

#[test]
fn references_exact_in_file_textual_elsewhere() {
    let (_d, root) = setup();
    let r = references(&root, "src/cart.ts", RefTarget::Name("helper".into()), 50).unwrap();
    assert!(r.references.iter().any(|s| s.path == "src/cart.ts" && s.exact));
    let other: Vec<_> = r.references.iter().filter(|s| s.path == "src/use.ts").collect();
    assert_eq!(other.len(), 2);
    // use.ts really imports it from ./cart, so its uses resolve exactly.
    assert!(other.iter().all(|s| s.exact));
    assert!(r.references.iter().all(|s| s.path != "notes.txt"));
    // Position form: scope-aware, so the shadowed parameter `total` stays local.
    let p = references(&root, "src/cart.ts", RefTarget::Pos(9, 19), 50).unwrap();
    assert_eq!(p.name, "total");
    assert!(p.references.iter().filter(|s| s.exact).count() >= 2);
    let capped = references(&root, "src/cart.ts", RefTarget::Name("helper".into()), 1).unwrap();
    assert!(capped.truncated && capped.references.len() == 1);
}

#[test]
fn paths_cannot_escape_root() {
    let (d, root) = setup();
    fs::write(d.path().parent().unwrap().join("outside_nimt_test.ts"), "function x() {}").unwrap();
    assert!(outline(&root, "../outside_nimt_test.ts", false, 10).unwrap_err().contains("outside"));
    assert!(symbol(&root, "/etc/hosts", "x", 10).is_err());
    assert!(outline(&root, "missing.ts", false, 10).is_err());
    assert!(outline(&root, "notes.txt", false, 10).unwrap_err().contains("unsupported"));
    let _ = fs::remove_file(d.path().parent().unwrap().join("outside_nimt_test.ts"));
}

#[test]
fn index_warms_in_background_and_skips_huge_files() {
    let (d, root) = setup();
    let big = format!("export function hugeOne() {{}}\n// {}\n", "x".repeat(1_100_000));
    fs::write(d.path().join("src/huge.ts"), big).unwrap();
    let mut idx = SymbolIndex::new(root.clone());
    idx.warm();
    assert_eq!(idx.find("helper", 5).results[0].name, "helper");
    assert!(idx.find("hugeOne", 5).results.is_empty());
}

#[test]
fn did_you_mean_for_symbol_and_find_symbol() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.ts"), TS).unwrap();
    let root = Root::exact(d.path()).unwrap();
    let e = symbol(&root, "a.ts", "chekout", 10).unwrap_err();
    assert!(e.contains("no declaration named chekout; did you mean") && e.contains("Cart.checkout"), "{e}");
    let found = find_symbol(&root, "zqxw", 10);
    assert!(found.results.is_empty());
    let found = find_symbol(&root, "chekcout", 10);
    assert!(found.results.is_empty() && found.did_you_mean.contains(&"Cart.checkout".to_string()), "{:?}", found.did_you_mean);
}

#[test]
fn javascript_tools() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("lib.js"), "export function helper(a) {\n  return a * 2;\n}\nexport class K {\n  run(x) {\n    return helper(x);\n  }\n}\n").unwrap();
    fs::write(d.path().join("use.jsx"), "import { helper } from './lib';\nexport const v = <i>{helper(2)}</i>;\n").unwrap();
    fs::write(d.path().join("cjs.js"), "const { helper: h } = require('./lib.js');\nconst lib = require('./lib');\nmodule.exports = [h(1), lib.helper(2), require('./lib').helper(3)];\n").unwrap();
    let root = Root::exact(d.path()).unwrap();
    let o = outline(&root, "lib.js", false, 50).unwrap();
    assert_eq!(names(&o.files[0].declarations), ["helper", "K"]);
    let s = symbol(&root, "lib.js", "K.run", 50).unwrap();
    assert!(s.text.as_deref().unwrap_or("").contains("return helper(x)"), "{s:?}");
    let e = nimt_code::edit::edit_in_symbol(&root, "lib.js", "helper", "a * 2", "a * 3", None, false).unwrap();
    assert!(fs::read_to_string(d.path().join("lib.js")).unwrap().contains("a * 3"), "{e:?}");
    let r = references(&root, "lib.js", RefTarget::Name("helper".into()), 50).unwrap();
    let in_use = r.references.iter().filter(|s| s.path == "use.jsx").count();
    assert_eq!(in_use, 2);
    assert!(r.references.iter().filter(|s| s.path == "use.jsx").all(|s| s.exact));
    let cjs: Vec<_> = r.references.iter().filter(|s| s.path == "cjs.js").collect();
    assert!(cjs.len() >= 4 && cjs.iter().all(|s| s.exact), "{cjs:?}");
    assert_eq!(outline(&root, ".", false, 50).unwrap().files.len(), 3);
}
