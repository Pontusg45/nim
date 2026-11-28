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

pub(crate) fn tree(text: &str, lang: Language) -> Option<AnchorTree> {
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

pub(crate) fn span(tree: &AnchorTree, i: usize) -> Range<usize> {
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
    // Refuse a swap that breaks the syntax (e.g. a block's tail expression).
    let mut after = text.to_string();
    after.replace_range(first.start..second.end, &new);
    if error_count(&after, lang) > error_count(text, lang) {
        return None;
    }
    let a = &t.anchors[i];
    Some(CommandEdit {
        range: first.start..second.end,
        text: new,
        cursor: me_start + (offset - me.start).min(me.len()),
        intent: Some((me.start, a.kind.clone(), Locate::Shape(a.shape_hash))),
    })
}

pub(crate) fn error_count(text: &str, lang: Language) -> usize {
    parse(text, lang).map_or(usize::MAX, |ast| {
        ast.nodes.iter().filter(|n| n.flags & nimt_core::format::FLAG_ERROR != 0).count()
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
    // A list item's separator (`a: u32,`) goes with it.
    let rest = text[r.end..line_end].trim_end_matches('\n');
    let rest = rest.trim_start_matches([' ', '\t']).strip_prefix(',').unwrap_or(rest);
    if blank(&text[line_start..r.start]) && blank(rest) {
        r = line_start..line_end;
    }
    Some(CommandEdit { cursor: r.start, range: r, text: String::new(), intent: None })
}

/// Identifier tokens of `text`: byte range and text.
fn identifiers(text: &str, lang: Language) -> Option<Vec<(Range<usize>, String)>> {
    let ast = parse(text, lang).ok()?;
    if !ast.lossless {
        return None;
    }
    let mut out = Vec::new();
    let mut pos = 0;
    for t in &ast.tokens {
        let leading = ast.strings.get(t.leading).unwrap_or("");
        let tok = ast.strings.get(t.text).unwrap_or("");
        pos += leading.len();
        let kind = ast.kind_table.get(t.kind).unwrap_or("");
        // Rust lifetimes (`'a`) hold an identifier too: not a rename target.
        let in_lifetime = ast
            .nodes
            .get(t.owner as usize)
            .and_then(|n| n.parent_idx())
            .and_then(|p| ast.kind_str(&ast.nodes[p as usize]))
            == Some("lifetime");
        if t.named && kind.contains("identifier") && !in_lifetime {
            out.push((pos..pos + tok.len(), tok.to_string()));
        }
        pos += tok.len();
    }
    Some(out)
}

/// The identifier token at (or just before) `offset`.
pub fn identifier_at(text: &str, lang: Language, offset: usize) -> Option<Range<usize>> {
    identifiers(text, lang)?.into_iter().map(|(r, _)| r).find(|r| r.start <= offset && offset <= r.end)
}

/// The declaration a rename of the identifier at `offset` targets: the
/// innermost anchor around it named like it, else the first anchor of that
/// name in the file. Returns its start offset and kind.
pub fn rename_target(text: &str, lang: Language, offset: usize) -> Option<(usize, String)> {
    let r = identifier_at(text, lang, offset)?;
    let name = &text[r];
    let t = tree(text, lang)?;
    let named: Vec<usize> = (0..t.anchors.len()).filter(|&i| t.anchors[i].name.as_deref() == Some(name)).collect();
    let around = named
        .iter()
        .copied()
        .filter(|&i| (t.anchors[i].span.0 as usize) <= offset && offset <= t.anchors[i].span.1 as usize)
        .min_by_key(|&i| t.anchors[i].span.1 - t.anchors[i].span.0);
    let i = around.or_else(|| named.first().copied())?;
    // A wrapper that borrows its child's name (`export function f`) is not
    // the declaration itself: prefer the innermost anchor with the name.
    let i = (0..t.anchors.len())
        .filter(|&j| t.anchors[j].name.as_deref() == Some(name) && t.anchors[j].span.0 >= t.anchors[i].span.0 && t.anchors[j].span.1 <= t.anchors[i].span.1)
        .max_by_key(|&j| t.anchors[j].span.0)
        .unwrap_or(i);
    Some((t.anchors[i].span.0 as usize, t.anchors[i].kind.clone()))
}

/// One edit replacing each of `hits` (sorted, disjoint) with `new`; the
/// cursor shifts by the length changes before it.
pub fn replace_ranges(text: &str, hits: &[Range<usize>], new: &str, cursor: usize) -> Option<CommandEdit> {
    let (first, last) = (hits.first()?.start, hits.last()?.end);
    let mut out = String::new();
    let mut pos = first;
    let mut new_cursor = cursor as isize;
    for r in hits {
        out.push_str(&text[pos..r.start]);
        out.push_str(new);
        if r.end <= cursor {
            new_cursor += new.len() as isize - r.len() as isize;
        }
        pos = r.end;
    }
    out.push_str(&text[pos..last]);
    Some(CommandEdit { range: first..last, text: out, cursor: new_cursor.max(0) as usize, intent: None })
}

/// Scope-aware rename of the identifier at `offset` (see `scope::rename_sites`).
pub fn rename_at(text: &str, lang: Language, offset: usize, new: &str) -> Option<CommandEdit> {
    let hits = crate::scope::rename_sites(text, lang, offset)?;
    replace_ranges(text, &hits, new, offset)
}

/// Rename `old` to `new`. When the identifier at `cursor` is named `old`,
/// scope-aware (only what resolves to the same declaration); otherwise every
/// identifier token `old` in the file, by text.
pub fn rename_all(text: &str, lang: Language, old: &str, new: &str, cursor: usize) -> Option<CommandEdit> {
    if let Some(r) = identifier_at(text, lang, cursor).filter(|r| &text[r.clone()] == old) {
        if let Some(hits) = crate::scope::rename_sites(text, lang, r.start) {
            return replace_ranges(text, &hits, new, cursor);
        }
    }
    let hits: Vec<Range<usize>> = identifiers(text, lang)?.into_iter().filter(|(_, t)| t == old).map(|(r, _)| r).collect();
    replace_ranges(text, &hits, new, cursor)
}
