use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::path::Path;

fn nimt(dir: &Path) -> Command {
    let mut c = Command::cargo_bin("nimt").unwrap();
    // Isolate from the machine's git config (author falls back to user.name).
    c.current_dir(dir).env_remove("NIMT_AUTHOR").env("HOME", dir).env("XDG_CONFIG_HOME", dir).env("GIT_CONFIG_NOSYSTEM", "1");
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
    let log = stdout_of(nimt(d.path()).args(["vcs", "log", "--oneline"]));
    assert_eq!(log.lines().count(), 1);
    assert!(log.trim_end().ends_with("unknown first"), "{log:?}");
    let log = stdout_of(nimt(d.path()).args(["vcs", "log"]));
    assert_eq!(log.lines().nth(1), Some("    1 file · A a.ts"), "{log:?}");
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

/// Commit messages listed by `nimt vcs history`, newest first.
fn history_messages(dir: &Path, args: &[&str]) -> Vec<String> {
    let mut a = vec!["vcs", "history"];
    a.extend_from_slice(args);
    stdout_of(nimt(dir).args(&a))
        .lines()
        .filter(|l| !l.starts_with(' '))
        .map(|l| l.splitn(3, ' ').nth(2).unwrap_or("").to_string())
        .collect()
}

#[test]
fn history_of_method_covers_body_deletes_and_moves() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    nimt(p).args(["vcs", "init"]).assert().success();
    let v1 = "class A {\n  run() {\n    log(1);\n    log(2);\n  }\n  other() {\n    return 0;\n  }\n}\n";
    fs::write(p.join("a.ts"), v1).unwrap();
    commit_as(p, "ann", "one");
    let v2 = v1.replace("    log(2);\n", "");
    fs::write(p.join("a.ts"), &v2).unwrap();
    commit_as(p, "bob", "drop log 2");
    let v3 = v2.replace("return 0;", "return 1;");
    fs::write(p.join("a.ts"), &v3).unwrap();
    commit_as(p, "cy", "touch other");
    let v4 = v3.replace("    log(1);", "      log(1);");
    fs::write(p.join("a.ts"), &v4).unwrap();
    commit_as(p, "dee", "indent");
    fs::write(p.join("a.ts"), "class A {\n  other() {\n    return 1;\n  }\n}\n").unwrap();
    fs::write(p.join("b.ts"), "class B {\n  run() {\n      log(1);\n    log(3);\n  }\n}\n").unwrap();
    commit_as(p, "eve", "move run to B");

    assert_eq!(history_messages(p, &["b.ts", "B.run"]), ["move run to B", "indent", "drop log 2", "one"]);
    assert_eq!(history_messages(p, &["--ignore-format", "b.ts", "B.run"]), ["move run to B", "drop log 2", "one"]);
    assert_eq!(history_messages(p, &["a.ts", "A.other"]), ["touch other", "one"]);
    // `:3` is `log(1);`: its own history; moving the enclosing method is not an edit of it.
    assert_eq!(history_messages(p, &["b.ts", ":3"]), ["indent", "one"]);
    let out = stdout_of(nimt(p).args(["vcs", "history", "b.ts", "B.run"]));
    assert!(out.contains("- expression_statement"), "deleted statement is labelled: {out}");
    assert!(out.contains("in b.ts"), "{out}");
    nimt(p).args(["vcs", "history", "a.ts", "A.nope"]).assert().failure().stderr(predicate::str::contains("no anchor named"));
}

#[test]
fn history_includes_children_of_moved_in_subtree() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    nimt(p).args(["vcs", "init"]).assert().success();
    fs::write(p.join("a.ts"), "function outer() {\n  return 0;\n}\nfunction inner() {\n  const q = 1;\n  return q;\n}\n").unwrap();
    commit_as(p, "ann", "one");
    fs::write(p.join("a.ts"), "function outer() {\n  function inner() {\n    const q = 1;\n    return q;\n  }\n  return 0;\n}\n").unwrap();
    commit_as(p, "bob", "nest inner");
    fs::write(p.join("a.ts"), "function outer() {\n  function inner() {\n    const q = 2;\n    return q;\n  }\n  return 0;\n}\n").unwrap();
    commit_as(p, "cy", "edit q");
    assert_eq!(history_messages(p, &["a.ts", "outer"]), ["edit q", "nest inner", "one"]);
    // Same-name nesting is addressable.
    assert_eq!(history_messages(p, &["a.ts", "outer.inner"]), ["edit q", "nest inner", "one"]);
}

