use nimt_diff::anchor::Edit;
use nimt_store::*;
use std::fs;
use tempfile::TempDir;

const V1: &str = "export function greet(name: string) {\n  const msg = 'hi ' + name;\n  log(msg);\n  return msg;\n}\n\nfunction other() { return 1; }\n";
const V2: &str = "export function hello(name: string) {\n  const msg = 'hi ' + name;\n  log(msg, 1);\n  return msg;\n}\n\nfunction other() { return 1; }\n";

fn repo_with(files: &[(&str, &str)]) -> (TempDir, Repo) {
    let d = TempDir::new().unwrap();
    let repo = Repo::init(d.path()).unwrap();
    for (p, s) in files {
        fs::write(d.path().join(p), s).unwrap();
    }
    repo.commit("first", "t").unwrap();
    (d, repo)
}

fn ids_named(repo: &Repo, rev: &Hash, path: &str) -> Vec<nimt_diff::anchor::NodeId> {
    repo.identities(rev).unwrap()[path].iter().map(|e| e.id).collect()
}

#[test]
fn rename_keeps_node_id_across_commits() {
    let (d, repo) = repo_with(&[("a.ts", V1)]);
    let c1 = repo.head().unwrap().unwrap();
    fs::write(d.path().join("a.ts"), V2).unwrap();
    let c2 = repo.commit("rename", "t").unwrap();
    let (i1, i2) = (ids_named(&repo, &c1, "a.ts"), ids_named(&repo, &c2, "a.ts"));
    assert_eq!(i1.len(), i2.len());
    assert_eq!(i1, i2, "every anchor keeps its id");

    assert_eq!(repo.resolve("HEAD~1").unwrap(), c1);
    let diff = repo.diff(&c1, Some(&c2)).unwrap();
    assert_eq!(diff.len(), 1);
    let fd = &diff[0];
    assert!(fd.structural);
    assert!(fd.edits.contains(&Edit::Rename { id: i1[1], old: "greet".into(), new: "hello".into() }), "{:?}", fd.edits);
    assert_eq!(fd.labels[&i1[1]].kind, "function_declaration");
    assert!(fd.edits.iter().any(|e| matches!(e, Edit::Update { id, .. } if *id == i1[3])), "{:?}", fd.edits);
}

#[test]
fn unchanged_file_inherits_ids() {
    let (d, repo) = repo_with(&[("a.ts", V1), ("b.ts", "let x = 1;\n")]);
    let c1 = repo.head().unwrap().unwrap();
    fs::write(d.path().join("b.ts"), "let x = 2;\n").unwrap();
    let c2 = repo.commit("b", "t").unwrap();
    assert_eq!(repo.identities(&c1).unwrap()["a.ts"], repo.identities(&c2).unwrap()["a.ts"]);
    let diff = repo.diff(&c1, Some(&c2)).unwrap();
    assert_eq!(diff.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), vec!["b.ts"]);
}

#[test]
fn working_copy_diff_matches_against_head() {
    let (d, repo) = repo_with(&[("a.ts", V1)]);
    let c1 = repo.head().unwrap().unwrap();
    fs::write(d.path().join("a.ts"), V2).unwrap();
    fs::write(d.path().join("new.ts"), "function n() {}\n").unwrap();
    let diff = repo.diff(&c1, None).unwrap();
    let a = diff.iter().find(|f| f.path == "a.ts").unwrap();
    let ids = ids_named(&repo, &c1, "a.ts");
    assert!(a.edits.contains(&Edit::Rename { id: ids[1], old: "greet".into(), new: "hello".into() }));
    let n = diff.iter().find(|f| f.path == "new.ts").unwrap();
    assert_eq!(n.status, FileStatus::Added);
    assert!(matches!(n.edits.as_slice(), [Edit::Insert { parent: None, .. }]), "{:?}", n.edits);
}

#[test]
fn identical_statements_get_distinct_ids() {
    let (_d, repo) = repo_with(&[("a.ts", "function f() { i++; i++; }\n")]);
    let ids = ids_named(&repo, &repo.head().unwrap().unwrap(), "a.ts");
    assert_eq!(ids.len(), 3);
    assert_ne!(ids[1], ids[2]);
}

#[test]
fn syntax_error_file_gets_identities() {
    let (_d, repo) = repo_with(&[("a.ts", "function ok() { a(); }\nfunction bad() { g(; }\n")]);
    let ids = repo.identities(&repo.head().unwrap().unwrap()).unwrap();
    assert!(!ids["a.ts"].is_empty());
}

#[test]
fn opaque_files_diff_as_non_structural() {
    let (d, repo) = repo_with(&[("notes.txt", "a\n")]);
    let c1 = repo.head().unwrap().unwrap();
    fs::write(d.path().join("notes.txt"), "b\n").unwrap();
    let diff = repo.diff(&c1, None).unwrap();
    assert_eq!(diff.len(), 1);
    assert!(!diff[0].structural);
    assert!(diff[0].edits.is_empty());
}

const MOVER: &str = "function mover(p: number) {\n  const q = p + 1;\n  return q * 2;\n}\n";

