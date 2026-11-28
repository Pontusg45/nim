use nimt_editor::buffer::{Buffer, Eol};
use nimt_editor::editing::*;
use tree_sitter::Parser;

fn apply(text: &str, te: &TextEdit) -> String {
    let mut s = text.to_string();
    s.replace_range(te.range.clone(), &te.text);
    s
}

#[test]
fn detect_units() {
    assert_eq!(detect_indent("a\n    b\n        c\n    d\n"), IndentUnit::Spaces(4));
    assert_eq!(detect_indent("a\n  b\n    c\n"), IndentUnit::Spaces(2));
    assert_eq!(detect_indent("a\n\tb\n\t\tc\n"), IndentUnit::Tab);
    assert_eq!(detect_indent("a\nb\n"), IndentUnit::Spaces(2));
}

#[test]
fn enter_indents() {
    let u = IndentUnit::Spaces(2);
    assert_eq!(enter_insert("  foo", None, u), ("\n  ".to_string(), 3));
    assert_eq!(enter_insert("  if (x) {", None, u).0, "\n    ");
    assert_eq!(enter_insert("x =>", None, u).0, "\n  ");
    assert_eq!(enter_insert("case 1:", None, u).0, "\n  ");
    assert_eq!(enter_insert("// note:", None, u).0, "\n");
    let (t, c) = enter_insert("{", Some('}'), u);
    assert_eq!(t, "\n  \n");
    assert_eq!(c, 3);
    assert_eq!(enter_insert("\tx {", None, IndentUnit::Tab).0, "\n\t\t");
}

#[test]
fn close_brace_dedents() {
    assert_eq!(close_brace_indent("    ", IndentUnit::Spaces(2)).as_deref(), Some("  "));
    assert_eq!(close_brace_indent("\t\t", IndentUnit::Tab).as_deref(), Some("\t"));
    assert_eq!(close_brace_indent("  x", IndentUnit::Spaces(2)), None);
    assert_eq!(close_brace_indent("", IndentUnit::Spaces(2)), None);
}

#[test]
fn tab_aligns() {
    assert_eq!(tab_insert("a", IndentUnit::Spaces(4)), "   ");
    assert_eq!(tab_insert("", IndentUnit::Spaces(2)), "  ");
}

#[test]
fn indent_dedent_multiline() {
    let t = "a\n\nb\nc";
    let te = indent_lines(t, 0, 5, IndentUnit::Spaces(2)).unwrap();
    assert_eq!(apply(t, &te), "  a\n\n  b\nc");
    assert_eq!((te.anchor, te.cursor), (0, 9));
    let t2 = "  a\n    b\nc";
    let te = dedent_lines(t2, 0, t2.len(), IndentUnit::Spaces(2)).unwrap();
    assert_eq!(apply(t2, &te), "a\n  b\nc");
    // no selection: current line
    let te = dedent_lines(t2, 6, 6, IndentUnit::Spaces(2)).unwrap();
    assert_eq!(apply(t2, &te), "  a\n  b\nc");
    assert!(dedent_lines("a", 0, 0, IndentUnit::Spaces(2)).is_none());
    // selection ending at column 0 excludes the last line
    let te = indent_lines("a\nb\n", 0, 2, IndentUnit::Spaces(2)).unwrap();
    assert_eq!(apply("a\nb\n", &te), "  a\nb\n");
}

#[test]
fn comment_toggle() {
    let t = "  a\n\n    b\n";
    let te = toggle_comment(t, 0, 10, "//").unwrap();
    assert_eq!(apply(t, &te), "  // a\n\n  //   b\n");
    assert_eq!(te.anchor, 0);
    let t2 = apply(t, &te);
    let te2 = toggle_comment(&t2, te.anchor, te.cursor, "//").unwrap();
    assert_eq!(apply(&t2, &te2), t);
    assert_eq!((te2.anchor, te2.cursor), (0, 10));
    // mixed: comments the rest
    let m = "// a\nb";
    let te = toggle_comment(m, 0, m.len(), "//").unwrap();
    assert_eq!(apply(m, &te), "// // a\n// b");
    assert!(toggle_comment("\n\n", 0, 1, "//").is_none());
    // cursor only
    let te = toggle_comment("ab", 1, 1, "//").unwrap();
    assert_eq!(apply("ab", &te), "// ab");
    assert_eq!(te.cursor, 4);
}

#[test]
fn pairs() {
    use PairAction::{Insert, StepOver};
    const NO: PairAction = PairAction::None;
    assert_eq!(pair_action('(', None, None, true), Insert(')'));
    assert_eq!(pair_action('(', None, Some('x'), true), NO);
    assert_eq!(pair_action('(', Some('f'), Some(' '), true), Insert(')'));
    assert_eq!(pair_action(')', None, Some(')'), true), StepOver);
    assert_eq!(pair_action(')', None, Some('x'), true), NO);
    assert_eq!(pair_action('"', Some(' '), None, true), Insert('"'));
    assert_eq!(pair_action('"', Some('a'), Some('"'), true), StepOver);
    assert_eq!(pair_action('\'', Some('n'), None, true), NO);
    assert_eq!(pair_action('\'', None, None, false), NO);
    assert_eq!(pair_action('`', None, Some(')'), true), Insert('`'));
    assert!(is_empty_pair(Some('('), Some(')')));
    assert!(is_empty_pair(Some('"'), Some('"')));
    assert!(!is_empty_pair(Some('('), Some(']')));
}

