//! Edit tools for coding agents: declaration-level edits addressed by name.
//!
//! Every tool computes the new text, re-parses it and refuses (leaving the
//! file untouched) if the parse gains ERROR/MISSING nodes. Writes are atomic
//! (temp file + rename, permissions kept). With `dry_run` nothing is written.
//! The result carries a compact diff and the new line range of the affected
//! declaration.
//!
//! The replaced range of `replace_symbol` is the declaration's full anchor
//! span: its doc comments and attributes (and an `export` wrapper) are part
//! of it, so `new_text` must contain them if they should survive.

use std::collections::HashMap;
use std::io::Write;
use std::ops::Range;
use std::path::Path;

use nimt_core::Language;
use nimt_diff::anchor::NodeId;
use nimt_store::fmt::{label_of, write_edit};
use nimt_store::{Intent, Locate};
use serde::Serialize;

use crate::commands::rename_at;
use crate::tools::{find_decls, flatten, load, not_found, parse_file, site, word_matches, Decl, Lines, Parsed, RefSite, Root};

type Res<T> = Result<T, String>;

const DIFF_LINES: usize = 80;
const MATCH_CAP: usize = 50;

#[derive(Debug, Clone, Serialize)]
pub struct EditResult {
    pub path: String,
    pub dry_run: bool,
    /// True when files were written.
    pub changed: bool,
    /// New 1-based line range of the affected declaration, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_line: Option<usize>,
    /// "structural" (nimt repo; this edit only) or "line" (unified diff of this edit).
    pub diff_kind: String,
    pub diff: String,
    pub files: Vec<String>,
    /// Same-named identifiers in other files (rename): not changed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub textual_matches: Vec<RefSite>,
    /// move_symbol in a nimt repo: whether an identity intent was recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intent_recorded: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

// ---------------------------------------------------------------------------
// Text helpers

fn line_start(t: &str, off: usize) -> usize {
    t[..off].rfind('\n').map_or(0, |p| p + 1)
}

/// Offset of the '\n' ending the line of `off` (or the text length).
fn eol(t: &str, off: usize) -> usize {
    t[off..].find('\n').map_or(t.len(), |p| off + p)
}

fn is_blank(s: &str) -> bool {
    s.chars().all(|c| c == ' ' || c == '\t' || c == '\r')
}

fn indent_len(l: &str) -> usize {
    l.len() - l.trim_start_matches([' ', '\t']).len()
}

fn indent_at(t: &str, off: usize) -> String {
    let l = &t[line_start(t, off)..];
    l[..indent_len(l)].to_string()
}

fn indent_unit(t: &str, lang: Language) -> String {
    let mut best: Option<usize> = None;
    for l in t.lines().filter(|l| !is_blank(l)) {
        if l.starts_with('\t') {
            return "\t".into();
        }
        let n = indent_len(l);
        if n > 0 && best.is_none_or(|b| n < b) {
            best = Some(n);
        }
    }
    " ".repeat(best.unwrap_or(if lang == Language::Rust { 4 } else { 2 }))
}

/// Text to place: either written by the agent (indentation guessed) or lifted
/// from a source position (indentation known).
enum Block<'a> {
    Raw(&'a str),
    Moved { text: &'a str, from: &'a str },
}

/// Re-indent `lines[1..]` from `from` to `to`; the first line is returned bare.
fn shift(text: &str, from: &str, to: &str) -> String {
    let mut out = String::new();
    for (i, l) in text.split('\n').enumerate() {
        if i == 0 {
            out.push_str(l.trim_start_matches([' ', '\t']));
            continue;
        }
        out.push('\n');
        if is_blank(l) {
            continue;
        }
        out.push_str(to);
        out.push_str(l.strip_prefix(from).unwrap_or(l.trim_start_matches([' ', '\t'])));
    }
    out
}

/// The block as lines for a position of indentation `indent`; the first line
/// has no indentation (the caller places it).
fn place(b: &Block, indent: &str) -> String {
    match b {
        Block::Moved { text, from } => shift(text.trim_end(), from, indent),
        Block::Raw(t) => {
            let t = t.trim_matches(['\n', '\r']).trim_end();
            let m = t.split('\n').skip(1).filter(|l| !is_blank(l)).map(indent_len).min();
            // Absolute indentation (as `symbol` returns it) is kept; relative
            // text (closing brace at column 0) gets the position's indent.
            match m {
                Some(m) if m >= indent.len() => shift(t, &indent[..indent.len().min(m)], &indent[..indent.len().min(m)]),
                _ => shift(t, "", indent),
            }
        }
    }
}

/// Remove `r` from `text`: whole lines when it has them to itself (taking a
/// list separator along), collapsing a blank-line pair left behind.
fn remove_range(text: &str, r: Range<usize>) -> (String, usize) {
    let mut r = r;
    let ls = line_start(text, r.start);
    let le = (eol(text, r.end) + 1).min(text.len());
    let rest = text[r.end..le].trim_end_matches('\n');
    let rest = rest.trim_start_matches([' ', '\t']).strip_prefix(',').unwrap_or(rest);
    if is_blank(&text[ls..r.start]) && is_blank(rest) {
        r = ls..le;
        let prev_blank = ls == 0 || text[..ls].ends_with("\n\n");
        let nl = eol(text, r.end);
        if prev_blank && r.end < text.len() && is_blank(&text[r.end..nl]) {
            r.end = (nl + 1).min(text.len());
        }
    }
    let mut out = text.to_string();
    out.replace_range(r.clone(), "");
    (out, r.start)
}

fn siblings<'a>(decls: &'a [Decl], d: &Decl) -> Option<&'a [Decl]> {
    if decls.iter().any(|x| x.start == d.start && x.end == d.end && x.name == d.name) {
        return Some(decls);
    }
    decls.iter().find_map(|x| siblings(&x.children, d))
}

