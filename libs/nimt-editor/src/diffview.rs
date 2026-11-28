//! Structural diff view logic: rows aligning an old and a new version of a
//! file, per anchor (insert / delete / update with token highlights / rename /
//! move / format-only), with a line-diff fallback for non-structural files.

use nimt_core::anchor::{AnchorTree, OwnItem};
use nimt_diff::anchor::{Edit, NodeId};
use nimt_store::{working_anchors_from, FileAnchors, FileDiff, FileStatus, Hash, Repo};
use similar::{DiffOp, TextDiff};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// Asks the workspace to open a diff tab for `live`. `from: None, to: None`
/// is the working copy against HEAD; `from: None, to: Some(c)` is change `c`
/// against its first parent.
#[derive(Debug, Clone)]
pub struct DiffRequest {
    pub live: PathBuf,
    pub from: Option<Hash>,
    pub to: Option<Hash>,
}

/// Clicked a line of a diff tab's right column: jump there in the live file.
#[derive(Debug, Clone)]
pub struct OpenLiveAt {
    pub live: PathBuf,
    /// 1-based line in the diff's right-hand text.
    pub line: usize,
    /// Statement the line belongs to (id, line offset within it), for
    /// mapping into a live buffer with unsaved edits.
    pub node: Option<(NodeId, usize)>,
    /// Commit diffs (`to: Some(c)`): open the file as of `c`, not the live buffer.
    pub at: Option<Hash>,
}

/// Right-hand line to jump to for row `ix`: its own right line, else the
/// nearest right-side line (deleted-only rows).
pub fn jump_target(rows: &[Row], ix: usize) -> Option<usize> {
    let right = |i: usize| rows.get(i).and_then(|r| r.right.as_ref()).map(|s| s.line);
    if let Some(l) = right(ix) {
        return Some(l);
    }
    (1..rows.len()).find_map(|d| ix.checked_sub(d).and_then(right).or_else(|| right(ix + d)))
}

/// Line (0-based) of the live text for a clicked right-hand `line`: the
/// statement `node` found in the live anchors (`live` = their anchors and the
/// text they were computed for), else the nearest existing line.
pub fn map_line_to_live(node: Option<(NodeId, usize)>, line: usize, live: Option<(&FileAnchors, &str)>, line_count: usize) -> usize {
    if let (Some((id, delta)), Some((fa, text))) = (node, live) {
        if let Some(a) = fa.anchors.iter().find(|a| a.id == id) {
            let nl = |upto: usize| text.get(..upto.min(text.len())).map_or(0, |t| t.matches('\n').count());
            let (s, e) = (a.span.0 as usize, a.span.1 as usize);
            let first = nl(s);
            let last = nl(e.saturating_sub(1).max(s)).max(first);
            return (first + delta).min(last).min(line_count.saturating_sub(1));
        }
    }
    line.min(line_count.saturating_sub(1))
}

/// `<from>:<to|work>` (a diff tab key) back into its revisions.
pub fn parse_key(key: &str) -> Option<(Hash, Option<Hash>)> {
    let (from, to) = key.split_once(':')?;
    let from = from.parse().ok()?;
    let to = if to == "work" { None } else { Some(to.parse().ok()?) };
    Some((from, to))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Unchanged,
    Updated,
    /// Whitespace/comment-only update.
    Format,
    Inserted,
    Deleted,
    Moved,
}

/// One side of a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    /// 0-based line of that version.
    pub line: usize,
    /// Highlighted byte ranges within the line text.
    pub hl: Vec<Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub left: Option<Side>,
    pub right: Option<Side>,
    pub kind: RowKind,
    pub left_note: Option<String>,
    pub right_note: Option<String>,
}

impl Row {
    fn new(left: Option<usize>, right: Option<usize>, kind: RowKind) -> Row {
        Row {
            left: left.map(|line| Side { line, hl: Vec::new() }),
            right: right.map(|line| Side { line, hl: Vec::new() }),
            kind,
            left_note: None,
            right_note: None,
        }
    }
}

/// A displayed item: a row, or a folded run of unchanged rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Row(usize),
    /// `start` (row index) and number of folded rows.
    Fold { start: usize, len: usize },
}

