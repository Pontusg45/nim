use nimt_store::*;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

const BASE: &str = "function f() {\n  return 1;\n}\n\nfunction g() {\n  return 2;\n}\n";

fn w(root: &Path, rel: &str, s: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, s).unwrap();
}

fn read(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(rel)).unwrap()
}

/// base → (main: ours edit) and (topic: theirs edit), HEAD on main.
fn diverged(ours: &[(&str, &str)], theirs: &[(&str, &str)]) -> (TempDir, Repo, Hash, Hash) {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "a.ts", BASE);
    w(d.path(), "notes.txt", "one\n");
    let base = r.commit("base", "t").unwrap();
    r.set_bookmark("main", &base).unwrap();
    r.set_bookmark("topic", &base).unwrap();
    r.checkout("topic").unwrap();
    for (p, s) in theirs {
        w(d.path(), p, s);
    }
    let t = r.commit("theirs", "t").unwrap();
    r.checkout("main").unwrap();
    assert_eq!(read(d.path(), "a.ts"), BASE);
    for (p, s) in ours {
        w(d.path(), p, s);
    }
    let o = r.commit("ours", "t").unwrap();
    (d, r, o, t)
}

#[test]
fn bookmarks_follow_commits() {
    let (_d, r, o, t) = diverged(&[("a.ts", &BASE.replace("1;", "10;"))], &[("a.ts", &BASE.replace("2;", "20;"))]);
    assert_eq!(r.bookmark("main").unwrap(), Some(o));
    assert_eq!(r.bookmark("topic").unwrap(), Some(t));
    assert_eq!(r.active_bookmark().unwrap().as_deref(), Some("main"));
    assert_eq!(r.resolve("topic").unwrap(), t);
    // Prefix of a change only reachable from a bookmark.
    assert_eq!(r.resolve(&t.to_string()[..8]).unwrap(), t);
}

#[test]
fn clean_merge_of_different_functions() {
    let (d, r, o, t) = diverged(&[("a.ts", &BASE.replace("1;", "10;"))], &[("a.ts", &BASE.replace("2;", "20;"))]);
    let MergeOutcome::Merged(m) = r.merge(&t, "merge topic", "t").unwrap() else { panic!("not merged") };
    assert_eq!(read(d.path(), "a.ts"), BASE.replace("1;", "10;").replace("2;", "20;"));
    let c = r.change(&m).unwrap();
    assert_eq!(c.parents, vec![o, t]);
    assert_eq!(r.head().unwrap(), Some(m));
    assert_eq!(r.bookmark("main").unwrap(), Some(m));
    // Ids carried from both sides: every anchor of the merge exists on a side.
    let ids = r.identities(&m).unwrap();
    let ours_ids = r.identities(&o).unwrap();
    let ids_m: Vec<_> = ids["a.ts"].iter().map(|e| e.id).collect();
    let ids_o: Vec<_> = ours_ids["a.ts"].iter().map(|e| e.id).collect();
    assert_eq!(ids_m, ids_o);
    // Edits vs first parent: only g's statement.
    let e = r.edits(&m).unwrap();
    assert_eq!(e.files.len(), 1);
    assert_eq!(e.files[0].edits.len(), 1);
}

#[test]
fn merge_takes_one_sided_file_changes_and_new_files() {
    let (d, r, _o, t) = diverged(
        &[("a.ts", &BASE.replace("1;", "10;"))],
        &[("notes.txt", "two\n"), ("b.ts", "export const b = 1;\n")],
    );
    assert!(matches!(r.merge(&t, "m", "t").unwrap(), MergeOutcome::Merged(_)));
    assert_eq!(read(d.path(), "notes.txt"), "two\n");
    assert_eq!(read(d.path(), "b.ts"), "export const b = 1;\n");
    assert_eq!(read(d.path(), "a.ts"), BASE.replace("1;", "10;"));
}

#[test]
fn conflicting_edits_are_refused_for_now() {
    let (d, r, o, t) = diverged(&[("a.ts", &BASE.replace("1;", "10;"))], &[("a.ts", &BASE.replace("1;", "11;"))]);
    assert!(matches!(r.merge(&t, "m", "t"), Err(Error::MergeConflicts(_))));
    assert_eq!(r.head().unwrap(), Some(o));
    assert_eq!(read(d.path(), "a.ts"), BASE.replace("1;", "10;"));
}