/// Do neighbours of `d` have a blank line between them?
fn gap_blank(p: &Parsed, d: &Decl, multiline: bool) -> bool {
    let Some(sib) = siblings(&p.decls, d) else { return true };
    let k = sib.iter().position(|x| x.start == d.start && x.end == d.end).unwrap();
    if let Some(n) = sib.get(k + 1) {
        return p.text[d.end..n.start].matches('\n').count() >= 2;
    }
    if k > 0 {
        return p.text[sib[k - 1].end..d.start].matches('\n').count() >= 2;
    }
    multiline || p.text[d.start..d.end].contains('\n')
}

/// New text and the range the inserted text occupies in it.
type Inserted = (String, Range<usize>);

fn ins_after(p: &Parsed, d: &Decl, b: &Block) -> Inserted {
    let indent = indent_at(&p.text, d.start);
    let body = place(b, &indent);
    let blank = gap_blank(p, d, body.contains('\n'));
    let e = eol(&p.text, d.end);
    let rest = p.text[d.end..e].trim_start_matches([' ', '\t']);
    let rest = rest.strip_prefix(',').unwrap_or(rest);
    let pos = if is_blank(rest) { e } else { d.end };
    let ins = format!("\n{}{indent}{body}", if blank { "\n" } else { "" });
    let start = pos + 1 + usize::from(blank) + indent.len();
    let mut out = p.text.clone();
    out.insert_str(pos, &ins);
    (out, start..start + body.len())
}

fn ins_before(p: &Parsed, d: &Decl, b: &Block) -> Inserted {
    let indent = indent_at(&p.text, d.start);
    let body = place(b, &indent);
    let blank = gap_blank(p, d, body.contains('\n'));
    let ls = line_start(&p.text, d.start);
    let sep = if blank { "\n\n" } else { "\n" };
    let mut out = p.text.clone();
    if is_blank(&p.text[ls..d.start]) {
        out.insert_str(ls, &format!("{indent}{body}{sep}"));
        (out, ls + indent.len()..ls + indent.len() + body.len())
    } else {
        out.insert_str(d.start, &format!("{body}{sep}{indent}"));
        (out, d.start..d.start + body.len())
    }
}