/// Fold runs of unchanged rows longer than `2 * context + 1`, keeping
/// `context` rows next to changes. Runs starting in `expanded` stay open.
pub fn fold(rows: &[Row], context: usize, expanded: &HashSet<usize>) -> Vec<Item> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        if rows[i].kind != RowKind::Unchanged {
            out.push(Item::Row(i));
            i += 1;
            continue;
        }
        let start = i;
        while i < rows.len() && rows[i].kind == RowKind::Unchanged {
            i += 1;
        }
        let at_top = start == 0;
        let at_end = i == rows.len();
        let head = if at_top { 0 } else { context };
        let tail = if at_end { 0 } else { context };
        let len = i - start;
        if len > head + tail + 1 && !expanded.contains(&(start + head)) {
            (start..start + head).for_each(|r| out.push(Item::Row(r)));
            out.push(Item::Fold { start: start + head, len: len - head - tail });
            (i - tail..i).for_each(|r| out.push(Item::Row(r)));
        } else {
            (start..i).for_each(|r| out.push(Item::Row(r)));
        }
    }
    out
}

// ---- text helpers ----

/// Lines without their terminators, and each line's start offset. Lines end
/// at `\n` only (a trailing `\r` of CRLF is dropped; a lone `\r` stays part
/// of the line). Both the line diff and `Ctx.starts` use exactly this split.
pub fn split_lines(text: &str) -> (Vec<&str>, Vec<usize>) {
    let mut lines = Vec::new();
    let mut starts = Vec::new();
    let mut off = 0;
    for l in text.split_inclusive('\n') {
        starts.push(off);
        off += l.len();
        lines.push(l.strip_suffix('\n').map_or(l, |s| s.strip_suffix('\r').unwrap_or(s)));
    }
    (lines, starts)
}

fn line_of(starts: &[usize], off: usize) -> usize {
    starts.partition_point(|&s| s <= off).saturating_sub(1)
}

/// Byte ranges of an anchor's own non-trivia tokens, in order.
fn token_ranges(text: &str, tree: &AnchorTree, ai: usize) -> Vec<Range<usize>> {
    let a = &tree.anchors[ai];
    let (s, e) = (a.span.0 as usize, (a.span.1 as usize).min(text.len()));
    let mut pos = s;
    let mut out = Vec::new();
    for item in &a.own {
        match item {
            OwnItem::Child(c) => pos = pos.max(tree.anchors[*c].span.1 as usize),
            OwnItem::Token { text: t, trivia, .. } => {
                if t.is_empty() || pos > e || !text.is_char_boundary(pos) {
                    continue;
                }
                if let Some(i) = text[pos..e].find(t.as_str()) {
                    let st = pos + i;
                    pos = st + t.len();
                    if !trivia {
                        out.push(st..pos);
                    }
                }
            }
        }
    }
    out
}

// ---- per-side marks ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Inserted,
    Deleted,
    Moved,
    Format,
    Updated,
}

#[derive(Default)]
struct SideInfo {
    /// Per line.
    marks: Vec<Option<Mark>>,
    notes: HashMap<usize, String>,
    /// Absolute byte ranges to highlight.
    hl: Vec<Range<usize>>,
}

fn parent_label(fa: &FileAnchors, id: NodeId) -> String {
    let Some(i) = fa.anchors.iter().position(|a| a.id == id) else { return "file".into() };
    match fa.anchors[i].parent {
        Some(p) => anchor_label(&fa.anchors[p].kind, fa.anchors[p].name.as_deref()),
        None => "file".into(),
    }
}

fn anchor_label(kind: &str, name: Option<&str>) -> String {
    match name {
        Some(n) => format!("{kind} {n}"),
        None => kind.to_string(),
    }
}

fn first_line_find(text: &str, starts: &[usize], span: (usize, usize), needle: &str) -> Option<Range<usize>> {
    let (s, e) = (span.0.min(text.len()), span.1.min(text.len()));
    let line = line_of(starts, s);
    let line_end = starts.get(line + 1).copied().unwrap_or(text.len()).min(e.max(s));
    let hay = text.get(s..line_end.max(s))?;
    hay.find(needle).map(|i| s + i..s + i + needle.len())
}

struct Ctx<'a> {
    text: &'a str,
    starts: Vec<usize>,
    fa: &'a FileAnchors,
    ix: HashMap<NodeId, usize>,
}

