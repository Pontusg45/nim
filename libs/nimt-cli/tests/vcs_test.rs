use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::path::Path;

fn nimt(dir: &Path) -> Command {
    let mut c = Command::cargo_bin("nimt").unwrap();
    c.current_dir(dir).env_remove("NIMT_AUTHOR");
    c
}

fn stdout_of(c: &mut Command) -> String {
    String::from_utf8(c.assert().success().get_output().stdout.clone()).unwrap()
}

#[test]
fn init_commit_log_cat() {
    let d = tempfile::tempdir().unwrap();
    nimt(d.path())
        .args(["vcs", "init"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Initialized empty nimt repository in"));
    let src = b"const a = 1;\n";
    fs::write(d.path().join("a.ts"), src).unwrap();
    let out = stdout_of(nimt(d.path()).args(["vcs", "commit", "-m", "first"]));
    assert!(predicate::str::is_match(r"^\[[0-9a-f]{12}\] first\n$").unwrap().eval(&out), "{out:?}");
    let log = stdout_of(nimt(d.path()).args(["vcs", "log"]));
    assert_eq!(log.lines().count(), 1);
    assert!(log.trim_end().ends_with("unknown first"), "{log:?}");
    let cat = nimt(d.path()).args(["vcs", "cat", "a.ts"]).assert().success().get_output().stdout.clone();
    assert_eq!(cat, src);
}

#[test]
fn cat_from_subdirectory() {
    let d = tempfile::tempdir().unwrap();
    nimt(d.path()).args(["vcs", "init"]).assert().success();
    fs::create_dir(d.path().join("src")).unwrap();
    fs::write(d.path().join("src/x.ts"), b"let x = 2;\n").unwrap();
    nimt(d.path()).args(["vcs", "commit", "-m", "x"]).assert().success();
    nimt(&d.path().join("src"))
        .args(["vcs", "cat", "x.ts"])
        .assert()
        .success()
        .stdout("let x = 2;\n");
}

#[test]
fn cat_old_rev() {
    let d = tempfile::tempdir().unwrap();
    nimt(d.path()).args(["vcs", "init"]).assert().success();
    fs::write(d.path().join("a.ts"), b"let a = 1;\n").unwrap();
    let out = stdout_of(nimt(d.path()).args(["vcs", "commit", "-m", "one"]));
    let short = out.trim_start_matches('[').split(']').next().unwrap().to_string();
    fs::write(d.path().join("a.ts"), b"let a = 2;\n").unwrap();
    nimt(d.path()).args(["vcs", "commit", "-m", "two"]).assert().success();
    nimt(d.path())
        .args(["vcs", "cat", "--rev", &short, "a.ts"])
        .assert()
        .success()
        .stdout("let a = 1;\n");
    nimt(d.path()).args(["vcs", "cat", "a.ts"]).assert().success().stdout("let a = 2;\n");
}

#[test]
fn author_from_env() {
    let d = tempfile::tempdir().unwrap();
    nimt(d.path()).args(["vcs", "init"]).assert().success();
    fs::write(d.path().join("a.ts"), b"let a = 1;\n").unwrap();
    nimt(d.path()).env("NIMT_AUTHOR", "pat").args(["vcs", "commit", "-m", "m"]).assert().success();
    nimt(d.path()).args(["vcs", "log"]).assert().success().stdout(predicate::str::contains(" pat m"));
}

#[test]
fn nothing_to_commit_fails() {
    let d = tempfile::tempdir().unwrap();
    nimt(d.path()).args(["vcs", "init"]).assert().success();
    fs::write(d.path().join("a.ts"), b"let a = 1;\n").unwrap();
    nimt(d.path()).args(["vcs", "commit", "-m", "m"]).assert().success();
    nimt(d.path())
        .args(["vcs", "commit", "-m", "again"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("nothing to commit"));
}

#[test]
fn not_a_repo_fails() {
    let d = tempfile::tempdir().unwrap();
    nimt(d.path())
        .args(["vcs", "log"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not a nimt repository"));
}

fn repo_with_a(d: &Path) {
    nimt(d).args(["vcs", "init"]).assert().success();
    fs::write(d.join("a.ts"), b"let a = 1;\n").unwrap();
    nimt(d).args(["vcs", "commit", "-m", "a"]).assert().success();
}

#[test]
fn cat_missing_path_fails() {
    let d = tempfile::tempdir().unwrap();
    repo_with_a(d.path());
    nimt(d.path())
        .args(["vcs", "cat", "nope.ts"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("path not found at"));
}

#[test]
fn cat_unknown_rev_fails() {
    let d = tempfile::tempdir().unwrap();
    repo_with_a(d.path());
    nimt(d.path())
        .args(["vcs", "cat", "--rev", "deadbeef", "a.ts"])
        .assert()
        .failure();
}

#[test]
fn cat_parent_relative_path() {
    let d = tempfile::tempdir().unwrap();
    repo_with_a(d.path());
    fs::create_dir(d.path().join("src")).unwrap();
    nimt(&d.path().join("src"))
        .args(["vcs", "cat", "../a.ts"])
        .assert()
        .success()
        .stdout("let a = 1;\n");
}

#[test]
fn diff_shows_rename_with_same_node_id() {
    let d = tempfile::tempdir().unwrap();
    nimt(d.path()).args(["vcs", "init"]).assert().success();
    fs::write(d.path().join("a.ts"), "function greet(n: string) {\n  log(n);\n  return n;\n}\n").unwrap();
    nimt(d.path()).args(["vcs", "commit", "-m", "one"]).assert().success();
    fs::write(d.path().join("a.ts"), "function hello(n: string) {\n  log(n, 1);\n  return n;\n}\n").unwrap();

    // Working copy against HEAD.
    let wc = stdout_of(nimt(d.path()).args(["vcs", "diff"]));
    nimt(d.path()).args(["vcs", "commit", "-m", "two"]).assert().success();
    let out = stdout_of(nimt(d.path()).args(["vcs", "diff", "HEAD~1", "HEAD"]));
    assert_eq!(wc, out, "working-copy diff equals the committed diff");

    let mut lines = out.lines();
    assert_eq!(lines.next(), Some("M a.ts"));
    let rename = lines.next().unwrap();
    let re = predicate::str::is_match(r"^  R function_declaration greet → hello #[0-9a-f]{8}$").unwrap();
    assert!(re.eval(rename), "{out}");
    let update = lines.next().unwrap();
    assert!(update.starts_with("  ~ expression_statement #"), "{out}");
    assert!(update.ends_with(r#""" → ", 1""#), "{out}");
    assert_eq!(lines.next(), None, "{out}");
}

#[test]
fn diff_without_changes_is_empty() {
    let d = tempfile::tempdir().unwrap();
    nimt(d.path()).args(["vcs", "init"]).assert().success();
    fs::write(d.path().join("a.ts"), "let a = 1;\n").unwrap();
    nimt(d.path()).args(["vcs", "commit", "-m", "one"]).assert().success();
    assert_eq!(stdout_of(nimt(d.path()).args(["vcs", "diff"])), "");
}
