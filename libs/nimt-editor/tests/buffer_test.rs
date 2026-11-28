use nimt_editor::buffer::Buffer;

#[test]
fn replace_and_text() {
    let mut b = Buffer::from_text("hello world");
    b.replace(0..5, "bye");
    assert_eq!(b.text(), "bye world");
    assert_eq!(b.len(), 9);
    assert!(b.is_dirty());
}

#[test]
fn line_col_round_trip_unicode() {
    let b = Buffer::from_text("å\nbcd");
    assert_eq!(b.line_col(3), (1, 0));
    assert_eq!(b.offset_at(1, 2), 5);
    assert_eq!(b.line_count(), 2);
    assert_eq!(b.line(0), "å");
    assert_eq!(b.offset_at(1, 99), 6);
}

#[test]
fn typing_coalesces_into_one_undo() {
    let mut b = Buffer::from_text("");
    b.replace(0..0, "a");
    b.replace(1..1, "b");
    b.replace(2..2, "c");
    assert_eq!(b.text(), "abc");
    assert_eq!(b.undo(), Some(0));
    assert_eq!(b.text(), "");
    assert_eq!(b.undo(), None);
}

#[test]
fn break_group_splits_undo() {
    let mut b = Buffer::from_text("");
    b.replace(0..0, "a");
    b.break_undo_group();
    b.replace(1..1, "b");
    assert_eq!(b.undo(), Some(1));
    assert_eq!(b.text(), "a");
    assert_eq!(b.undo(), Some(0));
    assert_eq!(b.text(), "");
}

#[test]
fn redo_after_undo() {
    let mut b = Buffer::from_text("x");
    b.replace(1..1, "yz");
    b.undo();
    assert_eq!(b.text(), "x");
    assert_eq!(b.redo(), Some(3));
    assert_eq!(b.text(), "xyz");
    assert_eq!(b.redo(), None);
}

#[test]
fn new_edit_clears_redo() {
    let mut b = Buffer::from_text("x");
    b.replace(1..1, "y");
    b.undo();
    b.replace(0..1, "q");
    assert_eq!(b.redo(), None);
    assert_eq!(b.text(), "q");
}

#[test]
fn move_vertical_keeps_goal_column() {
    let b = Buffer::from_text("abcdef\nab\nabcdef");
    let (o1, g1) = b.move_vertical(5, 1, None);
    assert_eq!(b.line_col(o1), (1, 2));
    assert_eq!(g1, 5);
    let (o2, g2) = b.move_vertical(o1, 1, Some(g1));
    assert_eq!(b.line_col(o2), (2, 5));
    assert_eq!(g2, 5);
}

#[test]
fn save_writes_and_clears_dirty() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.ts");
    std::fs::write(&p, "let a;").unwrap();
    let mut b = Buffer::open(&p).unwrap();
    assert_eq!(b.path(), Some(p.as_path()));
    assert!(!b.is_dirty());
    b.replace(6..6, "\n");
    assert!(b.is_dirty());
    b.save().unwrap();
    assert!(!b.is_dirty());
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "let a;\n");
}

#[test]
fn boundaries_respect_multibyte() {
    let b = Buffer::from_text("é");
    assert_eq!(b.next_boundary(0), 2);
    assert_eq!(b.prev_boundary(2), 0);
    assert_eq!(b.next_boundary(2), 2);
}

#[test]
fn undo_of_nonempty_replace_restores_text() {
    let mut b = Buffer::from_text("hello world");
    b.replace(0..5, "bye");
    assert_eq!(b.undo(), Some(5));
    assert_eq!(b.text(), "hello world");
    assert_eq!(b.redo(), Some(3));
    assert_eq!(b.text(), "bye world");
}

#[test]
fn with_path_save_writes_file() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("new.ts");
    let mut b = Buffer::from_text("let a;").with_path(&p);
    b.replace(6..6, "\n");
    b.save().unwrap();
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "let a;\n");
    assert!(!b.is_dirty());
}