fn ins_inside(p: &Parsed, d: &Decl, lang: Language, b: &Block, at_end: bool) -> Res<Inserted> {
    let (bs, be) = d.body.ok_or_else(|| format!("{} has no body to insert into", d.qname))?;
    let t = &p.text;
    if !t[bs..be].starts_with('{') || !t[bs..be].ends_with('}') {
        return Err(format!("{}: body is not brace-delimited", d.qname));
    }
    let inner = &t[bs + 1..be - 1];
    let dindent = indent_at(t, d.start);
    let mut out = t.clone();
    if inner.trim().is_empty() {
        let cind = format!("{dindent}{}", indent_unit(t, lang));
        let body = place(b, &cind);
        out.replace_range(bs + 1..be - 1, &format!("\n{cind}{body}\n{dindent}"));
        let s = bs + 2 + cind.len();
        return Ok((out, s..s + body.len()));
    }
    if !inner.starts_with(|c: char| c == '\n' || c == '\r' || c == ' ' || c == '\t') || !inner.trim_start_matches([' ', '\t']).starts_with(['\n', '\r']) {
        return Err(format!("{}: body is on one line; use replace_symbol", d.qname));
    }
    let first = inner.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let cind = first[..indent_len(first)].to_string();
    let body = place(b, &cind);
    let blank = inner.trim().lines().any(|l| l.trim().is_empty())
        || (!d.children.is_empty() && (body.contains('\n') || d.children.iter().any(|c| p.text[c.start..c.end].contains('\n'))));
    if at_end {
        let pos = bs + 1 + inner.trim_end().len();
        let ins = format!("\n{}{cind}{body}", if blank { "\n" } else { "" });
        out.insert_str(pos, &ins);
        let s = pos + 1 + usize::from(blank) + cind.len();
        Ok((out, s..s + body.len()))
    } else {
        let ins = format!("\n{cind}{body}{}", if blank { "\n" } else { "" });
        out.insert_str(bs + 1, &ins);
        let s = bs + 2 + cind.len();
        Ok((out, s..s + body.len()))
    }
}

// ---------------------------------------------------------------------------
// Applying changes

struct FileChange {
    rel: String,
    lang: Language,
    /// None: the file is created. Both texts are LF-normalised; `crlf` says
    /// the file is written back with CRLF line endings.
    old: Option<String>,
    new: String,
    crlf: bool,
}

/// CRLF when the text has line breaks and every one is CRLF.
fn is_crlf(t: &str) -> bool {
    let lf = t.matches('\n').count();
    lf > 0 && t.matches("\r\n").count() == lf
}

fn to_lf(t: &str) -> String {
    t.replace("\r\n", "\n")
}

fn to_crlf(t: &str) -> String {
    t.replace('\n', "\r\n")
}

/// Load a file for editing: LF-normalised when it uses CRLF (see `FileChange`).
fn load_eol(root: &Root, path: &str) -> Res<(String, Parsed, bool)> {
    let (rel, p) = load(root, path)?;
    if !is_crlf(&p.text) {
        return Ok((rel, p, false));
    }
    let p = parse_file(to_lf(&p.text), lang_of(&rel)).ok_or_else(|| format!("{rel}: could not parse"))?;
    Ok((rel, p, true))
}

fn count_lines(a: &str) -> usize {
    a.lines().count()
}

fn line_diff(c: &FileChange) -> String {
    let old = c.old.as_deref().unwrap_or("");
    let d = similar::TextDiff::from_lines(old, &c.new);
    d.unified_diff().context_radius(2).header(&format!("a/{}", c.rel), &format!("b/{}", c.rel)).to_string()
}

fn cap(s: String) -> String {
    let n = count_lines(&s);
    if n <= DIFF_LINES {
        return s;
    }
    let mut out: String = s.lines().take(DIFF_LINES).collect::<Vec<_>>().join("\n");
    out.push_str(&format!("\n… ({} more lines)", n - DIFF_LINES));
    out
}

/// Structural diff of this edit only: the file text before vs after, matched
/// with the same anchor machinery as commits. Only inside a nimt repository;
/// None when any file is new, does not parse, or has no structural edits.
fn structural_diff(root: &Root, changes: &[&FileChange]) -> Option<String> {
    nimt_store::Repo::open(root.dir()).ok()?;
    let mut buf = Vec::new();
    for c in changes {
        let old = parse_file(c.old.clone()?, c.lang)?;
        let new = parse_file(c.new.clone(), c.lang)?;
        // Ids spread over the high bits so the short tags stay distinct.
        let old_ids: Vec<NodeId> = (1..=old.tree.anchors.len() as u64).map(|i| NodeId(i << 32)).collect();
        let mut next = old_ids.len() as u64;
        let m = nimt_diff::anchor::match_trees(&old.tree, &new.tree);
        let new_ids = nimt_diff::anchor::assign_ids(&old_ids, &m, || {
            next += 1;
            NodeId(next << 32)
        });
        let edits = nimt_diff::anchor::edits(&old.tree, &old_ids, &new.tree, &new_ids);
        if edits.is_empty() {
            return None;
        }
        let mut labels: HashMap<NodeId, (String, Option<String>)> = HashMap::new();
        for (a, id) in new.tree.anchors.iter().zip(&new_ids) {
            labels.insert(*id, (a.kind.clone(), a.name.clone()));
        }
        for (a, id) in old.tree.anchors.iter().zip(&old_ids) {
            labels.entry(*id).or_insert((a.kind.clone(), a.name.clone()));
        }
        let label = |id: NodeId| label_of(labels.get(&id).map(|(k, n)| (k.as_str(), n.as_deref())));
        let kind = |id: NodeId| labels.get(&id).map(|(k, _)| k.clone());
        writeln!(buf, "M {}", c.rel).ok()?;
        for e in &edits {
            write_edit(&mut buf, e, &label, &kind).ok()?;
        }
    }
    let s = String::from_utf8(buf).ok()?;
    (!s.trim().is_empty()).then_some(s)
}