#[test]
fn nested_same_name_and_export_wrapper() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    nimt(p).args(["vcs", "init"]).assert().success();
    fs::write(p.join("a.ts"), "export function f() {\n  function f() {\n    return 1;\n  }\n  return f();\n}\n").unwrap();
    commit_as(p, "ann", "one");
    fs::write(p.join("a.ts"), "export function f() {\n  function f() {\n    return 2;\n  }\n  return f();\n}\n").unwrap();
    commit_as(p, "bob", "inner");
    assert_eq!(history_messages(p, &["a.ts", "f"]), ["inner", "one"]);
    assert_eq!(history_messages(p, &["a.ts", "f.f"]), ["inner", "one"]);
}

#[test]
fn move_into_new_file_with_new_child_and_reparent() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    nimt(p).args(["vcs", "init"]).assert().success();
    let body = "  log(1);\n  log(2);\n  log(3);\n  return 1;\n";
    fs::write(p.join("a.ts"), format!("function mv() {{\n{body}}}\nfunction keep() {{\n  let c = 3;\n}}\n")).unwrap();
    commit_as(p, "ann", "one");
    // `mv` moves to b.ts and gains `z`; `c` moves out of `keep` into `mv`.
    fs::write(p.join("a.ts"), "function keep() {\n}\n").unwrap();
    fs::write(p.join("b.ts"), format!("function mv() {{\n  const z = 5;\n  let c = 3;\n{body}}}\n")).unwrap();
    let diff = stdout_of(nimt(p).args(["vcs", "diff"]));
    assert!(diff.contains("+ lexical_declaration"), "new child of a moved anchor: {diff}");
    assert!(!diff.contains("- lexical_declaration"), "c is moved, not deleted: {diff}");
    assert_eq!(diff.matches("> ").count(), 2, "{diff}");
    commit_as(p, "bob", "move");
    assert_eq!(blame_authors(p, &["b.ts"]), ["ann", "bob", "ann", "ann", "ann", "ann", "ann", "ann"]);
}

#[test]
fn branch_merge_and_blame() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let run = |args: &[&str]| stdout_of(nimt(p).args(args));
    run(&["vcs", "init"]);
    let base = "function f() {\n  return 1;\n}\n\nfunction g() {\n  return 2;\n}\n";
    fs::write(p.join("a.ts"), base).unwrap();
    run(&["vcs", "commit", "-m", "base", "--author", "ann"]);
    run(&["vcs", "bookmark", "main"]);
    run(&["vcs", "bookmark", "topic"]);
    assert!(run(&["vcs", "checkout", "topic"]).starts_with("Now at "));
    fs::write(p.join("a.ts"), base.replace("2;", "20;")).unwrap();
    run(&["vcs", "commit", "-m", "theirs", "--author", "tom"]);
    run(&["vcs", "checkout", "main"]);
    assert_eq!(fs::read_to_string(p.join("a.ts")).unwrap(), base);
    fs::write(p.join("a.ts"), base.replace("1;", "10;")).unwrap();
    run(&["vcs", "commit", "-m", "ours", "--author", "olga"]);
    let list = run(&["vcs", "bookmark"]);
    assert!(list.contains("* main") && list.contains("  topic"), "{list}");

    let out = run(&["vcs", "merge", "topic", "--author", "olga"]);
    assert!(out.ends_with("] Merge topic\n"), "{out}");
    assert_eq!(fs::read_to_string(p.join("a.ts")).unwrap(), base.replace("1;", "10;").replace("2;", "20;"));
    let log = run(&["vcs", "log"]);
    let first = log.lines().next().unwrap();
    assert!(first.contains("[main] (merge ") && first.ends_with("olga Merge topic"), "{log}");

    let blame = run(&["vcs", "blame", "a.ts"]);
    let lines: Vec<&str> = blame.lines().collect();
    assert!(lines[1].contains("olga") && lines[1].ends_with("return 10;"), "{blame}");
    assert!(lines[5].contains("tom") && lines[5].ends_with("return 20;"), "{blame}");
    assert!(lines[0].contains("ann"), "{blame}");

    assert_eq!(run(&["vcs", "merge", "topic"]), "Already up to date\n");
    nimt(p)
        .args(["vcs", "checkout", "topic"])
        .assert()
        .success();
    fs::write(p.join("a.ts"), "let dirty = 1;\n").unwrap();
    nimt(p)
        .args(["vcs", "merge", "main"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("uncommitted changes"));
    fs::write(p.join("a.ts"), base.replace("2;", "20;")).unwrap();
    let ff = run(&["vcs", "merge", "main"]);
    assert!(ff.starts_with("Fast-forward to "), "{ff}");
}

