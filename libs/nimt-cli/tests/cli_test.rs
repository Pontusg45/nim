use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;

fn nimt() -> Command {
    Command::cargo_bin("nimt").unwrap()
}

fn fixture_path(name: &str) -> String {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    root.join("fixtures").join(name).to_str().unwrap().to_string()
}

#[test]
fn parse_creates_ast_file() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("sample.ast");

    nimt()
        .args(["parse", &fixture_path("sample.ts"), "-o", output.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("Parsed"))
        .stdout(predicate::str::contains("nodes"));

    assert!(output.exists());
    assert!(fs::metadata(&output).unwrap().len() > 0);
}

#[test]
fn print_shows_tree() {
    nimt()
        .args(["print", &fixture_path("sample.ts")])
        .assert()
        .success()
        .stdout(predicate::str::contains("program"));
}

#[test]
fn diff_shows_changes() {
    nimt()
        .args(["diff", &fixture_path("sample.ts"), &fixture_path("sample_modified.ts")])
        .assert()
        .success()
        .stdout(predicate::str::is_empty().not());
}

#[test]
fn diff_identical_shows_no_changes() {
    nimt()
        .args(["diff", &fixture_path("sample.ts"), &fixture_path("sample.ts")])
        .assert()
        .success()
        .stdout(predicate::str::contains("No structural changes"));
}

#[test]
fn parse_nonexistent_file_fails() {
    nimt()
        .args(["parse", "nonexistent.ts"])
        .assert()
        .failure();
}

#[test]
fn print_ast_file() {
    let dir = tempfile::tempdir().unwrap();
    let ast_path = dir.path().join("test.ast");

    nimt()
        .args(["parse", &fixture_path("sample.ts"), "-o", ast_path.to_str().unwrap()])
        .assert()
        .success();

    nimt()
        .args(["print", ast_path.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("program"));
}

#[test]
fn search_by_kind() {
    nimt()
        .args(["search", &fixture_path("sample.ts"), "-k", "function_declaration"])
        .assert()
        .success()
        .stdout(predicate::str::contains("function_declaration"))
        .stdout(predicate::str::contains("match"));
}

#[test]
fn search_by_identity() {
    nimt()
        .args(["search", &fixture_path("sample.ts"), "-i", "User"])
        .assert()
        .success()
        .stdout(predicate::str::contains("User"));
}

#[test]
fn search_no_matches() {
    nimt()
        .args(["search", &fixture_path("sample.ts"), "-k", "class_declaration"])
        .assert()
        .success()
        .stdout(predicate::str::contains("No matches"));
}

#[test]
fn no_subcommand_shows_help() {
    nimt()
        .assert()
        .failure()
        .stderr(predicate::str::contains("Usage"));
}

#[test]
fn diff_with_invalid_ref_shows_error() {
    nimt()
        .args(["diff", "nonexistent_ref:src/foo.ts", "HEAD:src/foo.ts"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not found"));
}

#[test]
fn diff_ref_range_with_invalid_ref_shows_error() {
    nimt()
        .args(["diff", "nonexistent..alsononexistent"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not found"));
}

#[test]
fn completions_and_man() {
    let out = Command::cargo_bin("nimt").unwrap().args(["completions", "zsh"]).assert().success().get_output().stdout.clone();
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("#compdef nimt") && out.contains("vcs"), "{}", &out[..out.len().min(200)]);
    let man = Command::cargo_bin("nimt").unwrap().arg("man").assert().success().get_output().stdout.clone();
    assert!(String::from_utf8(man).unwrap().contains(".TH nimt"));
    let v = Command::cargo_bin("nimt").unwrap().arg("--version").assert().success().get_output().stdout.clone();
    assert!(String::from_utf8(v).unwrap().starts_with("nimt 0.1.0 ("));
}
