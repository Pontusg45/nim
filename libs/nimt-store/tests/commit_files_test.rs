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

#[test]
fn only_in_matches_ancestor_difference() {
    use std::collections::HashSet;
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    let mut n = 0u8;
    let mut mk = |parents: Vec<Hash>, t: i64| {
        n += 1;
        let f = BTreeMap::from([("a.txt".to_string(), bytes(&format!("{n}\n")))]);
        r.commit_files(parents, f, "m", "t", t, [n; 16]).unwrap().0
    };
    // root → a1 → a2, root → b1 → b2, criss-cross merges.
    let root = mk(vec![], 1);
    let a1 = mk(vec![root], 2);
    let b1 = mk(vec![root], 3);
    let a2 = mk(vec![a1, b1], 4);
    let b2 = mk(vec![b1, a1], 5);
    let a3 = mk(vec![a2], 6);
    let b3 = mk(vec![b2], 7);
    let anc = |h: &Hash| -> HashSet<Hash> { r.ancestors_bfs(&[*h]).unwrap().into_iter().collect() };
    for (x, y) in [(a3, b3), (b3, a3), (a3, root), (b1, a1), (a2, b2)] {
        let want: HashSet<Hash> = anc(&x).difference(&anc(&y)).copied().collect();
        assert_eq!(r.only_in(&x, &y).unwrap(), want);
    }
}

#[test]
fn working_diff_uses_stat_cache() {
    use std::fs;
    use std::time::{Duration, SystemTime};
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    let old = SystemTime::now() - Duration::from_secs(60);
    for (p, s) in [("a.ts", A), ("b.ts", B)] {
        fs::write(d.path().join(p), s).unwrap();
        fs::File::options().write(true).open(d.path().join(p)).unwrap().set_modified(old).unwrap();
    }
    let h = r.commit("one", "t").unwrap();
    assert!(r.diff(&h, None).unwrap().is_empty());
    fs::write(d.path().join("a.ts"), A.replace("1;", "2;")).unwrap();
    let ds = r.diff(&h, None).unwrap();
    assert_eq!(ds.iter().map(|x| x.path.as_str()).collect::<Vec<_>>(), ["a.ts"]);
    fs::remove_file(d.path().join("b.ts")).unwrap();
    let ds = r.diff(&h, None).unwrap();
    assert_eq!(ds.len(), 2);
    assert!(ds.iter().any(|x| x.path == "b.ts" && x.status == FileStatus::Deleted));
}

#[test]
fn incremental_trees_match_full_builds() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    let f = |entries: &[(&str, &str, bool)]| -> BTreeMap<String, InputFile> {
        entries
            .iter()
            .map(|(p, c, x)| (p.to_string(), InputFile { input: FileInput::Bytes(c.as_bytes().to_vec()), exec: *x }))
            .collect()
    };
    let v1 = [("a/x.txt", "1\n", false), ("b/y.txt", "2\n", false), ("b/c/z.txt", "3\n", false)];
    let v2 = [("a/x.txt", "1!\n", false), ("b/y.txt", "2\n", false), ("b/c/z.txt", "3\n", true)];
    let v3 = [("a/x.txt", "1!\n", false), ("b/y.txt", "2\n", false)];
    let (c1, _) = r.commit_files(vec![], f(&v1), "1", "t", 1, [1; 16]).unwrap();
    let (c2, _) = r.commit_files(vec![c1], f(&v2), "2", "t", 2, [2; 16]).unwrap();
    let (c3, _) = r.commit_files(vec![c2], f(&v3), "3", "t", 3, [3; 16]).unwrap();
    // Fresh repo handle (no memo) builds the same trees from scratch.
    let d2 = TempDir::new().unwrap();
    let r2 = Repo::init(d2.path()).unwrap();
    for (v, c) in [(&v2[..], c2), (&v3[..], c3)] {
        let (fresh, _) = Repo::open(d2.path()).unwrap().commit_files(vec![], f(v), "x", "t", 9, [9; 16]).unwrap();
        assert_eq!(r.change(&c).unwrap().root_tree, r2.change(&fresh).unwrap().root_tree);
    }
    let e = r.file_entries(&c2).unwrap();
    assert!(e["b/c/z.txt"].1, "exec-only change seen");
    assert!(!r.file_entries(&c3).unwrap().contains_key("b/c/z.txt"));
}