#[test]
fn merge_conflict_status_and_resolve() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let run = |args: &[&str]| stdout_of(nimt(p).args(args));
    run(&["vcs", "init"]);
    fs::write(p.join("a.ts"), "let x = 1;\n").unwrap();
    run(&["vcs", "commit", "-m", "base"]);
    run(&["vcs", "bookmark", "main"]);
    run(&["vcs", "bookmark", "topic"]);
    run(&["vcs", "checkout", "topic"]);
    fs::write(p.join("a.ts"), "let x = 3;\n").unwrap();
    run(&["vcs", "commit", "-m", "t"]);
    run(&["vcs", "checkout", "main"]);
    fs::write(p.join("a.ts"), "let x = 2;\n").unwrap();
    run(&["vcs", "commit", "-m", "o"]);
    let out = run(&["vcs", "merge", "topic"]);
    assert!(out.contains("Conflicts") && out.contains("a.ts: both sides changed the same code"), "{out}");
    let disk = fs::read_to_string(p.join("a.ts")).unwrap();
    assert!(disk.starts_with("<<<<<<< ours\nlet x = 2;\n||||||| base\nlet x = 1;\n=======\nlet x = 3;\n>>>>>>> theirs"), "{disk}");
    assert_eq!(run(&["vcs", "status"]), "On bookmark main\nC a.ts (1 conflict)\n");
    nimt(p)
        .args(["vcs", "commit", "-m", "nothing"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("nothing to commit"));
    fs::write(p.join("a.ts"), disk.replace("let x = 2;", "let x = 4;")).unwrap();
    nimt(p)
        .args(["vcs", "commit", "-m", "half"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("still has conflict markers"));
    fs::write(p.join("a.ts"), "let x = 23;\n").unwrap();
    assert!(run(&["vcs", "status"]).contains("M a.ts (was conflicted; commit to resolve)"));
    run(&["vcs", "commit", "-m", "resolve"]);
    assert_eq!(run(&["vcs", "status"]), "On bookmark main\nWorking copy clean\n");
}

#[test]
fn export_to_git() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("work");
    fs::create_dir(&p).unwrap();
    let run = |args: &[&str]| stdout_of(nimt(&p).args(args));
    run(&["vcs", "init"]);
    fs::write(p.join("a.ts"), "let x = 1;\n").unwrap();
    fs::create_dir(p.join("src")).unwrap();
    fs::write(p.join("src/b.txt"), "b\n").unwrap();
    run(&["vcs", "commit", "-m", "base", "--author", "ann"]);
    run(&["vcs", "bookmark", "main"]);
    run(&["vcs", "bookmark", "topic"]);
    run(&["vcs", "checkout", "topic"]);
    fs::write(p.join("a.ts"), "let x = 3;\n").unwrap();
    run(&["vcs", "commit", "-m", "t"]);
    run(&["vcs", "checkout", "main"]);
    fs::write(p.join("a.ts"), "let x = 2;\n").unwrap();
    run(&["vcs", "commit", "-m", "o"]);
    run(&["vcs", "merge", "topic"]);

    let out = run(&["vcs", "export", "../out.git"]);
    assert!(out.starts_with("Exported 4 change(s) (0 already exported)"), "{out}");
    let git = git2::Repository::open(d.path().join("out.git")).unwrap();
    let main = git.find_reference("refs/heads/main").unwrap().peel_to_commit().unwrap();
    assert_eq!(main.parent_count(), 2);
    assert!(main.message().unwrap().contains("\n\nNimt-Change-Id: "));
    let tree = main.tree().unwrap();
    let a = tree.get_name("a.ts").unwrap().to_object(&git).unwrap().peel_to_blob().unwrap();
    assert!(std::str::from_utf8(a.content()).unwrap().starts_with("<<<<<<< ours\nlet x = 2;\n"));
    let b = tree.get_path(Path::new("src/b.txt")).unwrap().to_object(&git).unwrap().peel_to_blob().unwrap();
    assert_eq!(b.content(), b"b\n");
    assert_eq!(main.author().name(), Some("unknown"));
    let topic = git.find_reference("refs/heads/topic").unwrap().peel_to_commit().unwrap();
    assert_eq!(main.parent_id(1).unwrap(), topic.id());
    assert_eq!(git.head().unwrap().shorthand(), Some("main"));

    // Incremental: nothing new to write.
    fs::write(p.join("a.ts"), "let x = 23;\n").unwrap();
    run(&["vcs", "commit", "-m", "resolve"]);
    let out = run(&["vcs", "export", "../out.git", "-b", "main"]);
    assert!(out.starts_with("Exported 1 change(s) (1 already exported)"), "{out}");
    let main2 = git.find_reference("refs/heads/main").unwrap().peel_to_commit().unwrap();
    assert_eq!(main2.parent_id(0).unwrap(), main.id());
}

