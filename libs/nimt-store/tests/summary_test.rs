use nimt_store::fmt::summary_line;
use nimt_store::*;
use std::fs;
use tempfile::TempDir;

fn decl(kind: &str, name: &str, change: DeclChange) -> DeclSummary {
    DeclSummary { kind: kind.into(), name: name.into(), change }
}

fn setup() -> (TempDir, Repo) {
    let dir = TempDir::new().unwrap();
    let repo = Repo::init(dir.path()).unwrap();
    (dir, repo)
}

#[test]
fn root_change_lists_added_files() {
    let (dir, repo) = setup();
    fs::write(dir.path().join("a.ts"), "function f() {}\n").unwrap();
    fs::write(dir.path().join("notes.txt"), "hi\n").unwrap();
    let h = repo.commit("init", "t").unwrap();
    let s = repo.summary(&h).unwrap();
    assert_eq!(s.files.len(), 2);
    assert!(s.files.iter().all(|f| f.status == FileStatus::Added && f.decls.is_empty()));
    assert_eq!(summary_line(&s, 5), "2 files · A a.ts, A notes.txt");
}

#[test]
fn declarations_are_added_modified_deleted_and_renamed() {
    let (dir, repo) = setup();
    let ts = dir.path().join("a.ts");
    fs::write(
        &ts,
        "export function getUser(id: number) {\n  return id;\n}\n\
         function parse(s: string) {\n  return s;\n}\n\
         class Store {\n  get(k: string) { return k; }\n  put(k: string) { return k; }\n}\n\
         function area() { return 1; }\n",
    )
    .unwrap();
    fs::write(dir.path().join("README.md"), "a\n").unwrap();
    repo.commit("init", "t").unwrap();

    fs::write(
        &ts,
        "export function getUser(id: number, all: boolean) {\n  return id;\n}\n\
         function parse(s: string) {\n  return s;\n}\n\
         class Store {\n  get(k: string) { return k; }\n}\n\
         function surface() { return 1; }\n\
         class Cache {\n  load() { return 1; }\n}\n",
    )
    .unwrap();
    fs::write(dir.path().join("README.md"), "b\n").unwrap();
    let h = repo.commit("work", "t").unwrap();
    let s = repo.summary(&h).unwrap();

    let a = s.files.iter().find(|f| f.path == "a.ts").unwrap();
    assert_eq!(a.status, FileStatus::Modified);
    assert_eq!(
        a.decls,
        vec![
            decl("fn", "getUser", DeclChange::Modified),
            decl("fn", "surface", DeclChange::Renamed { old: "area".into() }),
            // Methods of a new class are part of it, not listed on their own.
            decl("class", "Cache", DeclChange::Added),
            decl("method", "put", DeclChange::Deleted),
        ],
    );
    assert_eq!(
        summary_line(&s, 3),
        "2 files · ~fn getUser, fn area→surface, +class Cache (+2 more)"
    );
}

#[test]
fn format_only_change_is_marked() {
    let (dir, repo) = setup();
    let ts = dir.path().join("a.ts");
    fs::write(&ts, "function f() {\n  return 1;\n}\n").unwrap();
    repo.commit("init", "t").unwrap();
    fs::write(&ts, "function f() {\n  return   1;\n}\n").unwrap();
    let h = repo.commit("fmt", "t").unwrap();
    let s = repo.summary(&h).unwrap();
    assert_eq!(s.decls().cloned().collect::<Vec<_>>(), vec![decl("fn", "f", DeclChange::Format)]);
    assert_eq!(summary_line(&s, 5), "1 file · ~fn f (format)");
}