#[test]
fn bracket_matching() {
    let src = "function f(a, (b)) { return [1, g(2)]; }";
    let mut p = Parser::new();
    p.set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()).unwrap();
    let tree = p.parse(src, None).unwrap();
    let open = src.find("(a").unwrap();
    let close = src.find("))").unwrap() + 1;
    assert_eq!(matching_bracket(&tree, src.len(), open), Some((open, close)));
    // just after the closer
    assert_eq!(matching_bracket(&tree, src.len(), close + 1), Some((open, close)));
    let inner_o = src.find("(b").unwrap();
    assert_eq!(matching_bracket(&tree, src.len(), inner_o), Some((inner_o, inner_o + 2)));
    let b_o = src.find('{').unwrap();
    assert_eq!(matching_bracket(&tree, src.len(), b_o), Some((b_o, src.len() - 1)));
    assert_eq!(matching_bracket(&tree, src.len(), 1), None);
    // brackets in strings do not match
    let s2 = "const s = \"(\";";
    let t2 = p.parse(s2, None).unwrap();
    assert_eq!(matching_bracket(&t2, s2.len(), s2.find('(').unwrap()), None);
}

#[test]
fn overlay_splits_runs() {
    let runs = vec![(0..4, 'a'), (6..9, 'b')];
    let out = overlay_runs(runs, 2..7, |s| s.map_or('x', |c| c.to_ascii_uppercase()));
    assert_eq!(out, vec![(0..2, 'a'), (2..4, 'A'), (4..6, 'x'), (6..7, 'B'), (7..9, 'b')]);
    assert_eq!(overlay_runs(Vec::new(), 1..2, |_: Option<&char>| 'z'), vec![(1..2, 'z')]);
}

#[test]
fn drag_extends_by_unit() {
    assert_eq!(extend_by_unit(&(4..8), &(10..12)), (4, 12));
    assert_eq!(extend_by_unit(&(4..8), &(0..2)), (8, 0));
    assert_eq!(extend_by_unit(&(4..8), &(5..6)), (4, 8));
}

#[test]
fn words() {
    let b = Buffer::from_text("foo.bar  baz\nqux");
    assert_eq!(b.word_right(0), 3);
    assert_eq!(b.word_right(3), 4);
    assert_eq!(b.word_right(4), 7);
    assert_eq!(b.word_right(7), 12);
    assert_eq!(b.word_right(12), 13); // over the newline
    assert_eq!(b.word_left(16), 13);
    assert_eq!(b.word_left(13), 12);
    assert_eq!(b.word_left(12), 9);
    assert_eq!(b.word_left(9), 4);
    assert_eq!(b.word_left(4), 3);
    assert_eq!(b.word_left(3), 0);
    assert_eq!(b.word_left(0), 0);
    assert_eq!(b.word_right(16), 16);
    assert_eq!(b.word_at(1), 0..3);
    assert_eq!(b.word_at(3), 3..4);
    assert_eq!(b.word_at(12), 9..12);
    assert_eq!(b.word_at(7), 7..9);
    assert_eq!(b.line_range(2), 0..13);
    assert_eq!(b.line_range(14), 13..16);
    assert_eq!(Buffer::from_text("a\n\nb").word_at(2), 2..2);
}

#[test]
fn smart_home_and_end() {
    let b = Buffer::from_text("  ab\ncd");
    assert_eq!(b.smart_line_start(4), 2);
    assert_eq!(b.smart_line_start(2), 0);
    assert_eq!(b.smart_line_start(0), 2);
    assert_eq!(b.line_end(1), 4);
    assert_eq!(b.line_end(7), 7);
}

#[test]
fn atomic_save_keeps_mode_and_crlf() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.ts");
    std::fs::write(&p, "one\r\ntwo\r\n").unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut b = Buffer::open(&p).unwrap();
    assert_eq!(b.eol(), Eol::Crlf);
    assert_eq!(b.text(), "one\ntwo\n");
    assert_eq!(b.line_count(), 3);
    b.replace(3..3, "!\n");
    b.save().unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), b"one!\r\n\r\ntwo\r\n");
    assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o755);
    let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(names.len(), 1);
    // LF files stay LF
    let q = dir.path().join("b.ts");
    std::fs::write(&q, "a\nb\r\n").unwrap();
    let mut b = Buffer::open(&q).unwrap();
    assert_eq!(b.eol(), Eol::Lf);
    b.save().unwrap();
    assert_eq!(std::fs::read(&q).unwrap(), b"a\nb\r\n");
}

#[test]
fn comment_toggle_with_unicode_leading_space_does_not_panic() {
    let text = "\u{3000}// x\n";
    let _ = nimt_editor::editing::toggle_comment(text, 0, text.len(), "// ");
}
