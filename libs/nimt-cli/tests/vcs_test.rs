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

fn commit_as(dir: &Path, author: &str, msg: &str) -> String {
    let out = stdout_of(nimt(dir).env("NIMT_AUTHOR", author).args(["vcs", "commit", "-m", msg]));
    out.trim_start_matches('[').split(']').next().unwrap().to_string()
}

/// Authors of each blame line.
fn blame_authors(dir: &Path, args: &[&str]) -> Vec<String> {
    let mut a = vec!["vcs", "blame"];
    a.extend_from_slice(args);
    stdout_of(nimt(dir).args(&a))
        .lines()
        .map(|l| l.split_whitespace().nth(1).unwrap_or("").trim_end_matches('│').to_string())
        .collect()
}

#[test]
fn blame_follows_statements_formatting_and_moves() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    nimt(p).args(["vcs", "init"]).assert().success();
    let f = "function f() {\n  let a = 1;\n  return a;\n}\n";
    let g = "function g() {\n  return 2;\n}\n";
    fs::write(p.join("a.ts"), f).unwrap();
    commit_as(p, "ann", "one");
    fs::write(p.join("a.ts"), format!("{f}\n{g}")).unwrap();
    commit_as(p, "bob", "add g");
    let f2 = f.replace("return a;", "return a + 1;");
    fs::write(p.join("a.ts"), format!("{f2}\n{g}")).unwrap();
    commit_as(p, "cy", "edit body");
    let f3 = f2.replace("  let a = 1;", "    let a  =  1;");
    fs::write(p.join("a.ts"), format!("{f3}\n{g}")).unwrap();
    commit_as(p, "dee", "reformat");
    fs::write(p.join("a.ts"), &f3).unwrap();
    fs::write(p.join("b.ts"), g.replace("return 2;", "return 3;")).unwrap();
    commit_as(p, "eve", "move g, edit it");

    assert_eq!(blame_authors(p, &["a.ts"]), ["ann", "dee", "cy", "ann"]);
    assert_eq!(blame_authors(p, &["--ignore-format", "a.ts"]), ["ann", "ann", "cy", "ann"]);
    // g's header is unchanged by the move; its edited statement is eve's.
    assert_eq!(blame_authors(p, &["b.ts"]), ["bob", "eve", "bob"]);
    assert_eq!(blame_authors(p, &["--rev", "HEAD~1", "a.ts"])[4..], ["bob", "bob", "bob", "bob"]);
}

#[test]
fn blame_rejects_text_files() {
    let d = tempfile::tempdir().unwrap();
    nimt(d.path()).args(["vcs", "init"]).assert().success();
    fs::write(d.path().join("notes.txt"), "hi\n").unwrap();
    commit_as(d.path(), "ann", "one");
    nimt(d.path())
        .args(["vcs", "blame", "notes.txt"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not a structural"));
}