fn tmp_path(abs: &Path) -> std::path::PathBuf {
    let name = abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    abs.with_file_name(format!(".{name}.nimt-tmp-{}", std::process::id()))
}

/// Write all files as a unit: every temp file first, then rename them in
/// reverse order; if a rename fails, the already-renamed files are restored
/// from their original bytes (or removed when they were new).
fn write_all(items: &[(std::path::PathBuf, String)]) -> Res<()> {
    let mut tmps = Vec::new();
    let cleanup = |tmps: &[std::path::PathBuf]| tmps.iter().for_each(|t| drop(std::fs::remove_file(t)));
    for (abs, text) in items {
        let tmp = tmp_path(abs);
        let go = || -> std::io::Result<()> {
            std::fs::write(&tmp, text)?;
            if let Ok(m) = std::fs::metadata(abs) {
                std::fs::set_permissions(&tmp, m.permissions())?;
            }
            Ok(())
        };
        tmps.push(tmp.clone());
        if let Err(e) = go() {
            cleanup(&tmps);
            return Err(format!("{}: {e}", abs.display()));
        }
    }
    let originals: Vec<Option<Vec<u8>>> = items.iter().map(|(a, _)| std::fs::read(a).ok()).collect();
    let mut done: Vec<usize> = Vec::new();
    for k in (0..items.len()).rev() {
        if let Err(e) = std::fs::rename(&tmps[k], &items[k].0) {
            let mut msg = format!("{}: {e}", items[k].0.display());
            for &d in &done {
                let back = match &originals[d] {
                    Some(b) => std::fs::write(&items[d].0, b),
                    None => std::fs::remove_file(&items[d].0),
                };
                if let Err(e2) = back {
                    msg.push_str(&format!("; could not restore {}: {e2}", items[d].0.display()));
                }
            }
            cleanup(&tmps);
            return Err(msg);
        }
        done.push(k);
    }
    Ok(())
}

/// Byte ranges of the ERROR/MISSING nodes of `text` (None: does not parse).
fn error_ranges(text: &str, lang: Language) -> Option<Vec<Range<usize>>> {
    let ast = nimt_core::parser::parse(text, lang).ok()?;
    Some(
        ast.nodes
            .iter()
            .filter(|n| n.flags & nimt_core::format::FLAG_ERROR != 0)
            .map(|n| n.span_start as usize..n.span_end as usize)
            .collect(),
    )
}

/// Syntax errors of `new` that do not correspond to a pre-existing error of
/// `old` (mapped through the edit); errors in the inserted text are always new.
fn new_errors(old: &str, new: &str, lang: Language) -> Option<Vec<Range<usize>>> {
    let after = error_ranges(new, lang)?;
    let Some(before) = error_ranges(old, lang) else { return Some(Vec::new()) };
    let pre = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
    let max_suf = old.len().min(new.len()) - pre;
    let suf = old.bytes().rev().zip(new.bytes().rev()).take(max_suf).take_while(|(a, b)| a == b).count();
    let (old_end, new_end) = (old.len() - suf, new.len() - suf);
    let delta = new_end as isize - old_end as isize;
    let shift = |x: usize| (x as isize + delta) as usize;
    let mut kept: Vec<Range<usize>> = before
        .into_iter()
        .filter_map(|r| {
            if r.end <= pre {
                Some(r)
            } else if r.start >= old_end {
                Some(shift(r.start)..shift(r.end))
            } else if r.start <= pre && r.end >= old_end {
                Some(r.start..shift(r.end)) // spans the edit
            } else {
                None // inside the replaced range, or cut by it: removed
            }
        })
        .collect();
    let mut fresh = Vec::new();
    for r in after {
        match kept.iter().position(|k| *k == r) {
            Some(i) => {
                kept.swap_remove(i);
            }
            None => fresh.push(r),
        }
    }
    Some(fresh)
}