impl<'a> Ctx<'a> {
    fn new(text: &'a str, fa: &'a FileAnchors) -> Ctx<'a> {
        let (_, starts) = split_lines(text);
        let ix = fa.anchors.iter().enumerate().map(|(i, a)| (a.id, i)).collect();
        Ctx { text, starts, fa, ix }
    }
    fn span(&self, i: usize) -> (usize, usize) {
        let s = self.fa.anchors[i].span;
        (s.0 as usize, (s.1 as usize).min(self.text.len()))
    }
    /// Lines covered by anchor `i`.
    fn lines(&self, i: usize) -> Range<usize> {
        let (s, e) = self.span(i);
        let first = line_of(&self.starts, s);
        let last = line_of(&self.starts, e.saturating_sub(1).max(s));
        first..last + 1
    }
}

fn build_side(c: &Ctx, edits: &[&Edit], is_old: bool, fd: &FileDiff, other: &Ctx) -> SideInfo {
    let nlines = c.starts.len();
    let mut info = SideInfo { marks: vec![None; nlines], ..Default::default() };
    // Document order: inner anchors apply after (and override) outer ones.
    let mut todo: Vec<(usize, &Edit)> = edits.iter().filter_map(|e| c.ix.get(&e.id()).map(|&i| (i, *e))).collect();
    todo.sort_by_key(|(i, _)| *i);
    for (i, e) in todo {
        let mark = match e {
            Edit::Insert { .. } if !is_old => Some(Mark::Inserted),
            Edit::Delete { .. } if is_old => Some(Mark::Deleted),
            Edit::Move { .. } => Some(Mark::Moved),
            Edit::Update { trivia_only: true, .. } => Some(Mark::Format),
            Edit::Update { .. } | Edit::Rename { .. } | Edit::Opaque { .. } => Some(Mark::Updated),
            _ => None,
        };
        let lines = c.lines(i);
        if let Some(m) = mark {
            for l in lines.clone() {
                if l < nlines {
                    info.marks[l] = Some(m);
                }
            }
        }
        let first = lines.start;
        match e {
            Edit::Update { tokens, trivia_only: false, .. } => {
                let toks = token_ranges(c.text, &c.fa.tree, i);
                for t in tokens {
                    let r = if is_old { &t.old } else { &t.new };
                    for k in r.start as usize..(r.end as usize).min(toks.len()) {
                        info.hl.push(toks[k].clone());
                    }
                }
            }
            Edit::Update { trivia_only: true, .. } => {
                info.notes.entry(first).or_insert_with(|| "(format)".to_string());
            }
            Edit::Rename { old, new, .. } => {
                let needle = if is_old { old } else { new };
                if let Some(r) = first_line_find(c.text, &c.starts, c.span(i), needle) {
                    info.hl.push(r);
                }
                if !is_old {
                    info.notes.insert(first, format!("renamed {old} \u{2192} {new}"));
                }
            }
            Edit::Move { id, new_path, .. } => {
                let note = if is_old {
                    let to = match new_path {
                        Some(p) => format!("file {p}"),
                        None => parent_label(other.fa, *id),
                    };
                    format!("moved to {to}")
                } else {
                    format!("moved from {}", parent_label(other.fa, *id))
                };
                let _ = fd;
                info.notes.insert(first, note);
            }
            _ => {}
        }
    }
    info
}

fn mark_kind(m: Option<Mark>) -> Option<RowKind> {
    match m? {
        Mark::Inserted => Some(RowKind::Inserted),
        Mark::Deleted => Some(RowKind::Deleted),
        Mark::Moved => Some(RowKind::Moved),
        Mark::Format => Some(RowKind::Format),
        Mark::Updated => Some(RowKind::Updated),
    }
}

/// Clip absolute ranges to line `line` as ranges relative to its start.
fn line_hl(hl: &[Range<usize>], starts: &[usize], line: usize, line_len: usize) -> Vec<Range<usize>> {
    let Some(&s) = starts.get(line) else { return Vec::new() };
    let mut out: Vec<Range<usize>> = hl
        .iter()
        .filter_map(|r| {
            let a = r.start.max(s);
            let b = r.end.min(s + line_len);
            (a < b).then(|| a - s..b - s)
        })
        .collect();
    out.sort_by_key(|r| r.start);
    out
}