#[test]
fn rust_files_are_structural() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let run = |args: &[&str]| stdout_of(nimt(p).args(args));
    run(&["vcs", "init"]);
    let src = "/// Adds.\n#[inline]\nfn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n\nfn other() {}\n";
    fs::write(p.join("lib.rs"), src).unwrap();
    run(&["vcs", "commit", "-m", "one", "--author", "ann"]);
    fs::write(p.join("lib.rs"), src.replace("a + b", "a - b").replace("fn other", "fn renamed_other")).unwrap();
    let diff = run(&["vcs", "diff"]);
    assert!(diff.contains("~ ") && diff.contains("\"+\" → \"-\""), "{diff}");
    assert!(diff.contains("R function_item other → renamed_other"), "{diff}");
    run(&["vcs", "commit", "-m", "two", "--author", "bob"]);
    let blame = run(&["vcs", "blame", "lib.rs"]);
    let lines: Vec<&str> = blame.lines().collect();
    assert!(lines[0].contains("ann") && lines[1].contains("ann"), "{blame}");
    assert!(lines[3].contains("bob"), "{blame}");
    let hist = run(&["vcs", "history", "lib.rs", "add"]);
    assert_eq!(hist.lines().filter(|l| !l.starts_with(' ')).count(), 2, "{hist}");
}

fn git_commit(git: &git2::Repository, files: &[(&str, &str)], parents: &[git2::Oid], msg: &str, refname: Option<&str>) -> git2::Oid {
    let mut tb = git.treebuilder(None).unwrap();
    let mut sub: std::collections::BTreeMap<&str, Vec<(&str, &str)>> = Default::default();
    for (p, c) in files {
        match p.split_once('/') {
            Some((d, rest)) => sub.entry(d).or_default().push((rest, c)),
            None => {
                tb.insert(p, git.blob(c.as_bytes()).unwrap(), 0o100644).unwrap();
            }
        }
    }
    for (d, fs_) in sub {
        let mut b = git.treebuilder(None).unwrap();
        for (p, c) in fs_ {
            b.insert(p, git.blob(c.as_bytes()).unwrap(), if p.ends_with(".sh") { 0o100755 } else { 0o100644 }).unwrap();
        }
        tb.insert(d, b.write().unwrap(), 0o040000).unwrap();
    }
    let tree = git.find_tree(tb.write().unwrap()).unwrap();
    let sig = git2::Signature::new("ann", "ann@example.com", &git2::Time::new(1_700_000_000 + parents.len() as i64, 0)).unwrap();
    let ps: Vec<git2::Commit> = parents.iter().map(|p| git.find_commit(*p).unwrap()).collect();
    let pr: Vec<&git2::Commit> = ps.iter().collect();
    git.commit(refname, &sig, &sig, msg, &tree, &pr).unwrap()
}

