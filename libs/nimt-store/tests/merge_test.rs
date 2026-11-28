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
    let MergeOutcome::Merged { change: m, .. } = r.merge(&t, "merge topic", "t").unwrap() else { panic!("not merged") };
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
    assert!(matches!(r.merge(&t, "m", "t").unwrap(), MergeOutcome::Merged { .. }));
    assert_eq!(read(d.path(), "notes.txt"), "two\n");
    assert_eq!(read(d.path(), "b.ts"), "export const b = 1;\n");
    assert_eq!(read(d.path(), "a.ts"), BASE.replace("1;", "10;"));
}

#[test]
fn conflicting_edits_are_stored_and_written_as_markers() {
    let (d, r, o, t) = diverged(&[("a.ts", &BASE.replace("1;", "10;"))], &[("a.ts", &BASE.replace("1;", "11;").replace("2;", "20;"))]);
    let MergeOutcome::Merged { change: m, conflicts } = r.merge(&t, "m", "t").unwrap() else { panic!() };
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    assert_eq!(r.change(&m).unwrap().parents, vec![o, t]);
    let disk = read(d.path(), "a.ts");
    let expected = "function f() {\n<<<<<<< ours\n  return 10;\n||||||| base\n  return 1;\n=======\n  return 11;\n>>>>>>> theirs\n}\n\nfunction g() {\n  return 20;\n}\n";
    assert_eq!(disk, expected);
    assert_eq!(r.read_file(Some(m), "a.ts").unwrap().unwrap(), expected.as_bytes());
    assert_eq!(r.read_view(Some(m), "a.ts").unwrap().unwrap(), BASE.replace("1;", "10;").replace("2;", "20;").as_bytes());
    assert_eq!(r.conflicted_files(&m).unwrap().len(), 1);
    // Blame works on the view.
    assert_eq!(r.blame(&m, "a.ts", HistoryOptions::default()).unwrap().len(), 7);

    // Unchanged → nothing to commit; edited with markers → error.
    assert!(matches!(r.commit("x", "t"), Err(Error::NothingToCommit)));
    w(d.path(), "notes.txt", "changed\n");
    let keep = r.commit("unrelated", "t").unwrap();
    assert_eq!(r.conflicted_files(&keep).unwrap().len(), 1, "conflict carried");
    w(d.path(), "a.ts", &expected.replace("return 20;", "return 21;"));
    assert!(matches!(r.commit("x", "t"), Err(Error::UnresolvedConflicts(_))));

    // Resolve: ids of f's statement carry over from the view.
    let resolved = BASE.replace("1;", "11;").replace("2;", "20;");
    w(d.path(), "a.ts", &resolved);
    let fixed = r.commit("resolve", "t").unwrap();
    assert!(r.conflicted_files(&fixed).unwrap().is_empty());
    let before: Vec<_> = r.identities(&m).unwrap()["a.ts"].iter().map(|e| e.id).collect();
    let after: Vec<_> = r.identities(&fixed).unwrap()["a.ts"].iter().map(|e| e.id).collect();
    assert_eq!(before, after);
}

#[test]
fn delete_modify_conflict_markers() {
    let without_g = "function f() {\n  return 1;\n}\n";
    let (d, r, _o, t) = diverged(&[("a.ts", without_g)], &[("a.ts", &BASE.replace("2;", "20;"))]);
    let MergeOutcome::Merged { conflicts, .. } = r.merge(&t, "m", "t").unwrap() else { panic!() };
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    assert_eq!(
        read(d.path(), "a.ts"),
        "function f() {\n  return 1;\n}\n<<<<<<< ours\n||||||| base\nfunction g() {\n  return 2;\n}\n=======\nfunction g() {\n  return 20;\n}\n>>>>>>> theirs\n"
    );
}

#[test]
fn text_files_merge_by_line() {
    let (d, r, _o, t) = diverged(&[("notes.txt", "ONE\ntwo\nthree\n")], &[("notes.txt", "one\ntwo\nTHREE\n")]);
    let MergeOutcome::Merged { conflicts, .. } = r.merge(&t, "m", "t").unwrap() else { panic!() };
    // base "one\n" vs both rewrites: both changed line 1 → one hunk.
    assert_eq!(conflicts, vec!["notes.txt: 1 conflicting hunk".to_string()]);
    assert_eq!(
        read(d.path(), "notes.txt"),
        "<<<<<<< ours\nONE\ntwo\nthree\n||||||| base\none\n=======\none\ntwo\nTHREE\n>>>>>>> theirs\n"
    );
}

