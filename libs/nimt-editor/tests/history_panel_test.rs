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
        HistoryState::Anchor { label, rows, .. } => {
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

#[test]
fn move_command_records_an_intent_that_commit_uses() {
    use nimt_core::Language;
    use nimt_editor::commands::{move_anchor, Direction};
    let d = tempfile::tempdir().unwrap();
    let repo = Repo::init(d.path()).unwrap();
    let file = d.path().join("a.ts");
    let text = "function f() {\n  a();\n  b(1);\n}\n";
    fs::write(&file, text).unwrap();
    let base = repo.commit("one", "ann").unwrap();
    let id_b = {
        let fa = repo.anchors(&base, "a.ts").unwrap();
        fa.anchors.iter().find(|a| a.span.0 as usize == text.find("b(1)").unwrap()).unwrap().id
    };

    let mut src = HistorySource::open(&file).unwrap();
    let e = move_anchor(text, Language::TypeScript, text.find("b(1)").unwrap(), Direction::Up).unwrap();
    let (off, kind, locate) = e.intent.clone().unwrap();
    assert!(src.record_intent(text, off, &kind, locate));
    assert_eq!(repo.intents().unwrap().len(), 1);

    let mut out = text.to_string();
    out.replace_range(e.range.clone(), &e.text);
    fs::write(&file, &out).unwrap();
    let next = repo.commit("move", "ann").unwrap();
    let fa = repo.anchors(&next, "a.ts").unwrap();
    let moved = fa.anchors.iter().find(|a| a.span.0 as usize == out.find("b(1)").unwrap()).unwrap();
    assert_eq!(moved.id, id_b);
}

#[test]
fn rename_command_keeps_id_through_a_rewrite() {
    use nimt_core::Language;
    use nimt_editor::commands::{rename_all, rename_target};
    use nimt_store::Locate;
    let d = tempfile::tempdir().unwrap();
    let repo = Repo::init(d.path()).unwrap();
    let file = d.path().join("a.ts");
    let text = "function f(a) {\n  return a + 1;\n}\nf(2);\n";
    fs::write(&file, text).unwrap();
    let base = repo.commit("one", "ann").unwrap();
    let fa = repo.anchors(&base, "a.ts").unwrap();
    let id_f = fa.anchors[fa.resolve("f").unwrap()].id;

    let mut src = HistorySource::open(&file).unwrap();
    let (off, kind) = rename_target(text, Language::TypeScript, text.find("f(2)").unwrap()).unwrap();
    assert!(src.record_intent(text, off, &kind, Locate::Name("g".into())));
    let e = rename_all(text, Language::TypeScript, "f", "g", 0).unwrap();
    let mut out = text.to_string();
    out.replace_range(e.range.clone(), &e.text);
    // ...and rewrite the body completely.
    let out = out.replace("  return a + 1;\n", "  const b = a * 3;\n  log(b);\n  return b - 7;\n");
    fs::write(&file, &out).unwrap();
    let next = repo.commit("rename + rewrite", "ann").unwrap();
    let fa = repo.anchors(&next, "a.ts").unwrap();
    assert_eq!(fa.anchors[fa.resolve("g").unwrap()].id, id_f);
}