#[test]
fn import_from_git_and_round_trip() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    let git = git2::Repository::init(&src).unwrap();
    let base = "function f() {\n  return 1;\n}\n\nfunction g() {\n  return 2;\n}\n";
    let c1 = git_commit(&git, &[("a.ts", base), ("bin/run.sh", "echo hi\n"), ("README.md", "hi\n")], &[], "base", None);
    let c2 = git_commit(&git, &[("a.ts", &base.replace("1;", "10;")), ("bin/run.sh", "echo hi\n"), ("README.md", "hi\n")], &[c1], "ours", None);
    let c3 = git_commit(&git, &[("a.ts", &base.replace("2;", "20;")), ("bin/run.sh", "echo hi\n"), ("README.md", "hi\nthere\n")], &[c1], "theirs", None);
    let merged = base.replace("1;", "10;").replace("2;", "20;");
    let c4 = git_commit(&git, &[("a.ts", &merged), ("bin/run.sh", "echo hi\n"), ("README.md", "hi\nthere\n")], &[c2, c3], "merge", None);
    git.reference("refs/heads/main", c4, true, "t").unwrap();
    git.set_head("refs/heads/main").unwrap();

    let work = d.path().join("work");
    fs::create_dir(&work).unwrap();
    let run = |args: &[&str]| stdout_of(nimt(&work).args(args));
    run(&["vcs", "init"]);
    let out = run(&["vcs", "import", "../src"]);
    assert!(out.starts_with("Imported 4 commit(s) (0 already imported)"), "{out}");
    assert!(out.contains("main -> "), "{out}");
    // Re-import: nothing new.
    let out = run(&["vcs", "import", "../src"]);
    assert!(out.starts_with("Imported 0 commit(s) (4 already imported)"), "{out}");

    // Blame through the imported merge: g's statement comes from "theirs".
    run(&["vcs", "checkout", "main"]);
    assert_eq!(fs::read_to_string(work.join("a.ts")).unwrap(), merged);
    let blame = run(&["vcs", "blame", "a.ts"]);
    let lines: Vec<&str> = blame.lines().collect();
    let theirs_short = {
        let log = fs::read_to_string(work.join(".nimt/git-import")).unwrap();
        let line = log.lines().find(|l| l.starts_with(&c3.to_string())).unwrap().to_string();
        line.split_whitespace().nth(1).unwrap()[..12].to_string()
    };
    assert!(lines[5].starts_with(&theirs_short), "{blame}");

    // Export and compare trees commit by commit.
    run(&["vcs", "export", "../out.git"]);
    let out = git2::Repository::open(d.path().join("out.git")).unwrap();
    let main = out.find_reference("refs/heads/main").unwrap().peel_to_commit().unwrap();
    assert_eq!(main.tree_id(), git.find_commit(c4).unwrap().tree_id());
    assert_eq!(main.parent(1).unwrap().tree_id(), git.find_commit(c3).unwrap().tree_id());
    assert_eq!(main.parent(0).unwrap().parent(0).unwrap().tree_id(), git.find_commit(c1).unwrap().tree_id());
    // Export → import again strips the trailer: same messages.
    assert_eq!(main.message().unwrap().lines().next(), Some("merge"));
}

#[test]
fn import_max_count() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    let git = git2::Repository::init(&src).unwrap();
    let mut prev = vec![];
    for i in 0..5 {
        let c = git_commit(&git, &[("a.ts", &format!("let x = {i};\n"))], &prev, &format!("c{i}"), None);
        prev = vec![c];
    }
    git.reference("refs/heads/main", prev[0], true, "t").unwrap();
    git.set_head("refs/heads/main").unwrap();
    let work = d.path().join("work");
    fs::create_dir(&work).unwrap();
    stdout_of(nimt(&work).args(["vcs", "init"]));
    let out = stdout_of(nimt(&work).args(["vcs", "import", "../src", "-n", "3"]));
    assert!(out.starts_with("Imported 3 commit(s)"), "{out}");
    assert!(out.contains("main -> ") && out.contains("(partial: 2 commit(s) not imported)"), "{out}");
    let out = stdout_of(nimt(&work).args(["vcs", "import", "../src"]));
    assert!(out.starts_with("Imported 2 commit(s) (3 already imported)"), "{out}");
}

#[test]
fn author_from_config() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    stdout_of(nimt(p).args(["vcs", "init"]));
    stdout_of(nimt(p).args(["vcs", "config", "user.name", "Robin"]));
    assert_eq!(stdout_of(nimt(p).args(["vcs", "config", "user.name"])), "Robin\n");
    fs::write(p.join("a.ts"), "let x = 1;\n").unwrap();
    stdout_of(nimt(p).args(["vcs", "commit", "-m", "one"]));
    assert!(stdout_of(nimt(p).args(["vcs", "log"])).contains("Robin one"));
    stdout_of(nimt(p).args(["vcs", "config", "user.name", "--unset"]));
    nimt(p).args(["vcs", "config", "user.name"]).assert().failure();
}

#[test]
fn log_limit_all_and_dates() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let run = |args: &[&str]| stdout_of(nimt(p).args(args));
    run(&["vcs", "init"]);
    for i in 0..3 {
        fs::write(p.join("a.ts"), format!("let x = {i};\n")).unwrap();
        run(&["vcs", "commit", "-m", &format!("c{i}")]);
    }
    run(&["vcs", "bookmark", "main"]);
    run(&["vcs", "bookmark", "side", "--rev", "HEAD~2"]);
    run(&["vcs", "checkout", "side"]);
    fs::write(p.join("b.ts"), "let y = 1;\n").unwrap();
    run(&["vcs", "commit", "-m", "side"]);
    let log = run(&["vcs", "log", "--oneline", "-n", "1"]);
    assert_eq!(log.lines().count(), 1);
    assert!(predicate::str::is_match(r"^[0-9a-f]{12} \d{4}-\d{2}-\d{2} \[side\] unknown side\n$").unwrap().eval(&log), "{log:?}");
    let all = run(&["vcs", "log", "--oneline", "--all"]);
    assert_eq!(all.lines().count(), 4, "{all}");
    run(&["vcs", "bookmark", "main", "-d"]);
    let stats = run(&["vcs", "stats"]);
    assert!(stats.starts_with("changes: 4 stored, 2 reachable"), "{stats}");
}