/// Validate, then (unless `dry_run`) write every change; build the result.
/// `focus`: file and byte range (in its new text) of the affected declaration.
fn commit(root: &Root, changes: Vec<FileChange>, dry_run: bool, focus: Option<(&str, Range<usize>)>) -> Res<EditResult> {
    for c in &changes {
        match new_errors(c.old.as_deref().unwrap_or(""), &c.new, c.lang) {
            None => return Err(format!("{}: edit refused: the result does not parse; the file was not changed", c.rel)),
            Some(e) if !e.is_empty() => {
                return Err(format!(
                    "{}: edit refused: the result would have {} new syntax error(s) (first at byte {}); the file was not changed",
                    c.rel,
                    e.len(),
                    e[0].start
                ))
            }
            Some(_) => {}
        }
    }
    let changed: Vec<&FileChange> = changes.iter().filter(|c| c.old.as_deref() != Some(c.new.as_str())).collect();
    if !dry_run {
        let items: Vec<_> = changed.iter().map(|c| (root.dir().join(&c.rel), if c.crlf { to_crlf(&c.new) } else { c.new.clone() })).collect();
        write_all(&items)?;
    }
    let structural = structural_diff(root, &changed);
    let (diff_kind, diff) = match structural {
        Some(s) => ("structural", s),
        None => ("line", changed.iter().map(|c| line_diff(c)).collect::<Vec<_>>().join("")),
    };
    let (path, lines) = match focus {
        Some((f, r)) => {
            let c = changes.iter().find(|c| c.rel == f).unwrap();
            let l = Lines::new(&c.new);
            (f.to_string(), Some((l.line(r.start), l.line(r.end.saturating_sub(1).max(r.start)))))
        }
        None => (changes[0].rel.clone(), None),
    };
    Ok(EditResult {
        path,
        dry_run,
        changed: !dry_run && !changed.is_empty(),
        start_line: lines.map(|l| l.0),
        end_line: lines.map(|l| l.1),
        diff_kind: diff_kind.into(),
        diff: cap(diff),
        files: changes.iter().map(|c| c.rel.clone()).collect(),
        textual_matches: Vec::new(),
        intent_recorded: None,
        note: None,
    })
}

fn lang_of(rel: &str) -> Language {
    Language::detect(Path::new(rel)).expect("checked by load")
}

fn unique<'a>(p: &'a Parsed, rel: &str, name: &str) -> Res<&'a Decl> {
    // `name#LINE` picks the candidate starting at that line (e.g. a Rust
    // struct and its impl share a name).
    let (name, line) = match name.rsplit_once('#') {
        Some((n, l)) => (n, Some(l.parse::<usize>().map_err(|_| format!("bad line selector in `{name}`"))?)),
        None => (name, None),
    };
    let mut hits = find_decls(p, name);
    if let Some(l) = line {
        hits.retain(|d| p.lines.line(d.start) == l);
    }
    match hits.as_slice() {
        [] => Err(not_found(p, rel, name)),
        [d] => Ok(*d),
        many => Err(format!(
            "{rel}: `{name}` is ambiguous: {}; use a more specific dotted name or `{name}#LINE`",
            many.iter().map(|d| format!("{} ({}, line {})", d.qname, d.kind, p.lines.line(d.start))).collect::<Vec<_>>().join(", ")
        )),
    }
}

fn check_ident(n: &str) -> Res<()> {
    let mut cs = n.chars();
    let ok = cs.next().is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$') && cs.all(|c| c.is_alphanumeric() || c == '_' || c == '$');
    if ok { Ok(()) } else { Err(format!("`{n}` is not a valid identifier")) }
}

fn simple(root: &Root, rel: &str, lang: Language, old: String, new: String, crlf: bool, dry_run: bool, focus: Option<Range<usize>>) -> Res<EditResult> {
    let c = FileChange { rel: rel.to_string(), lang, old: Some(old), new, crlf };
    commit(root, vec![c], dry_run, focus.map(|r| (rel, r)))
}

// ---------------------------------------------------------------------------
// Tools

