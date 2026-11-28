//! Structural commands (spec §7.3): move a statement or declaration up or
//! down among its siblings, delete it, rename a declaration (file-local).
//! Each returns one text edit plus what to record as an intent.

use nimt_core::anchor::{anchor_tree, AnchorTree};
use nimt_core::parser::parse;
use nimt_core::Language;
use nimt_store::Locate;
use std::ops::Range;

/// One buffer edit produced by a command.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandEdit {
    pub range: Range<usize>,
    pub text: String,
    /// Cursor after the edit.
    pub cursor: usize,
    /// Intent to record: the anchor acted on (by its start offset in the old
    /// text, to look up its id), its kind, and how to find it after the edit.
    pub intent: Option<(usize, String, Locate)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

fn tree(text: &str, lang: Language) -> Option<AnchorTree> {
    let ast = parse(text, lang).ok()?;
    ast.lossless.then(|| anchor_tree(&ast))
}

/// Innermost anchor whose span contains `offset`.
pub fn anchor_at(tree: &AnchorTree, offset: usize) -> Option<usize> {
    tree.anchors
        .iter()
        .enumerate()
        .filter(|(_, a)| (a.span.0 as usize) <= offset && offset <= a.span.1 as usize)
        .min_by_key(|(_, a)| a.span.1 - a.span.0)
        .map(|(i, _)| i)
}

fn span(tree: &AnchorTree, i: usize) -> Range<usize> {
    let (s, e) = tree.anchors[i].span;
    s as usize..e as usize
}

/// Swap the anchor at `offset` with its previous / next sibling.
pub fn move_anchor(text: &str, lang: Language, offset: usize, dir: Direction) -> Option<CommandEdit> {
    let t = tree(text, lang)?;
    let i = anchor_at(&t, offset)?;
    let siblings = t.children_of(t.anchors[i].parent);
    let k = siblings.iter().position(|&x| x == i)?;
    let j = match dir {
        Direction::Up => siblings.get(k.checked_sub(1)?)?,
        Direction::Down => siblings.get(k + 1)?,
    };
    let (me, other) = (span(&t, i), span(&t, *j));
    let (first, second) = if me.start < other.start { (me.clone(), other.clone()) } else { (other.clone(), me.clone()) };
    let between = &text[first.end..second.start];
    let new = format!("{}{between}{}", &text[second.clone()], &text[first.clone()]);
    // Where `me` lands in the new text.
    let me_start = if me.start < other.start { first.start + second.len() + between.len() } else { first.start };
    let a = &t.anchors[i];
    Some(CommandEdit {
        range: first.start..second.end,
        text: new,
        cursor: me_start + (offset - me.start).min(me.len()),
        intent: Some((me.start, a.kind.clone(), Locate::Shape(a.shape_hash))),
    })
}

/// Delete the anchor at `offset`; whole lines when it has them to itself.
pub fn delete_anchor(text: &str, lang: Language, offset: usize) -> Option<CommandEdit> {
    let t = tree(text, lang)?;
    let i = anchor_at(&t, offset)?;
    let mut r = span(&t, i);
    let line_start = text[..r.start].rfind('\n').map_or(0, |p| p + 1);
    let line_end = text[r.end..].find('\n').map_or(text.len(), |p| r.end + p + 1);
    let blank = |s: &str| s.chars().all(|c| c == ' ' || c == '\t' || c == '\r');
    if blank(&text[line_start..r.start]) && blank(text[r.end..line_end].trim_end_matches('\n')) {
        r = line_start..line_end;
    }
    Some(CommandEdit { cursor: r.start, range: r, text: String::new(), intent: None })
}
