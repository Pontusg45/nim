//! Selection model + buffer together, the way the view drives them.

use nimt_editor::buffer::Buffer;
use nimt_editor::find::find_all;
use nimt_editor::selections::*;

/// Apply one edit per selection to the buffer; the selections afterwards.
fn apply(b: &mut Buffer, sels: &Selections, edits: Vec<MultiEdit>) -> Selections {
    let pairs: Vec<_> = edits.iter().map(|e| (e.range.clone(), e.text.clone())).collect();
    b.replace_many(&pairs);
    Selections::from_parts(final_selections(&edits), sels.primary_index())
}

fn type_text(b: &mut Buffer, sels: &Selections, text: &str) -> Selections {
    let edits = sels.all().iter().map(|s| MultiEdit::insert(s.range(), text)).collect();
    apply(b, sels, edits)
}

fn carets(s: &Selections) -> Vec<usize> {
    s.all().iter().map(|c| c.head).collect()
}

#[test]
fn cmd_d_then_type_replaces_all_and_undo_restores_cursors() {
    let mut b = Buffer::from_text("foo bar foo baz foo");
    let mut sels = Selections::single(Selection::new(0, 3));
    for _ in 0..2 {
        let m = find_all(&b.text(), "foo", true);
        let r = next_occurrence(&m, &sels).unwrap();
        sels = sels.add(Selection::new(r.start, r.end));
    }
    assert_eq!(sels.len(), 3);
    let sels = type_text(&mut b, &sels, "x");
    assert_eq!(b.text(), "x bar x baz x");
    assert_eq!(carets(&sels), vec![1, 7, 13]);
    // Undo: one step, one caret per edit at the end of the restored text.
    let undone = b.undo_all().unwrap();
    assert_eq!(b.text(), "foo bar foo baz foo");
    assert_eq!(undone, vec![3, 11, 19]);
    assert_eq!(b.redo_all().unwrap(), vec![1, 7, 13]);
    assert_eq!(b.text(), "x bar x baz x");
}

#[test]
fn typing_keeps_cursors_and_coalesces() {
    let mut b = Buffer::from_text("a\nb\nc");
    let mut sels = Selections::from_parts(
        vec![Selection::caret(1), Selection::caret(3), Selection::caret(5)],
        0,
    );
    for ch in ["h", "i"] {
        sels = type_text(&mut b, &sels, ch);
    }
    assert_eq!(b.text(), "ahi\nbhi\nchi");
    assert_eq!(carets(&sels), vec![3, 7, 11]);
    b.undo_all();
    assert_eq!(b.text(), "a\nb\nc");
}

#[test]
fn backspace_at_several_cursors() {
    let mut b = Buffer::from_text("ab\ncd\nef");
    let sels = Selections::from_parts(vec![Selection::caret(2), Selection::caret(5), Selection::caret(8)], 1);
    let edits = sels.all().iter().map(|c| MultiEdit::insert(b.prev_boundary(c.head)..c.head, "")).collect();
    let sels = apply(&mut b, &sels, edits);
    assert_eq!(b.text(), "a\nc\ne");
    assert_eq!(carets(&sels), vec![1, 3, 5]);
    assert_eq!(sels.primary_index(), 1);
}

#[test]
fn paste_one_line_per_cursor() {
    let mut b = Buffer::from_text("= ;\n= ;\n= ;");
    let sels = Selections::from_parts(vec![Selection::caret(1), Selection::caret(5), Selection::caret(9)], 0);
    let parts = distribute("a\nb\nc", sels.len());
    let edits = sels.all().iter().zip(&parts).map(|(c, t)| MultiEdit::insert(c.range(), t)).collect();
    apply(&mut b, &sels, edits);
    assert_eq!(b.text(), "=a ;\n=b ;\n=c ;");
}

#[test]
fn select_all_occurrences_then_delete() {
    let mut b = Buffer::from_text("let a = a + a;");
    let m = find_all(&b.text(), "a", true);
    let sels = select_occurrences(&m, &(4..5)).unwrap();
    assert_eq!(sels.len(), 3);
    let edits = sels.all().iter().map(|c| MultiEdit::insert(c.range(), "")).collect();
    let sels = apply(&mut b, &sels, edits);
    assert_eq!(b.text(), "let  =  + ;");
    assert_eq!(carets(&sels), vec![4, 7, 10]);
}

#[test]
fn colliding_cursors_merge_after_edit() {
    let mut b = Buffer::from_text("abcd");
    // Backspace-like delete of 1..2 and 2..3 from carets at 2 and 3 is
    // fine; deleting the span between merges the carets.
    let sels = Selections::from_parts(vec![Selection::new(1, 2), Selection::new(2, 3)], 0);
    let edits = sels.all().iter().map(|c| MultiEdit::insert(c.range(), "")).collect();
    let sels = apply(&mut b, &sels, edits);
    assert_eq!(b.text(), "ad");
    assert_eq!(sels.len(), 1);
}