/// Replace a declaration. The replaced range is its full anchor span (doc
/// comments, attributes and `export` included): `new_text` must contain them
/// to keep them. Indentation is adapted to the declaration's position.
pub fn replace_symbol(root: &Root, path: &str, name: &str, new_text: &str, dry_run: bool) -> Res<EditResult> {
    let (rel, p, crlf) = load_eol(root, path)?;
    let d = unique(&p, &rel, name)?;
    let new_text = to_lf(new_text);
    let body = place(&Block::Raw(&new_text), &indent_at(&p.text, d.start));
    let mut new = p.text.clone();
    new.replace_range(d.start..d.end, &body);
    simple(root, &rel, lang_of(&rel), p.text.clone(), new, crlf, dry_run, Some(d.start..d.start + body.len()))
}

/// Where `insert` puts its text.
#[derive(Debug, Clone)]
pub enum InsertAt {
    After(String),
    Before(String),
    /// Into the body of the named declaration, at the end (true) or start.
    Inside(String, bool),
}

pub fn insert(root: &Root, path: &str, text: &str, at: InsertAt, dry_run: bool) -> Res<EditResult> {
    let (rel, p, crlf) = load_eol(root, path)?;
    let lang = lang_of(&rel);
    let text = to_lf(text);
    let b = Block::Raw(&text);
    let (new, r) = match &at {
        InsertAt::After(n) => ins_after(&p, unique(&p, &rel, n)?, &b),
        InsertAt::Before(n) => ins_before(&p, unique(&p, &rel, n)?, &b),
        InsertAt::Inside(n, end) => ins_inside(&p, unique(&p, &rel, n)?, lang, &b, *end).map_err(|e| format!("{rel}: {e}"))?,
    };
    simple(root, &rel, lang, p.text.clone(), new, crlf, dry_run, Some(r))
}

/// Delete a declaration with its doc comments, whole lines like the editor.
pub fn delete_symbol(root: &Root, path: &str, name: &str, dry_run: bool) -> Res<EditResult> {
    let (rel, p, crlf) = load_eol(root, path)?;
    let d = unique(&p, &rel, name)?;
    let (new, _) = remove_range(&p.text, d.start..d.end);
    simple(root, &rel, lang_of(&rel), p.text.clone(), new, crlf, dry_run, None)
}

fn apply_ranges(text: &str, hits: &[Range<usize>], new: &str) -> String {
    let mut out = String::new();
    let mut pos = 0;
    for r in hits {
        out.push_str(&text[pos..r.start]);
        out.push_str(new);
        pos = r.end;
    }
    out.push_str(&text[pos..]);
    out
}

/// Scope-aware in-file rename of a declaration; same-named identifiers in
/// other files are reported (`textual_matches`), not changed.
pub fn rename(root: &Root, path: &str, name: &str, new_name: &str, dry_run: bool) -> Res<EditResult> {
    check_ident(new_name)?;
    let (rel, p, crlf) = load_eol(root, path)?;
    let lang = lang_of(&rel);
    let d = unique(&p, &rel, name)?;
    let base = name.rsplit_once('#').map_or(name, |x| x.0);
    let word = base.rsplit('.').next().unwrap_or(base);
    let all = word_matches(&p.text, word);
    let off = all.iter().copied().find(|&h| h >= d.start && h < d.end).ok_or_else(|| format!("{rel}: cannot locate the identifier of {name}"))?;
    let (mut hits, scoped) = match crate::scope::rename_sites(&p.text, lang, off) {
        Some(h) if !h.is_empty() => (h, true),
        _ => (all.iter().map(|&s| s..s + word.len()).collect(), false),
    };
    hits.sort_by_key(|r| r.start);
    hits.dedup();
    let new = apply_ranges(&p.text, &hits, new_name);
    let delta = new_name.len() as isize - word.len() as isize;
    let moved = |pos: usize| (pos as isize + delta * hits.iter().filter(|r| r.end <= pos).count() as isize) as usize;
    let focus = moved(d.start)..moved(d.end);
    let mut res = simple(root, &rel, lang, p.text.clone(), new, crlf, dry_run, Some(focus))?;
    for f in root.source_files() {
        if f == rel {
            continue;
        }
        let Ok((text, _)) = root.read(&f) else { continue };
        let ls = Lines::new(&text);
        for o in word_matches(&text, word) {
            if res.textual_matches.len() >= MATCH_CAP {
                break;
            }
            res.textual_matches.push(site(&f, &ls, &text, o, false));
        }
    }
    let mut notes = Vec::new();
    if !scoped {
        notes.push("not scope-resolvable: renamed every same-named identifier in the file".to_string());
    }
    if !res.textual_matches.is_empty() {
        notes.push("textual_matches in other files were NOT changed; review them".to_string());
    }
    res.note = (!notes.is_empty()).then(|| notes.join("; "));
    Ok(res)
}

