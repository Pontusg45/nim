use nimt_store::*;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

const TS: &str = "export function add(a: number, b: number) {\n  return a + b;\n}\n";

fn w(root: &Path, rel: &str, bytes: impl AsRef<[u8]>) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, bytes).unwrap();
}

fn file_obj(root: &Path, repo: &Repo, path: &str) -> FileObject {
    let store = Store::open(&root.join(".nimt")).unwrap();
    let (_, ch) = repo.log().unwrap().remove(0);
    let mut hash = ch.root_tree;
    let parts: Vec<&str> = path.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        let Object::Tree(t) = store.get(&hash).unwrap() else { panic!("not tree") };
        let e = t.entries.iter().find(|e| e.name == *part).unwrap_or_else(|| panic!("missing {part}"));
        if i + 1 == parts.len() {
            let Object::File(f) = store.get(&e.hash).unwrap() else { panic!("not file") };
            return f;
        }
        hash = e.hash;
    }
    unreachable!()
}

fn has_path(root: &Path, repo: &Repo, path: &str) -> bool {
    let store = Store::open(&root.join(".nimt")).unwrap();
    let (_, ch) = repo.log().unwrap().remove(0);
    let mut hash = ch.root_tree;
    for part in path.split('/') {
        let Object::Tree(t) = store.get(&hash).unwrap() else { return false };
        match t.entries.iter().find(|e| e.name == part) {
            Some(e) => hash = e.hash,
            None => return false,
        }
    }
    true
}

#[test]
fn init_creates_layout() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    assert!(d.path().join(".nimt/objects").is_dir());
    assert!(d.path().join(".nimt/HEAD").is_file());
    assert_eq!(r.head().unwrap(), None);
}

#[test]
fn init_twice_errors() {
    let d = TempDir::new().unwrap();
    Repo::init(d.path()).unwrap();
    assert!(matches!(Repo::init(d.path()), Err(Error::AlreadyARepo(_))));
}

#[test]
fn open_finds_repo_from_subdir() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    fs::create_dir_all(d.path().join("a/b")).unwrap();
    let r2 = Repo::open(&d.path().join("a/b")).unwrap();
    assert_eq!(r.root(), r2.root());
}

#[test]
fn open_without_repo_errors() {
    let d = TempDir::new().unwrap();
    assert!(matches!(Repo::open(d.path()), Err(Error::NotARepo(_))));
}

#[test]
fn commit_and_read_back() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "src/main.ts", TS);
    w(d.path(), "README.md", "hello\n");
    r.commit("m", "me").unwrap();
    assert_eq!(r.read_file(None, "src/main.ts").unwrap().unwrap(), TS.as_bytes());
    assert_eq!(r.read_file(None, "README.md").unwrap().unwrap(), b"hello\n");
    assert_eq!(r.read_file(None, "nope").unwrap(), None);
    assert!(matches!(file_obj(d.path(), &r, "src/main.ts"), FileObject::Cst { .. }));
}

#[test]
fn commit_file_with_syntax_error_is_cst() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "bad.ts", "function (\n");
    r.commit("m", "me").unwrap();
    assert!(matches!(file_obj(d.path(), &r, "bad.ts"), FileObject::Cst { .. }));
    assert_eq!(r.read_file(None, "bad.ts").unwrap().unwrap(), b"function (\n");
}

#[test]
fn commit_non_utf8_ts_is_opaque() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "x.ts", [0xff, 0xfe, 0x00]);
    r.commit("m", "me").unwrap();
    assert!(matches!(file_obj(d.path(), &r, "x.ts"), FileObject::Opaque { .. }));
    assert_eq!(r.read_file(None, "x.ts").unwrap().unwrap(), vec![0xff, 0xfe, 0x00]);
}

#[test]
fn commit_unknown_extension_is_opaque() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "notes.txt", "hi");
    r.commit("m", "me").unwrap();
    assert!(matches!(file_obj(d.path(), &r, "notes.txt"), FileObject::Opaque { .. }));
}

#[test]
fn commit_without_changes_errors() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "a.txt", "1");
    r.commit("m", "me").unwrap();
    assert!(matches!(r.commit("again", "me"), Err(Error::NothingToCommit)));
}

#[test]
fn log_is_newest_first() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    for i in 1..=3 {
        w(d.path(), "a.txt", i.to_string());
        r.commit(&i.to_string(), "me").unwrap();
    }
    let log = r.log().unwrap();
    let msgs: Vec<&str> = log.iter().map(|(_, c)| c.message.as_str()).collect();
    assert_eq!(msgs, ["3", "2", "1"]);
    assert_eq!(log[0].1.parents[0], log[1].0);
    assert_eq!(log[1].1.parents[0], log[2].0);
    assert!(log[2].1.parents.is_empty());
    assert_eq!(r.head().unwrap(), Some(log[0].0));
}