/// Rows for a structural diff: a line diff gives the alignment, the anchors'
/// edits give kinds, notes and token highlights.
pub fn align(old: &str, new: &str, old_fa: &FileAnchors, new_fa: &FileAnchors, fd: &FileDiff) -> Vec<Row> {
    let (ol, _) = split_lines(old);
    let (nl, _) = split_lines(new);
    let (oc, nc) = (Ctx::new(old, old_fa), Ctx::new(new, new_fa));
    let edits: Vec<&Edit> = fd.edits.iter().collect();
    let oi = build_side(&oc, &edits, true, fd, &nc);
    let ni = build_side(&nc, &edits, false, fd, &oc);
    let mut rows = Vec::new();
    let diff = TextDiff::configure().diff_slices(&ol, &nl);
    let left_only = |l: usize| {
        let k = match mark_kind(oi.marks.get(l).copied().flatten()) {
            Some(RowKind::Moved) => RowKind::Moved,
            _ => RowKind::Deleted,
        };
        Row::new(Some(l), None, k)
    };
    let right_only = |r: usize| {
        let k = match mark_kind(ni.marks.get(r).copied().flatten()) {
            Some(RowKind::Moved) => RowKind::Moved,
            _ => RowKind::Inserted,
        };
        Row::new(None, Some(r), k)
    };
    for op in diff.ops() {
        match *op {
            DiffOp::Equal { old_index, new_index, len } => {
                for k in 0..len {
                    rows.push(Row::new(Some(old_index + k), Some(new_index + k), RowKind::Unchanged));
                }
            }
            DiffOp::Delete { old_index, old_len, .. } => rows.extend((old_index..old_index + old_len).map(left_only)),
            DiffOp::Insert { new_index, new_len, .. } => rows.extend((new_index..new_index + new_len).map(right_only)),
            DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                let (mut i, mut j) = (old_index, new_index);
                let (ie, je) = (old_index + old_len, new_index + new_len);
                while i < ie && j < je {
                    let (lm, rm) = (oi.marks.get(i).copied().flatten(), ni.marks.get(j).copied().flatten());
                    if matches!(lm, Some(Mark::Deleted | Mark::Moved)) {
                        rows.push(left_only(i));
                        i += 1;
                    } else if matches!(rm, Some(Mark::Inserted | Mark::Moved)) {
                        rows.push(right_only(j));
                        j += 1;
                    } else {
                        let kind = match rm {
                            Some(Mark::Format) => RowKind::Format,
                            _ => RowKind::Updated,
                        };
                        rows.push(Row::new(Some(i), Some(j), kind));
                        i += 1;
                        j += 1;
                    }
                }
                rows.extend((i..ie).map(left_only));
                rows.extend((j..je).map(right_only));
            }
        }
    }
    for r in &mut rows {
        if let Some(s) = &mut r.left {
            s.hl = line_hl(&oi.hl, &oc.starts, s.line, ol.get(s.line).map_or(0, |l| l.len()));
            r.left_note = oi.notes.get(&s.line).cloned();
        }
        if let Some(s) = &mut r.right {
            s.hl = line_hl(&ni.hl, &nc.starts, s.line, nl.get(s.line).map_or(0, |l| l.len()));
            r.right_note = ni.notes.get(&s.line).cloned();
        }
        // A paired row whose text differs but carries no structural mark
        // still counts as updated (already the default).
    }
    rows
}

