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