#[test]
fn function_moved_between_files_keeps_id() {
    let a1 = format!("function keep() {{ x(); }}\n{MOVER}");
    let (d, repo) = repo_with(&[("a.ts", &a1), ("b.ts", "function other() { y(); }\n")]);
    let c1 = repo.head().unwrap().unwrap();
    let mover_id = repo.identities(&c1).unwrap()["a.ts"][2].id;
    fs::write(d.path().join("a.ts"), "function keep() { x(); }\n").unwrap();
    fs::write(d.path().join("b.ts"), format!("function other() {{ y(); }}\n{MOVER}")).unwrap();

    // Working copy diff already sees the move.
    let wc = repo.diff(&c1, None).unwrap();
    let c2 = repo.commit("move", "t").unwrap();
    let b_ids = &repo.identities(&c2).unwrap()["b.ts"];
    assert_eq!(b_ids[2].id, mover_id);

    for diff in [wc, repo.diff(&c1, Some(&c2)).unwrap()] {
        let a = diff.iter().find(|f| f.path == "a.ts").unwrap();
        assert!(a.edits.is_empty(), "{:?}", a.edits);
        let b = diff.iter().find(|f| f.path == "b.ts").unwrap();
        assert_eq!(
            b.edits,
            vec![Edit::Move { id: mover_id, new_parent: None, after: Some(b_ids[0].id), new_path: Some("b.ts".into()) }]
        );
    }
}

#[test]
fn file_rename_keeps_ids() {
    let (d, repo) = repo_with(&[("old.ts", MOVER)]);
    let c1 = repo.head().unwrap().unwrap();
    let before = ids_named(&repo, &c1, "old.ts");
    fs::rename(d.path().join("old.ts"), d.path().join("new.ts")).unwrap();
    let c2 = repo.commit("rename file", "t").unwrap();
    assert_eq!(ids_named(&repo, &c2, "new.ts"), before);
}

fn function_with(n: usize) -> String {
    let mut s = String::from("function grow() {\n");
    for i in 0..n {
        s.push_str(&format!("  step{i}();\n"));
    }
    s.push_str("}\n");
    s
}

#[test]
fn delta_chain_checkpoints_and_folds() {
    let (d, repo) = repo_with(&[("g.ts", &function_with(0)), ("still.ts", "function s() { t(); }\n")]);
    let first = repo.head().unwrap().unwrap();
    let grow_id = ids_named(&repo, &first, "g.ts")[0];
    let still = repo.identities(&first).unwrap()["still.ts"].clone();
    let mut commits = vec![first];
    for k in 1..70 {
        fs::write(d.path().join("g.ts"), function_with(k)).unwrap();
        commits.push(repo.commit(&format!("c{k}"), "t").unwrap());
    }
    let log: std::collections::HashMap<Hash, ChangeObject> = repo.log().unwrap().into_iter().collect();
    for (k, c) in commits.iter().enumerate() {
        let obj = repo.identity_object(&log[c].identities).unwrap();
        assert_eq!(obj.depth(), (k % CHECKPOINT_INTERVAL as usize) as u32, "commit {k}");
    }
    // Every folded map lines up with its file and keeps ids stable.
    for (k, c) in commits.iter().enumerate().step_by(7).chain([(69, &commits[69]), (63, &commits[63]), (64, &commits[64])]) {
        let map = repo.identities(c).unwrap();
        assert_eq!(map["still.ts"], still, "commit {k}");
        let g = &map["g.ts"];
        assert_eq!(g.len(), k + 1, "commit {k}");
        assert_eq!(g[0].id, grow_id);
        // Statement ids are the ones minted when each statement appeared.
        let at_k = &repo.identities(&commits[k]).unwrap()["g.ts"];
        let last = &repo.identities(&commits[69]).unwrap()["g.ts"];
        assert_eq!(at_k[1..].iter().map(|e| e.id).collect::<Vec<_>>(), last[1..=k].iter().map(|e| e.id).collect::<Vec<_>>());
    }
}

#[test]
fn delta_for_one_statement_is_small() {
    let mut src = String::new();
    for i in 0..50 {
        src.push_str(&format!("function f{i}() {{ a{i}(); }}\n"));
    }
    let (d, repo) = repo_with(&[("a.ts", &src)]);
    fs::write(d.path().join("a.ts"), src.replace("a25();", "a25(); b25();")).unwrap();
    let c2 = repo.commit("one", "t").unwrap();
    let ch = repo.log().unwrap().into_iter().find(|(h, _)| *h == c2).unwrap().1;
    let IdentityObject::Delta { files, depth, .. } = repo.identity_object(&ch.identities).unwrap() else {
        panic!("expected delta")
    };
    assert_eq!(depth, 1);
    let inserted: usize = files
        .iter()
        .map(|f| match f {
            FileDelta::Splice { ops, .. } => ops.iter().map(|o| o.insert.len()).sum(),
            FileDelta::Removed(_) => 0,
        })
        .sum();
    // The new statement plus its function (re-pointed object hash).
    assert!(inserted <= 3, "{files:?}");
}

#[test]
fn removed_file_drops_from_map() {
    let (d, repo) = repo_with(&[("a.ts", "let a = 1;\n"), ("b.ts", "let b = 1;\n")]);
    fs::remove_file(d.path().join("b.ts")).unwrap();
    let c2 = repo.commit("rm", "t").unwrap();
    let map = repo.identities(&c2).unwrap();
    assert!(map.contains_key("a.ts") && !map.contains_key("b.ts"));
}

#[test]
fn splices_round_trip_with_repeated_entries() {
    use nimt_store::identity::{apply_splices, splices};
    let entry = |v: u64| AnchorEntry { id: nimt_diff::anchor::NodeId(v), object: Hash([0; 32]), shape_hash: v, parent: None };
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut rnd = |m: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % m
    };
    for _ in 0..5000 {
        let (la, lb) = (rnd(12) as usize, rnd(12) as usize);
        let a: Vec<_> = (0..la).map(|_| entry(rnd(6))).collect();
        let b: Vec<_> = (0..lb).map(|_| entry(rnd(6))).collect();
        let mut x = a.clone();
        apply_splices(&mut x, &splices(&a, &b));
        assert_eq!(x, b, "a={a:?}");
    }
}