/// Rows for a plain line diff (non-structural files, added/deleted files).
pub fn line_rows(old: &str, new: &str) -> Vec<Row> {
    let (ol, _) = split_lines(old);
    let (nl, _) = split_lines(new);
    let mut rows = Vec::new();
    for op in TextDiff::configure().diff_slices(&ol, &nl).ops() {
        match *op {
            DiffOp::Equal { old_index, new_index, len } => {
                for k in 0..len {
                    rows.push(Row::new(Some(old_index + k), Some(new_index + k), RowKind::Unchanged));
                }
            }
            DiffOp::Delete { old_index, old_len, .. } => {
                rows.extend((old_index..old_index + old_len).map(|l| Row::new(Some(l), None, RowKind::Deleted)))
            }
            DiffOp::Insert { new_index, new_len, .. } => {
                rows.extend((new_index..new_index + new_len).map(|r| Row::new(None, Some(r), RowKind::Inserted)))
            }
            DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                let n = old_len.min(new_len);
                for k in 0..n {
                    let (a, b) = (ol.get(old_index + k).copied().unwrap_or(""), nl.get(new_index + k).copied().unwrap_or(""));
                    let mut row = Row::new(Some(old_index + k), Some(new_index + k), RowKind::Updated);
                    let (ha, hb) = changed_middle(a, b);
                    row.left.as_mut().unwrap().hl = ha;
                    row.right.as_mut().unwrap().hl = hb;
                    rows.push(row);
                }
                rows.extend((old_index + n..old_index + old_len).map(|l| Row::new(Some(l), None, RowKind::Deleted)));
                rows.extend((new_index + n..new_index + new_len).map(|r| Row::new(None, Some(r), RowKind::Inserted)));
            }
        }
    }
    rows
}

/// Highlights of the part of two lines between their common prefix and suffix.
fn changed_middle(a: &str, b: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let mut p = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    while !(a.is_char_boundary(p) && b.is_char_boundary(p)) {
        p -= 1;
    }
    let max_s = a.len().min(b.len()) - p;
    let mut s = a.bytes().rev().zip(b.bytes().rev()).take(max_s).take_while(|(x, y)| x == y).count();
    while !(a.is_char_boundary(a.len() - s) && b.is_char_boundary(b.len() - s)) {
        s -= 1;
    }
    let r = |l: &str| if p < l.len() - s { vec![p..l.len() - s] } else { Vec::new() };
    (r(a), r(b))
}

// ---- loading ----

/// Everything a diff tab shows.
pub struct DiffData {
    pub live: PathBuf,
    pub title: String,
    pub old: Vec<String>,
    pub new: Vec<String>,
    pub rows: Vec<Row>,
    /// Key for the tab (`<from>:<to|work>`).
    pub key: String,
    pub structural: bool,
    /// Commit diffs: the change shown (jumps open that revision).
    pub to: Option<Hash>,
    /// Per right-hand line: the committed statement it sits in and its line
    /// offset inside it (working-copy structural diffs only).
    pub new_nodes: Vec<Option<(NodeId, usize)>>,
}

fn open_repo(file: &Path) -> Result<(Repo, String), String> {
    let dir = match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let repo = Repo::open(&dir).map_err(|e| e.to_string())?;
    let rel = repo.rel_path(file).map_err(|e| e.to_string())?;
    Ok((repo, rel))
}

/// Resolve a request into concrete revisions: (from, to).
pub fn resolve(repo: &Repo, req: &DiffRequest) -> Result<(Hash, Option<Hash>), String> {
    match (req.from, req.to) {
        (Some(f), t) => Ok((f, t)),
        (None, Some(t)) => {
            let c = repo.change(&t).map_err(|e| e.to_string())?;
            let p = c.parents.first().copied().ok_or_else(|| "no previous change (first commit)".to_string())?;
            Ok((p, Some(t)))
        }
        (None, None) => Ok((repo.head().map_err(|e| e.to_string())?.ok_or("no commits yet")?, None)),
    }
}

/// For each line of `text`: the innermost committed statement at its first
/// non-blank character, with the line's offset inside that statement.
fn line_nodes(text: &str, fa: &FileAnchors, committed: &HashSet<NodeId>) -> Vec<Option<(NodeId, usize)>> {
    let (lines, starts) = split_lines(text);
    lines
        .iter()
        .enumerate()
        .map(|(l, content)| {
            let off = starts[l] + (content.len() - content.trim_start().len());
            let a = &fa.anchors[fa.at_offset(off)?];
            committed.contains(&a.id).then(|| (a.id, l.saturating_sub(line_of(&starts, a.span.0 as usize))))
        })
        .collect()
}