/// Move a declaration (with its doc comment) after another declaration in the
/// same file, or into `to_path` (after `after`, else appended). In a nimt repo
/// the move is recorded as an intent so the next commit keeps its identity.
pub fn move_symbol(root: &Root, path: &str, name: &str, to_path: Option<&str>, after: Option<&str>, dry_run: bool) -> Res<EditResult> {
    let (rel, p, crlf) = load_eol(root, path)?;
    let lang = lang_of(&rel);
    let d = unique(&p, &rel, name)?;
    let src_indent = indent_at(&p.text, d.start);
    let block = Block::Moved { text: &p.text[d.start..d.end], from: &src_indent };
    let (removed, _) = remove_range(&p.text, d.start..d.end);
    let to_rel = match to_path {
        Some(t) => Some(resolve_dest(root, t)?),
        None => None,
    };
    let same = to_rel.as_ref().is_none_or(|t| *t == rel);
    let mut changes;
    let focus_file;
    let focus;
    if same {
        let after = after.ok_or("give `after` (a declaration to move behind) or `to_path`")?;
        let a = unique(&p, &rel, after)?;
        if a.start >= d.start && a.end <= d.end {
            return Err(format!("{rel}: cannot move {name} after {after}: it is inside it"));
        }
        let p1 = parse_file(removed, lang).ok_or_else(|| format!("{rel}: could not re-parse after removal"))?;
        // The selector's line may have moved: find it again by name and kind.
        let base = after.rsplit_once('#').map_or(after, |x| x.0);
        let cands: Vec<&Decl> = find_decls(&p1, base).into_iter().filter(|x| x.kind == a.kind).collect();
        let a1 = match cands.as_slice() {
            [x] => *x,
            _ => return Err(format!("{rel}: `{after}` is ambiguous after removing {name}")),
        };
        let (new, r) = ins_after(&p1, a1, &block);
        changes = vec![FileChange { rel: rel.clone(), lang, old: Some(p.text.clone()), new, crlf }];
        focus_file = rel.clone();
        focus = r;
    } else {
        let to_rel = to_rel.unwrap();
        let dlang = Language::detect(Path::new(&to_rel)).ok_or_else(|| format!("{to_rel}: unsupported file type"))?;
        if dlang != lang {
            return Err(format!("{to_rel}: cannot move between different languages"));
        }
        let dabs = root.dir().join(&to_rel);
        let dtext = if dabs.exists() { Some(root.read(&to_rel)?.0) } else { None };
        let dcrlf = dtext.as_deref().map_or(crlf, |t| if t.contains('\n') { is_crlf(t) } else { crlf });
        let dtext = dtext.map(|t| to_lf(&t));
        let (new, r) = match (&dtext, after) {
            (Some(t), Some(a)) => {
                let pd = parse_file(t.clone(), lang).ok_or_else(|| format!("{to_rel}: could not parse"))?;
                ins_after(&pd, unique(&pd, &to_rel, a)?, &block)
            }
            (None, Some(_)) => return Err(format!("{to_rel}: does not exist, so there is nothing to put the declaration after")),
            (t, None) => {
                let mut out = t.as_deref().map(|s| s.trim_end().to_string()).unwrap_or_default();
                if !out.is_empty() {
                    out.push_str("\n\n");
                }
                let body = place(&block, "");
                let s = out.len();
                out.push_str(&body);
                out.push('\n');
                (out, s..s + body.len())
            }
        };
        changes = vec![
            FileChange { rel: rel.clone(), lang, old: Some(p.text.clone()), new: removed, crlf },
            FileChange { rel: to_rel.clone(), lang, old: dtext, new, crlf: dcrlf },
        ];
        focus_file = to_rel;
        focus = r;
    }
    let intent = move_intent(root, &rel, &p, d, &focus_file);
    let mut res = commit(root, std::mem::take(&mut changes), dry_run, Some((&focus_file, focus)))?;
    if let Some(i) = intent {
        res.intent_recorded = (!dry_run).then(|| nimt_store::Repo::open(root.dir()).and_then(|r| r.record_intent(i)).is_ok());
    }
    Ok(res)
}