#[test]
fn fast_forward_and_up_to_date() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "a.ts", BASE);
    let base = r.commit("base", "t").unwrap();
    r.set_bookmark("main", &base).unwrap();
    w(d.path(), "a.ts", &BASE.replace("1;", "10;"));
    let next = r.commit("next", "t").unwrap();
    r.checkout("main").unwrap();
    assert_eq!(read(d.path(), "a.ts"), BASE);
    assert_eq!(r.merge(&next, "m", "t").unwrap(), MergeOutcome::FastForward(next));
    assert_eq!(read(d.path(), "a.ts"), BASE.replace("1;", "10;"));
    assert_eq!(r.bookmark("main").unwrap(), Some(next));
    assert_eq!(r.merge(&base, "m", "t").unwrap(), MergeOutcome::UpToDate);
}

#[test]
fn dirty_working_copy_blocks_checkout_and_merge() {
    let (d, r, _o, t) = diverged(&[("a.ts", &BASE.replace("1;", "10;"))], &[("a.ts", &BASE.replace("2;", "20;"))]);
    w(d.path(), "a.ts", "let dirty = 1;\n");
    assert!(matches!(r.checkout("topic"), Err(Error::DirtyWorkingCopy)));
    assert!(matches!(r.merge(&t, "m", "t"), Err(Error::DirtyWorkingCopy)));
}

#[test]
fn checkout_removes_and_restores_files() {
    let (d, r, _o, _t) = diverged(&[("notes.txt", "x\n")], &[("dir/new.ts", "let x = 1;\n")]);
    assert!(!d.path().join("dir").exists());
    r.checkout("topic").unwrap();
    assert_eq!(read(d.path(), "dir/new.ts"), "let x = 1;\n");
    r.checkout("main").unwrap();
    assert!(!d.path().join("dir").exists());
}

#[test]
fn merge_base_is_nearest_common_ancestor() {
    let (_d, r, o, t) = diverged(&[("a.ts", &BASE.replace("1;", "10;"))], &[("a.ts", &BASE.replace("2;", "20;"))]);
    let base = r.change(&o).unwrap().parents[0];
    assert_eq!(r.merge_base(&o, &t).unwrap(), Some(base));
    let MergeOutcome::Merged(m) = r.merge(&t, "m", "t").unwrap() else { panic!() };
    assert_eq!(r.merge_base(&m, &t).unwrap(), Some(t));
}

#[test]
fn blame_and_history_follow_the_second_parent() {
    let theirs_src = format!("{}\nfunction h() {{\n  return 3;\n}}\n", BASE.replace("2;", "20;"));
    let (_d, r, o, t) = diverged(&[("a.ts", &BASE.replace("1;", "10;"))], &[("a.ts", &theirs_src)]);
    let base = r.change(&o).unwrap().parents[0];
    let MergeOutcome::Merged(m) = r.merge(&t, "m", "t").unwrap() else { panic!() };
    let opts = HistoryOptions::default();
    let blame: Vec<Option<Hash>> = r.blame(&m, "a.ts", opts).unwrap().into_iter().map(|b| b.change).collect();
    // f(){ / return 10 / } / blank / g(){ / return 20 / } / blank / h(){ / return 3 / }
    assert_eq!(blame[1], Some(o), "{blame:?}");
    assert_eq!(blame[5], Some(t), "{blame:?}");
    assert_eq!(blame[8], Some(t), "{blame:?}");
    assert_eq!(blame[9], Some(t), "{blame:?}");
    assert_eq!(blame[0], Some(base), "{blame:?}");

    let fa = r.anchors(&m, "a.ts").unwrap();
    let g = fa.anchors[fa.resolve("g").unwrap()].id;
    let hist: Vec<Hash> = r.history(&m, g, opts).unwrap().into_iter().map(|e| e.change).collect();
    assert_eq!(hist, vec![t, base]);
    let h = fa.anchors[fa.resolve("h").unwrap()].id;
    let hist: Vec<Hash> = r.history(&m, h, opts).unwrap().into_iter().map(|e| e.change).collect();
    assert_eq!(hist, vec![t]);
    let f = fa.anchors[fa.resolve("f").unwrap()].id;
    let hist: Vec<Hash> = r.history(&m, f, opts).unwrap().into_iter().map(|e| e.change).collect();
    assert_eq!(hist, vec![o, base]);
}
