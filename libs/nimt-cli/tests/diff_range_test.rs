use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::path::Path;
use std::process::Command as Git;

fn git(dir: &Path, args: &[&str]) {
    let st = Git::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(st.success(), "git {args:?} failed");
}

#[test]
fn range_diff_covers_ts_and_rs() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    git(d, &["init", "-q"]);
    fs::write(d.join("a.ts"), "export function one() { return 1; }\n").unwrap();
    fs::write(d.join("b.rs"), "fn one() -> i32 { 1 }\n").unwrap();
    fs::write(d.join("notes.txt"), "hi\n").unwrap();
    git(d, &["add", "."]);
    git(d, &["commit", "-q", "-m", "one"]);
    fs::write(
        d.join("a.ts"),
        "export function one() { return 2; }\nexport function two() { return 2; }\n",
    )
    .unwrap();
    fs::write(
        d.join("b.rs"),
        "fn one() -> i32 { 1 }\nfn two() -> i32 { 2 }\n",
    )
    .unwrap();
    fs::write(d.join("c.rs"), "fn added() {}\n").unwrap();
    fs::write(d.join("notes.txt"), "changed\n").unwrap();
    git(d, &["add", "."]);
    git(d, &["commit", "-q", "-m", "two"]);

    Command::cargo_bin("nimt")
        .unwrap()
        .current_dir(d)
        .args(["diff", "HEAD~1..HEAD"])
        .assert()
        .success()
        .stdout(predicate::str::contains("a.ts:"))
        .stdout(predicate::str::contains("b.rs:"))
        .stdout(predicate::str::contains("c.rs:"))
        .stdout(predicate::str::contains("notes.txt").not());
}

#[test]
fn parse_unknown_extension_errors() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("foo.py");
    fs::write(&f, "x = 1\n").unwrap();
    Command::cargo_bin("nimt")
        .unwrap()
        .args(["parse", f.to_str().unwrap()])
        .assert()
        .failure()
        .stderr(predicate::str::contains("unsupported file type"));
}
