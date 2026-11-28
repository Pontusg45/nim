use nimt_editor::history_panel::{HistorySource, HistoryState};
use nimt_store::{HistoryOptions, Repo};
use std::fs;

#[test]
fn history_for_anchor_under_cursor() {
    let d = tempfile::tempdir().unwrap();
    let repo = Repo::init(d.path()).unwrap();
    let file = d.path().join("a.ts");
    fs::write(&file, "function f() {\n  return 1;\n}\n").unwrap();
    repo.commit("one", "ann").unwrap();
    fs::write(&file, "function f() {\n  return 2;\n}\n").unwrap();
    repo.commit("two", "bob").unwrap();

    let mut src = HistorySource::open(&file).expect("in repo");
    // Unsaved edit: a new statement plus the existing ones.
    let text = "function f() {\n  log();\n  return 2;\n}\n";
    src.set_text(text);
    let opts = HistoryOptions::default();

    match src.at(text.find("return").unwrap(), opts) {
        HistoryState::Anchor { label, rows } => {
            assert!(label.starts_with("return_statement"), "{label}");
            let msgs: Vec<&str> = rows.iter().map(|r| r.message.as_str()).collect();
            assert_eq!(msgs, ["two", "one"]);
            assert_eq!(rows[0].author, "bob");
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(src.at(text.find("log").unwrap(), opts), HistoryState::Uncommitted { .. }));
    match src.at(0, opts) {
        HistoryState::Anchor { rows, .. } => assert_eq!(rows.len(), 2, "f's history includes its body"),
        other => panic!("{other:?}"),
    }
    // Right after f's closing brace still points at f.
    match src.at(text.rfind('}').unwrap() + 1, opts) {
        HistoryState::Anchor { label, .. } => assert!(label.starts_with("function_declaration"), "{label}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(src.at(text.len(), opts), HistoryState::NoAnchor);
}

#[test]
fn outside_repo_is_none() {
    let d = tempfile::tempdir().unwrap();
    assert!(HistorySource::open(&d.path().join("a.ts")).is_none());
}
