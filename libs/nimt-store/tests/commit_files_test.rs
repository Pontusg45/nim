use nimt_store::*;
use std::collections::BTreeMap;
use tempfile::TempDir;

fn bytes(s: &str) -> InputFile {
    InputFile { input: FileInput::Bytes(s.as_bytes().to_vec()), exec: false }
}

fn stored(h: Hash) -> InputFile {
    InputFile { input: FileInput::Stored(h), exec: false }
}

const A: &str = "function f() {\n  return 1;\n}\n";
const B: &str = "export const b = 1;\n";

#[test]
fn commit_files_reuses_stored_files_and_keeps_ids() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    let (c1, h1) = r
        .commit_files(vec![], BTreeMap::from([("a.ts".into(), bytes(A)), ("b.ts".into(), bytes(B))]), "one", "ann", 100, [1; 16])
        .unwrap();
    assert_eq!(r.head().unwrap(), None, "HEAD untouched");
    let (c2, _) = r
        .commit_files(
            vec![c1],
            BTreeMap::from([("a.ts".into(), bytes(&A.replace("1;", "2;"))), ("b.ts".into(), stored(h1["b.ts"]))]),
            "two",
            "bob",
            200,
            [2; 16],
        )
        .unwrap();
    let ch = r.change(&c2).unwrap();
    assert_eq!((ch.timestamp, ch.change_id, ch.author.as_str()), (200, [2; 16], "bob"));
    assert_eq!(r.identities(&c1).unwrap()["b.ts"], r.identities(&c2).unwrap()["b.ts"]);
    let ids = |c: &Hash| -> Vec<_> { r.identities(c).unwrap()["a.ts"].iter().map(|e| e.id).collect() };
    assert_eq!(ids(&c1), ids(&c2));
    let e = r.edits(&c2).unwrap();
    assert_eq!(e.files.len(), 1);
    assert_eq!(e.files[0].path, "a.ts");
    assert_eq!(r.read_file(Some(c2), "b.ts").unwrap().unwrap(), B.as_bytes());
    // A stored file that differs from the parent's is parsed on demand.
    let (c3, _) = r
        .commit_files(vec![c2], BTreeMap::from([("a.ts".into(), stored(h1["a.ts"])), ("b.ts".into(), stored(h1["b.ts"]))]), "three", "c", 300, [3; 16])
        .unwrap();
    assert_eq!(ids(&c3), ids(&c1));
    assert_eq!(r.edits(&c3).unwrap().files.len(), 1);
}

#[test]
fn merge_keeps_ids_from_the_second_parent() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    let (base, _) = r.commit_files(vec![], BTreeMap::from([("a.ts".into(), bytes(A))]), "base", "t", 1, [1; 16]).unwrap();
    let side = format!("{A}\nfunction g() {{\n  return 2;\n}}\n");
    let (theirs, _) = r.commit_files(vec![base], BTreeMap::from([("a.ts".into(), bytes(&side))]), "theirs", "t", 2, [2; 16]).unwrap();
    let (ours, _) = r
        .commit_files(vec![base], BTreeMap::from([("a.ts".into(), bytes(&A.replace("1;", "10;")))]), "ours", "t", 3, [3; 16])
        .unwrap();
    let merged = format!("{}\nfunction g() {{\n  return 2;\n}}\n", A.replace("1;", "10;"));
    let (m, _) = r.commit_files(vec![ours, theirs], BTreeMap::from([("a.ts".into(), bytes(&merged))]), "merge", "t", 4, [4; 16]).unwrap();
    let g = |c: &Hash| {
        let fa = r.anchors(c, "a.ts").unwrap();
        fa.anchors[fa.resolve("g").unwrap()].id
    };
    assert_eq!(g(&m), g(&theirs));
    // Blame on g's lines goes to theirs.
    let blame = r.blame(&m, "a.ts", HistoryOptions::default()).unwrap();
    assert_eq!(blame[5].change, Some(theirs));
}

#[test]
fn stat_cache_skips_unchanged_working_files() {
    use std::fs;
    use std::time::{Duration, SystemTime};
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    let old = SystemTime::now() - Duration::from_secs(60);
    for (p, s) in [("a.ts", A), ("b.ts", B)] {
        fs::write(d.path().join(p), s).unwrap();
        fs::File::options().write(true).open(d.path().join(p)).unwrap().set_modified(old).unwrap();
    }
    let c1 = r.commit("one", "t").unwrap();
    assert!(d.path().join(".nimt/stat-cache").exists());
    fs::write(d.path().join("a.ts"), A.replace("1;", "2;")).unwrap();
    let c2 = r.commit("two", "t").unwrap();
    assert_eq!(r.identities(&c1).unwrap()["b.ts"], r.identities(&c2).unwrap()["b.ts"]);
    assert_eq!(r.read_file(Some(c2), "b.ts").unwrap().unwrap(), B.as_bytes());
    assert_eq!(r.edits(&c2).unwrap().files.len(), 1);
    // An edit to the cached file (new mtime) is seen.
    fs::write(d.path().join("b.ts"), "export const b = 2;\n").unwrap();
    let c3 = r.commit("three", "t").unwrap();
    assert_eq!(r.read_file(Some(c3), "b.ts").unwrap().unwrap(), b"export const b = 2;\n");
}