#[test]
fn text_files_merge_cleanly_by_line() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "notes.txt", "one\ntwo\nthree\n");
    let base = r.commit("base", "t").unwrap();
    r.set_bookmark("main", &base).unwrap();
    r.set_bookmark("topic", &base).unwrap();
    r.checkout("topic").unwrap();
    w(d.path(), "notes.txt", "one\ntwo\nTHREE\n");
    let t = r.commit("t", "t").unwrap();
    r.checkout("main").unwrap();
    w(d.path(), "notes.txt", "ONE\ntwo\nthree\n");
    r.commit("o", "t").unwrap();
    let MergeOutcome::Merged { conflicts, .. } = r.merge(&t, "m", "t").unwrap() else { panic!() };
    assert!(conflicts.is_empty());
    assert_eq!(read(d.path(), "notes.txt"), "ONE\ntwo\nTHREE\n");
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
    let MergeOutcome::Merged { change: m, .. } = r.merge(&t, "m", "t").unwrap() else { panic!() };
    assert_eq!(r.merge_base(&m, &t).unwrap(), Some(t));
}

#[test]
fn blame_and_history_follow_the_second_parent() {
    let theirs_src = format!("{}\nfunction h() {{\n  return 3;\n}}\n", BASE.replace("2;", "20;"));
    let (_d, r, o, t) = diverged(&[("a.ts", &BASE.replace("1;", "10;"))], &[("a.ts", &theirs_src)]);
    let base = r.change(&o).unwrap().parents[0];
    let MergeOutcome::Merged { change: m, .. } = r.merge(&t, "m", "t").unwrap() else { panic!() };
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

#[test]
fn file_deleted_vs_modified_is_reported() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "a.ts", BASE);
    w(d.path(), "keep.txt", "k\n");
    let base = r.commit("base", "t").unwrap();
    r.set_bookmark("main", &base).unwrap();
    r.set_bookmark("topic", &base).unwrap();
    r.checkout("topic").unwrap();
    fs::remove_file(d.path().join("a.ts")).unwrap();
    let t = r.commit("t", "t").unwrap();
    r.checkout("main").unwrap();
    w(d.path(), "a.ts", &BASE.replace("2;", "20;"));
    r.commit("o", "t").unwrap();
    let MergeOutcome::Merged { change, conflicts } = r.merge(&t, "m", "t").unwrap() else { panic!() };
    assert!(!conflicts.is_empty());
    assert_eq!(r.conflicted_files(&change).unwrap().len(), 1);
}

#[test]
fn binary_conflict_keeps_ours_without_markers() {
    let (d, r, _o, t) = diverged(&[("x.bin", "\0\x02")], &[("x.bin", "\0\x03")]);
    let MergeOutcome::Merged { conflicts, .. } = r.merge(&t, "m", "t").unwrap() else { panic!() };
    assert_eq!(conflicts, vec!["x.bin: binary file changed on both sides; kept ours".to_string()]);
    assert_eq!(fs::read(d.path().join("x.bin")).unwrap(), b"\0\x02");
}

#[test]
fn text_hunk_keeps_blank_lines() {
    let (d, r, _o, t) = diverged(&[("notes.txt", "A\n")], &[("notes.txt", "\nB\n")]);
    r.merge(&t, "m", "t").unwrap();
    assert_eq!(read(d.path(), "notes.txt"), "<<<<<<< ours\nA\n||||||| base\none\n=======\n\nB\n>>>>>>> theirs\n");
}

#[test]
fn checkout_replaces_a_directory_with_a_file_and_cleans_staging() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "a/b.txt", "b\n");
    let one = r.commit("dir", "t").unwrap();
    std::fs::remove_dir_all(d.path().join("a")).unwrap();
    w(d.path(), "a", "now a file\n");
    let two = r.commit("file", "t").unwrap();
    r.checkout(&one.to_string()).unwrap();
    assert_eq!(read(d.path(), "a/b.txt"), "b\n");
    r.checkout(&two.to_string()).unwrap();
    assert_eq!(read(d.path(), "a"), "now a file\n");
    assert!(!d.path().join(".nimt/staging").exists());
}

#[test]
fn checkout_writes_a_stat_cache_that_status_and_commit_trust() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    w(d.path(), "a.ts", BASE);
    w(d.path(), "b.txt", "b\n");
    let one = r.commit("one", "t").unwrap();
    w(d.path(), "a.ts", &BASE.replace("1;", "10;"));
    let two = r.commit("two", "t").unwrap();
    r.checkout(&one.to_string()).unwrap();
    assert!(r.diff(&one, None).unwrap().is_empty(), "clean right after checkout");
    // Edited right away (racy window): the content hash catches it.
    w(d.path(), "a.ts", &BASE.replace("1;", "7;"));
    let ds = r.diff(&one, None).unwrap();
    assert_eq!(ds.iter().map(|x| x.path.as_str()).collect::<Vec<_>>(), ["a.ts"]);
    let three = r.commit("three", "t").unwrap();
    assert_eq!(r.read_file(Some(three), "a.ts").unwrap().unwrap(), BASE.replace("1;", "7;").as_bytes());
    assert_eq!(r.read_file(Some(three), "b.txt").unwrap().unwrap(), b"b\n");
    let _ = two;
}