#[test]
fn read_old_revision() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "a.ts", TS);
    let first = r.commit("1", "me").unwrap();
    w(d.path(), "a.ts", "let x = 1;\n");
    r.commit("2", "me").unwrap();
    assert_eq!(r.read_file(Some(first), "a.ts").unwrap().unwrap(), TS.as_bytes());
    assert_eq!(r.read_file(None, "a.ts").unwrap().unwrap(), b"let x = 1;\n");
}

#[test]
fn skips_nimt_git_and_gitignored() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), ".git/config", "x");
    w(d.path(), "target/x.ts", TS);
    w(d.path(), ".gitignore", "target/\n");
    w(d.path(), "keep.txt", "k");
    r.commit("m", "me").unwrap();
    assert!(!has_path(d.path(), &r, ".git"));
    assert!(!has_path(d.path(), &r, ".nimt"));
    assert!(!has_path(d.path(), &r, "target"));
    assert!(has_path(d.path(), &r, ".gitignore"));
    assert!(has_path(d.path(), &r, "keep.txt"));
}

#[test]
fn resolve_prefix() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "a.txt", "1");
    let h = r.commit("m", "me").unwrap();
    assert_eq!(r.resolve(&h.to_string()[..8]).unwrap(), h);
    assert_eq!(r.resolve(&h.to_string()).unwrap(), h);
    assert_eq!(r.resolve("HEAD").unwrap(), h);
    assert!(matches!(r.resolve("zzzz"), Err(Error::UnknownRevision(_))));
}

#[test]
fn rejects_non_utf8_path() {
    use std::os::unix::ffi::OsStrExt;
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    let name = std::ffi::OsStr::from_bytes(b"bad\xff.txt");
    // APFS may reject non-UTF-8 names; skip if the FS refuses.
    if fs::write(d.path().join(name), "x").is_err() {
        return;
    }
    assert!(matches!(r.commit("m", "me"), Err(Error::NonUtf8Path(_))));
}

#[test]
fn hash_rejects_plus_prefix() {
    let s = format!("+f{}", "0".repeat(62));
    assert_eq!(s.len(), 64);
    assert!(s.parse::<Hash>().is_err());
}

#[test]
fn nested_nimt_and_git_skipped() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "sub/.nimt/x.txt", "x");
    w(d.path(), "sub/.git/y.txt", "y");
    w(d.path(), "a.txt", "a");
    r.commit("m", "me").unwrap();
    assert!(!has_path(d.path(), &r, "sub/.nimt"));
    assert!(!has_path(d.path(), &r, "sub/.git"));
    assert!(!has_path(d.path(), &r, ".nimt"));
}

#[test]
fn init_inside_existing_repo_errors() {
    let d = TempDir::new().unwrap();
    Repo::init(d.path()).unwrap();
    fs::create_dir_all(d.path().join("sub")).unwrap();
    assert!(matches!(Repo::init(&d.path().join("sub")), Err(Error::AlreadyARepo(_))));
}

#[test]
fn parent_gitignore_does_not_apply() {
    let d = TempDir::new().unwrap();
    w(d.path(), ".gitignore", "*.ts\n");
    fs::create_dir_all(d.path().join("repo")).unwrap();
    let r = Repo::init(&d.path().join("repo")).unwrap();
    w(&d.path().join("repo"), "a.ts", TS);
    r.commit("m", "me").unwrap();
    assert!(has_path(&d.path().join("repo"), &r, "a.ts"));
}

#[test]
fn rel_path_cases() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    let root = r.root().to_path_buf();
    assert_eq!(r.rel_path(&root.join("a/b.ts")).unwrap(), "a/b.ts");
    assert_eq!(r.rel_path(&root.join("a/../c.ts")).unwrap(), "c.ts");
    assert_eq!(r.rel_path(&root.join("a/./b")).unwrap(), "a/b");
    assert!(matches!(r.rel_path(&root.join("../x")), Err(Error::OutsideRepo(_))));
    assert!(matches!(r.rel_path(Path::new("/definitely/elsewhere")), Err(Error::OutsideRepo(_))));
    // non-canonical absolute path (e.g. /var vs /private/var) resolves via parent
    assert_eq!(r.rel_path(&d.path().join("f.ts")).unwrap(), "f.ts");
}

#[cfg(unix)]
#[test]
fn executable_bit_recorded() {
    use std::os::unix::fs::PermissionsExt;
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "run.sh", "#!/bin/sh\n");
    w(d.path(), "plain.txt", "p");
    fs::set_permissions(d.path().join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(d.path().join("plain.txt"), fs::Permissions::from_mode(0o644)).unwrap();
    r.commit("m", "me").unwrap();
    let store = Store::open(&d.path().join(".nimt")).unwrap();
    let (_, ch) = r.log().unwrap().remove(0);
    let Object::Tree(t) = store.get(&ch.root_tree).unwrap() else { panic!() };
    let ex = |n: &str| t.entries.iter().find(|e| e.name == n).unwrap().executable;
    assert!(ex("run.sh"));
    assert!(!ex("plain.txt"));
}