pub fn load(req: &DiffRequest) -> Result<DiffData, String> {
    let (repo, rel) = open_repo(&req.live)?;
    let (from, to) = resolve(&repo, req)?;
    let name = req.live.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| rel.clone());
    let head = repo.head().map_err(|e| e.to_string())?;
    let side = |h: &Hash| if Some(*h) == head { "HEAD".to_string() } else { h.short()[..8].to_string() };
    let mut title = match to {
        None => format!("{name} \u{2194} {}", side(&from)),
        Some(t) => format!("{name} @ {} \u{2194} {}", side(&from), side(&t)),
    };
    if let Some(t) = to {
        if repo.change(&t).map_err(|e| e.to_string())?.parents.len() > 1 {
            title.push_str(" (against first parent)");
        }
    }
    let key = format!("{}:{}", from, to.map_or("work".to_string(), |t| t.to_string()));
    let text = |b: Option<Vec<u8>>| b.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let old_bytes = repo.read_file(Some(from), &rel).map_err(|e| e.to_string())?;
    let new_bytes = match to {
        Some(t) => repo.read_file(Some(t), &rel).map_err(|e| e.to_string())?,
        None => std::fs::read(&req.live).ok(),
    };
    let (old, new) = (text(old_bytes.clone()), text(new_bytes.clone()));
    let fd = repo
        .diff_paths(&from, to.as_ref(), std::slice::from_ref(&rel))
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|f| f.path == rel);
    let mut structural = false;
    let mut new_nodes = Vec::new();
    let rows = match fd {
        Some(fd) if fd.structural && fd.status == FileStatus::Modified => {
            let old_fa = repo.anchors(&from, &rel).ok();
            let new_fa = match (to, &old_fa) {
                (Some(t), _) => repo.anchors(&t, &rel).ok(),
                (None, Some(ofa)) => {
                    let ob = old_bytes.clone().unwrap_or_default();
                    working_anchors_from(&rel, new.as_bytes(), Some(&(ofa.clone(), ob))).ok().map(|(fa, committed)| {
                        new_nodes = line_nodes(&new, &fa, &committed);
                        fa
                    })
                }
                _ => None,
            };
            match (old_fa, new_fa) {
                (Some(o), Some(n)) => {
                    structural = true;
                    align(&old, &new, &o, &n, &fd)
                }
                _ => line_rows(&old, &new),
            }
        }
        _ => line_rows(&old, &new),
    };
    let own = |t: &str| split_lines(t).0.into_iter().map(str::to_string).collect::<Vec<_>>();
    Ok(DiffData { live: req.live.clone(), title, old: own(&old), new: own(&new), rows, key, structural, to, new_nodes })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Commit `a`, then compute the working-copy diff for `b`.
    fn diff(a: &str, b: &str) -> DiffData {
        diff_named("a.rs", a, b)
    }

    fn diff_named(name: &str, a: &str, b: &str) -> DiffData {
        let d = tempfile::tempdir().unwrap();
        Repo::init(d.path()).unwrap();
        let f = d.path().join(name);
        std::fs::write(&f, a).unwrap();
        let repo = Repo::open(d.path()).unwrap();
        repo.commit("first", &repo.default_author()).unwrap();
        std::fs::write(&f, b).unwrap();
        let data = load(&DiffRequest { live: f.canonicalize().unwrap(), from: None, to: None }).unwrap();
        drop(d);
        data
    }

    fn kinds(d: &DiffData) -> Vec<RowKind> {
        d.rows.iter().map(|r| r.kind).collect()
    }

    #[test]
    fn insert_only_on_right() {
        let d = diff("fn a() {}\n", "fn a() {}\nfn b() {}\n");
        assert!(d.structural);
        assert_eq!(kinds(&d), vec![RowKind::Unchanged, RowKind::Inserted]);
        let r = &d.rows[1];
        assert!(r.left.is_none());
        assert_eq!(r.right.as_ref().unwrap().line, 1);
    }

    #[test]
    fn delete_only_on_left() {
        let d = diff("fn a() {}\nfn b() {}\n", "fn a() {}\n");
        assert_eq!(kinds(&d), vec![RowKind::Unchanged, RowKind::Deleted]);
        assert!(d.rows[1].right.is_none());
        assert_eq!(d.rows[1].left.as_ref().unwrap().line, 1);
    }

    #[test]
    fn update_highlights_tokens() {
        let d = diff("fn a() {\n    let x = 1;\n}\n", "fn a() {\n    let x = 2;\n}\n");
        assert_eq!(kinds(&d), vec![RowKind::Unchanged, RowKind::Updated, RowKind::Unchanged]);
        let r = &d.rows[1];
        let (l, rt) = (r.left.as_ref().unwrap(), r.right.as_ref().unwrap());
        assert_eq!(&d.old[l.line][l.hl[0].clone()], "1");
        assert_eq!(&d.new[rt.line][rt.hl[0].clone()], "2");
    }

    #[test]
    fn rename_is_labelled() {
        let d = diff("fn alpha() {}\n", "fn beta() {}\n");
        let r = &d.rows[0];
        assert_eq!(r.kind, RowKind::Updated);
        assert!(r.right_note.as_deref().is_some_and(|n| n.contains("renamed alpha") && n.contains("beta")), "{r:?}");
        let (l, rt) = (r.left.as_ref().unwrap(), r.right.as_ref().unwrap());
        assert_eq!(&d.old[l.line][l.hl[0].clone()], "alpha");
        assert_eq!(&d.new[rt.line][rt.hl[0].clone()], "beta");
    }

    #[test]
    fn move_within_file_is_labelled_both_sides() {
        let a = "fn one() {\n    let a = 1;\n}\nfn two() {\n    let b = 2;\n}\nfn three() {\n    let c = 3;\n}\n";
        let b = "fn two() {\n    let b = 2;\n}\nfn three() {\n    let c = 3;\n}\nfn one() {\n    let a = 1;\n}\n";
        let d = diff(a, b);
        assert!(d.rows.iter().any(|r| r.kind == RowKind::Moved), "{:?}", kinds(&d));
        let from = d.rows.iter().filter_map(|r| r.right_note.as_deref()).find(|n| n.starts_with("moved from"));
        let to = d.rows.iter().filter_map(|r| r.left_note.as_deref()).find(|n| n.starts_with("moved to"));
        assert!(from.is_some() && to.is_some(), "{:?}", d.rows);
    }

    #[test]
    fn format_only_is_dimmed() {
        let d = diff("fn a() {\n    let x = 1;\n}\n", "fn a() {\n        let x = 1;\n}\n");
        assert_eq!(kinds(&d), vec![RowKind::Unchanged, RowKind::Format, RowKind::Unchanged]);
        assert_eq!(d.rows[1].right_note.as_deref(), Some("(format)"));
    }

    #[test]
    fn fallback_line_diff() {
        let d = diff_named("a.txt", "alpha\nbeta\ngamma\n", "alpha\nBETA\ngamma\ndelta\n");
        assert!(!d.structural);
        assert_eq!(kinds(&d), vec![RowKind::Unchanged, RowKind::Updated, RowKind::Unchanged, RowKind::Inserted]);
        let r = &d.rows[1];
        assert_eq!(r.left.as_ref().unwrap().hl, vec![0..4]);
    }

    #[test]
    fn folds_long_unchanged_runs() {
        let rows: Vec<Row> = (0..20)
            .map(|i| Row::new(Some(i), Some(i), if i == 10 { RowKind::Updated } else { RowKind::Unchanged }))
            .collect();
        let items = fold(&rows, 3, &HashSet::new());
        assert!(items.contains(&Item::Fold { start: 0, len: 7 }));
        assert!(items.contains(&Item::Fold { start: 14, len: 6 }));
        let open = fold(&rows, 3, &HashSet::from([0]));
        assert!(!open.contains(&Item::Fold { start: 0, len: 7 }));
    }

    #[test]
    fn lone_cr_and_crlf_lines_are_consistent() {
        // Lone \r is not a line break; CRLF is.
        let (l, st) = split_lines("a\rb\nc\r\nd");
        assert_eq!(l, vec!["a\rb", "c", "d"]);
        assert_eq!(st, vec![0, 4, 7]);
        for (a, b) in [("x\ry\nz\n", "x\ry\nw\n"), ("a\r\nb\r\n", "a\r\nc\r\nd\r\n"), ("p\rq", "p\rq\rr"), ("", "\r"), ("\r", "")] {
            let (ol, nl) = (split_lines(a).0.len(), split_lines(b).0.len());
            let rows = line_rows(a, b);
            for r in &rows {
                assert!(r.left.as_ref().is_none_or(|s| s.line < ol), "{a:?} {b:?} {rows:?}");
                assert!(r.right.as_ref().is_none_or(|s| s.line < nl), "{a:?} {b:?} {rows:?}");
            }
        }
        let rows = line_rows("x\ry\nz\n", "x\ry\nw\n");
        assert_eq!(rows.iter().map(|r| r.kind).collect::<Vec<_>>(), vec![RowKind::Unchanged, RowKind::Updated]);
        // A structural diff over CRLF input does not panic and indexes within bounds.
        let d = diff("fn a() {\r\n    let x = 1;\r\n}\r\n", "fn a() {\r\n    let x = 2;\r\n}\r\n");
        assert!(d.rows.iter().all(|r| r.right.as_ref().is_none_or(|s| s.line < d.new.len())));
        let d = diff("fn a() {\r    let x = 1;\r}\r", "fn a() {\r    let x = 2;\r}\r");
        assert!(d.rows.iter().all(|r| r.right.as_ref().is_none_or(|s| s.line < d.new.len())));
    }

    #[test]
    fn jump_targets_nearest_right_line() {
        let rows = vec![
            Row::new(Some(0), Some(0), RowKind::Unchanged),
            Row::new(Some(1), None, RowKind::Deleted),
            Row::new(Some(2), None, RowKind::Deleted),
            Row::new(Some(3), Some(1), RowKind::Unchanged),
        ];
        assert_eq!(jump_target(&rows, 0), Some(0));
        assert_eq!(jump_target(&rows, 1), Some(0));
        assert_eq!(jump_target(&rows, 2), Some(1));
        let only_left = vec![Row::new(Some(0), None, RowKind::Deleted)];
        assert_eq!(jump_target(&only_left, 0), None);
    }

    #[test]
    fn working_diff_line_maps_through_anchor() {
        let a = "fn a() {\n    let x = 1;\n}\nfn b() {\n    let y = 1;\n}\n";
        let b = "fn a() {\n    let x = 1;\n}\nfn b() {\n    let y = 2;\n}\n";
        let d2 = tempfile::tempdir().unwrap();
        Repo::init(d2.path()).unwrap();
        let f = d2.path().join("a.rs");
        std::fs::write(&f, a).unwrap();
        let repo = Repo::open(d2.path()).unwrap();
        repo.commit("c", &repo.default_author()).unwrap();
        std::fs::write(&f, b).unwrap();
        let d = load(&DiffRequest { live: f.canonicalize().unwrap(), from: None, to: None }).unwrap();
        let (line, node) = (4, d.new_nodes[4]);
        assert!(node.is_some(), "{:?}", d.new_nodes);
        // The live buffer got three unsaved lines at the top.
        let live = format!("// 1\n// 2\n// 3\n{b}");
        let head = repo.head_anchors("a.rs").unwrap().unwrap();
        let (fa, _) = working_anchors_from("a.rs", live.as_bytes(), Some(&head)).unwrap();
        let n = live.matches('\n').count();
        assert_eq!(map_line_to_live(node, line, Some((&fa, &live)), n), 7);
        // No anchor: nearest line, clamped.
        assert_eq!(map_line_to_live(None, 4, None, 3), 2);
        assert_eq!(map_line_to_live(None, 1, None, 0), 0);
    }

    #[test]
    fn diff_key_roundtrips() {
        let h = Hash::of(b"x");
        assert_eq!(parse_key(&format!("{h}:work")), Some((h, None)));
        assert_eq!(parse_key(&format!("{h}:{h}")), Some((h, Some(h))));
        assert_eq!(parse_key("nonsense"), None);
    }

    #[test]
    fn previous_change_resolves() {
        let d = tempfile::tempdir().unwrap();
        Repo::init(d.path()).unwrap();
        let f = d.path().join("a.rs");
        std::fs::write(&f, "fn a() {}\n").unwrap();
        let repo = Repo::open(d.path()).unwrap();
        let c1 = repo.commit("one", &repo.default_author()).unwrap();
        std::fs::write(&f, "fn a() {}\nfn b() {}\n").unwrap();
        let c2 = repo.commit("two", &repo.default_author()).unwrap();
        let data = load(&DiffRequest { live: f.canonicalize().unwrap(), from: None, to: Some(c2) }).unwrap();
        assert_eq!(kinds(&data), vec![RowKind::Unchanged, RowKind::Inserted]);
        assert!(load(&DiffRequest { live: f.canonicalize().unwrap(), from: None, to: Some(c1) }).is_err());
    }
}