fn resolve_dest(root: &Root, to: &str) -> Res<String> {
    if let Ok((_, rel)) = root.resolve(to) {
        return Ok(rel);
    }
    // A new file: its directory must exist inside the root.
    let path = Path::new(to);
    let abs = if path.is_absolute() { path.to_path_buf() } else { root.dir().join(path) };
    let parent = abs.parent().and_then(|p| p.canonicalize().ok()).filter(|p| p.starts_with(root.dir())).ok_or_else(|| format!("{to}: outside the root or directory missing"))?;
    let rel = parent.join(abs.file_name().ok_or_else(|| format!("{to}: bad path"))?);
    Ok(rel.strip_prefix(root.dir()).unwrap().to_string_lossy().replace('\\', "/"))
}

/// Intent pinning the moved anchor's HEAD identity (None outside a repo or
/// for an uncommitted anchor).
fn move_intent(root: &Root, rel: &str, p: &Parsed, d: &Decl, dest: &str) -> Option<Intent> {
    let repo = nimt_store::Repo::open(root.dir()).ok()?;
    repo.head().ok()??;
    let a = p.tree.anchors.iter().find(|a| a.kind == d.kind && a.name.as_deref() == Some(d.name.as_str()) && a.span.0 as usize >= d.start && a.span.1 as usize <= d.end)?;
    let repo_rel = repo.rel_path(&root.dir().join(rel)).ok()?;
    let (fa, committed) = repo.working_anchors(&repo_rel, p.text.as_bytes()).ok()?;
    let info = fa.anchors.iter().find(|i| i.span == a.span && i.kind == a.kind)?;
    committed.contains(&info.id).then_some(())?;
    let path = repo.rel_path(&root.dir().join(dest)).ok()?;
    Some(Intent { path, id: info.id, kind: a.kind.clone(), locate: Locate::Shape(a.shape_hash) })
}

/// Extract the statements fully covered by lines `start_line..=end_line` into
/// a new function called `name`.
pub fn extract_function(root: &Root, path: &str, start_line: usize, end_line: usize, name: &str, dry_run: bool) -> Res<EditResult> {
    check_ident(name)?;
    let (rel, p, crlf) = load_eol(root, path)?;
    let lang = lang_of(&rel);
    let n = p.lines.starts.len();
    if start_line == 0 || end_line < start_line || end_line > n {
        return Err(format!("{rel}: line range {start_line}-{end_line} out of range (1-{n})"));
    }
    let sel = p.lines.starts[start_line - 1]..eol(&p.text, p.lines.starts[end_line - 1]);
    let ex = crate::refactor::extract_function(&p.text, lang, sel)?;
    let mut text = p.text.clone();
    text.replace_range(ex.edit.range.clone(), &ex.edit.text);
    if let Some(e) = rename_at(&text, lang, ex.rename_at, name) {
        text.replace_range(e.range, &e.text);
    }
    let focus = parse_file(text.clone(), lang).and_then(|q| {
        let mut all = Vec::new();
        flatten(&q.decls, &mut all);
        all.iter().find(|d| d.name == name).map(|d| d.start..d.end)
    });
    simple(root, &rel, lang, p.text.clone(), text, crlf, dry_run, focus)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_write_restores_first_when_second_rename_fails() {
        let d = tempfile::tempdir().unwrap();
        let ok = d.path().join("ok.rs");
        std::fs::write(&ok, "old").unwrap();
        let blocked = d.path().join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("x"), "x").unwrap();
        // Renames run in reverse: `ok.rs` first, then the directory fails.
        let err = write_all(&[(blocked.clone(), "new".into()), (ok.clone(), "new".into())]).unwrap_err();
        assert!(err.contains("blocked"), "{err}");
        assert_eq!(std::fs::read_to_string(&ok).unwrap(), "old");
        let leftovers: Vec<_> = std::fs::read_dir(d.path()).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(leftovers.iter().all(|n| !n.contains("nimt-tmp")), "{leftovers:?}");
    }

    #[test]
    fn error_set_compares_regions_not_counts() {
        let old = "fn a( {\nfn b() {}\n";
        // Fixing the old error while adding a different one keeps the count equal.
        let fixed_but_new = "fn a() {}\nfn b( {\n";
        assert!(!new_errors(old, fixed_but_new, Language::Rust).unwrap().is_empty());
        // Editing elsewhere keeps the pre-existing error.
        let unrelated = "fn a( {\nfn c() {}\n";
        assert!(new_errors(old, unrelated, Language::Rust).unwrap().is_empty());
    }
}