#[test]
fn show_a_change() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let run = |args: &[&str]| stdout_of(nimt(p).args(args));
    run(&["vcs", "init"]);
    fs::write(p.join("a.ts"), "function f() {\n  return 1;\n}\n").unwrap();
    run(&["vcs", "commit", "-m", "first", "--author", "ann"]);
    let root = run(&["vcs", "show"]);
    assert!(root.contains("author  ann") && root.contains("    first") && root.contains("A a.ts"), "{root}");
    fs::write(p.join("a.ts"), "function f() {\n  return 2;\n}\n").unwrap();
    run(&["vcs", "commit", "-m", "second\n\nbody", "--author", "bob"]);
    let out = run(&["vcs", "show", "HEAD"]);
    assert!(out.contains("parents ") && out.contains("    second") && out.contains("    body"), "{out}");
    assert!(out.contains("M a.ts") && out.contains("return_statement"), "{out}");
    assert!(out.contains("summary 1 file · ~fn f\n"), "{out}");
    let log = run(&["vcs", "log", "-n", "1"]);
    assert_eq!(log.lines().nth(1), Some("    1 file · ~fn f"), "{log}");
    let stat = run(&["vcs", "show", "--stat"]);
    assert!(stat.contains("M a.ts (1 edit(s))"), "{stat}");
}

#[test]
fn path_filters_for_diff_status_log() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let run = |args: &[&str]| stdout_of(nimt(p).args(args));
    run(&["vcs", "init"]);
    fs::create_dir_all(p.join("api")).unwrap();
    fs::create_dir_all(p.join("web")).unwrap();
    fs::write(p.join("api/a.ts"), "let a = 1;\n").unwrap();
    fs::write(p.join("web/w.ts"), "let w = 1;\n").unwrap();
    run(&["vcs", "commit", "-m", "base"]);
    fs::write(p.join("api/a.ts"), "let a = 2;\n").unwrap();
    run(&["vcs", "commit", "-m", "api change"]);
    fs::write(p.join("web/w.ts"), "let w = 2;\n").unwrap();
    fs::write(p.join("api/a.ts"), "let a = 3;\n").unwrap();
    let st = run(&["vcs", "status", "web"]);
    assert!(st.contains("M web/w.ts") && !st.contains("api/a.ts"), "{st}");
    let diff = run(&["vcs", "diff", "--", "api"]);
    assert!(diff.contains("M api/a.ts") && !diff.contains("web/"), "{diff}");
    run(&["vcs", "commit", "-m", "both"]);
    let log = run(&["vcs", "log", "--oneline", "--", "web"]);
    let msgs: Vec<&str> = log.lines().map(|l| l.rsplit(' ').next().unwrap()).collect();
    assert_eq!(msgs, ["both", "base"], "{log}");
}

#[test]
fn javascript_is_structural_in_vcs() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    nimt(p).args(["vcs", "init"]).assert().success();
    let f = "function greet(n) {\n  log(n);\n  return n;\n}\nexport const el = <b>{greet(1)}</b>;\n";
    fs::write(p.join("a.jsx"), f).unwrap();
    commit_as(p, "ann", "one");
    fs::write(p.join("a.jsx"), f.replace("greet(n)", "hello(n)").replace("log(n);", "log(n, 1);")).unwrap();
    let out = stdout_of(nimt(p).args(["vcs", "diff"]));
    assert!(out.starts_with("M a.jsx"), "{out}");
    assert!(out.contains("function_declaration greet → hello"), "{out}");
    commit_as(p, "bob", "edit");
    assert_eq!(blame_authors(p, &["a.jsx"]), ["bob", "bob", "ann", "bob", "ann"]);
    assert_eq!(stdout_of(nimt(p).args(["vcs", "cat", "a.jsx"])), f.replace("greet(n)", "hello(n)").replace("log(n);", "log(n, 1);"));
}
