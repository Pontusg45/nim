use nimt_editor::conflicts::{block_at, conflict_blocks, resolution, Choice};

const TEXT: &str = "function f() {\n<<<<<<< ours\n  return 10;\n||||||| base\n  return 1;\n=======\n  return 11;\n>>>>>>> theirs\n}\n";

#[test]
fn parses_blocks() {
    let b = conflict_blocks(TEXT);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].line, 1);
    assert_eq!(b[0].ours, "  return 10;\n");
    assert_eq!(b[0].base.as_deref(), Some("  return 1;\n"));
    assert_eq!(b[0].theirs, "  return 11;\n");
    assert_eq!(&TEXT[b[0].range.clone()], &TEXT[15..TEXT.len() - 2]);
    assert_eq!(block_at(&b, 20), Some(0));
    assert_eq!(block_at(&b, 0), None);
}

#[test]
fn resolves_each_choice() {
    let b = &conflict_blocks(TEXT)[0];
    let apply = |c| {
        let mut s = TEXT.to_string();
        s.replace_range(b.range.clone(), &resolution(b, TEXT, c));
        s
    };
    assert_eq!(apply(Choice::Ours), "function f() {\n  return 10;\n}\n");
    assert_eq!(apply(Choice::Theirs), "function f() {\n  return 11;\n}\n");
    assert_eq!(apply(Choice::Both), "function f() {\n  return 10;\n  return 11;\n}\n");
    assert_eq!(apply(Choice::Base), "function f() {\n  return 1;\n}\n");
}

#[test]
fn empty_side_and_no_base_and_eof() {
    let t = "a\n<<<<<<< ours\n=======\nx\n>>>>>>> theirs";
    let b = conflict_blocks(t);
    assert_eq!(b.len(), 1);
    assert_eq!((b[0].ours.as_str(), b[0].base.as_deref(), b[0].theirs.as_str()), ("", None, "x\n"));
    let mut s = t.to_string();
    s.replace_range(b[0].range.clone(), &resolution(&b[0], t, Choice::Theirs));
    assert_eq!(s, "a\nx");
}

#[test]
fn incomplete_block_is_ignored() {
    assert!(conflict_blocks("<<<<<<< ours\na\n=======\nb\n").is_empty());
    assert!(conflict_blocks("<<<<<<<< not a marker\n").is_empty());
}