#[test]
fn slice_multibyte_and_clamped() {
    let b = Buffer::from_text("aå€b\nxy");
    assert_eq!(b.slice(1..3), "å");
    assert_eq!(b.slice(0..b.len()), b.text());
    assert_eq!(b.slice(3..100), "€b\nxy");
    assert_eq!(b.slice(6..6), "");
}

#[test]
fn point_multibyte_and_crlf() {
    let b = Buffer::from_text("aå\nb€c");
    assert_eq!(b.point(0), (0, 0));
    assert_eq!(b.point(3), (0, 3)); // before '\n'
    assert_eq!(b.point(4), (1, 0));
    assert_eq!(b.point(8), (1, 4)); // after '€'
    assert_eq!(b.point(999), (1, 5));
    let c = Buffer::from_text("ab\r\ncd\r\n");
    assert_eq!(c.point(2), (0, 2));
    assert_eq!(c.point(4), (1, 0));
    assert_eq!(c.point(6), (1, 2));
    assert_eq!(c.point(8), (2, 0));
}

#[test]
fn replace_many_is_one_undo_record() {
    let mut b = Buffer::from_text("ab\ncd\nef");
    b.replace_many(&[(1..1, "X".into()), (4..4, "X".into()), (7..7, "X".into())]);
    assert_eq!(b.text(), "aXb\ncXd\neXf");
    assert_eq!(b.undo_all(), Some(vec![1, 4, 7]));
    assert_eq!(b.text(), "ab\ncd\nef");
    assert_eq!(b.undo_all(), None);
    assert_eq!(b.redo_all(), Some(vec![2, 6, 10]));
    assert_eq!(b.text(), "aXb\ncXd\neXf");
}

#[test]
fn replace_many_replacements_and_deletes_round_trip() {
    let mut b = Buffer::from_text("foo bar foo");
    b.replace_many(&[(0..3, "x".into()), (4..7, String::new()), (8..11, "yyyy".into())]);
    assert_eq!(b.text(), "x  yyyy");
    b.undo_all();
    assert_eq!(b.text(), "foo bar foo");
    b.redo_all();
    assert_eq!(b.text(), "x  yyyy");
}

#[test]
fn multi_typing_coalesces() {
    let mut b = Buffer::from_text("a\nb");
    b.replace_many(&[(1..1, "x".into()), (3..3, "x".into())]);
    // Next keystroke: carets are now at 2 and 5.
    b.replace_many(&[(2..2, "y".into()), (5..5, "y".into())]);
    assert_eq!(b.text(), "axy\nbxy");
    assert_eq!(b.undo_all(), Some(vec![1, 3]));
    assert_eq!(b.text(), "a\nb");
    assert_eq!(b.undo_all(), None);
}

#[test]
fn multi_typing_does_not_merge_with_single() {
    let mut b = Buffer::from_text("a\nb");
    b.replace(1..1, "x");
    b.replace_many(&[(2..2, "y".into()), (4..4, "y".into())]);
    assert_eq!(b.undo_all(), Some(vec![2, 4]));
    assert_eq!(b.text(), "ax\nb");
}

#[test]
fn mixed_line_endings_round_trip() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("m.ts");
    let src = "a\r\nb\r\nc\r\nd\n";
    std::fs::write(&p, src).unwrap();
    let mut b = nimt_editor::buffer::Buffer::open(&p).unwrap();
    b.save().unwrap();
    assert_eq!(std::fs::read_to_string(&p).unwrap(), src);
}

#[test]
fn read_only_buffer_rejects_edits() {
    let mut b = nimt_editor::buffer::Buffer::from_text("abc").read_only();
    assert!(b.is_read_only());
    b.replace(0..1, "X");
    b.replace(3..3, "Y");
    assert_eq!(b.text(), "abc");
    assert!(!b.is_dirty());
    assert!(b.undo().is_none());
}
