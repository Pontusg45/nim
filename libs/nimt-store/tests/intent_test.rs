use nimt_store::*;
use std::fs;
use tempfile::TempDir;

const OLD: &str = "function f(a) {\n  return a + 1;\n}\n";
const NEW: &str = "function g(x, y) {\n  const z = x * y;\n  log(z);\n  return z - 7;\n}\n";

fn id_of(r: &Repo, rev: &Hash, name: &str) -> nimt_diff::anchor::NodeId {
    let fa = r.anchors(rev, "a.ts").unwrap();
    fa.anchors[fa.resolve(name).unwrap()].id
}

fn setup() -> (TempDir, Repo, Hash) {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    fs::write(d.path().join("a.ts"), OLD).unwrap();
    let base = r.commit("base", "t").unwrap();
    (d, r, base)
}

#[test]
fn without_intent_a_rewrite_is_a_new_anchor() {
    let (d, r, base) = setup();
    fs::write(d.path().join("a.ts"), NEW).unwrap();
    let next = r.commit("rewrite", "t").unwrap();
    assert_ne!(id_of(&r, &base, "f"), id_of(&r, &next, "g"));
}

#[test]
fn rename_intent_keeps_the_id() {
    let (d, r, base) = setup();
    let f = id_of(&r, &base, "f");
    r.record_intent(Intent { path: "a.ts".into(), id: f, kind: "function_declaration".into(), locate: Locate::Name("g".into()) })
        .unwrap();
    assert_eq!(r.intents().unwrap().len(), 1);
    fs::write(d.path().join("a.ts"), NEW).unwrap();
    let next = r.commit("rewrite", "t").unwrap();
    assert_eq!(id_of(&r, &next, "g"), f);
    assert!(r.intents().unwrap().is_empty(), "cleared by commit");
    let edits = r.edits(&next).unwrap();
    assert!(edits.files[0].edits.iter().any(|e| matches!(e, nimt_diff::anchor::Edit::Rename { id, .. } if *id == f)), "{edits:?}");
    // History of g now reaches back to f's creation.
    assert_eq!(r.history(&next, f, HistoryOptions::default()).unwrap().len(), 2);
}

#[test]
fn stale_or_ambiguous_intents_are_ignored() {
    let (d, r, base) = setup();
    let f = id_of(&r, &base, "f");
    let intent = Intent { path: "a.ts".into(), id: f, kind: "function_declaration".into(), locate: Locate::Name("g".into()) };
    r.record_intent(intent.clone()).unwrap();
    let saved = fs::read(d.path().join(".nimt/intents")).unwrap();
    // Two candidates named g: ambiguous, so no pin.
    fs::write(d.path().join("a.ts"), format!("{NEW}{}", NEW.replace("log(z)", "warn(z)"))).unwrap();
    let next = r.commit("two", "t").unwrap();
    assert!(r.anchors(&next, "a.ts").unwrap().anchors.iter().all(|a| a.id != f));
    // A log recorded for another HEAD is ignored.
    fs::write(d.path().join(".nimt/intents"), saved).unwrap();
    assert!(r.intents().unwrap().is_empty());
}
