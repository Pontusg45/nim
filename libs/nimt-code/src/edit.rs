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

use nimt_core::text::line_start;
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
    /// move_symbol: what was done to imports / `use` lines.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub imports_updated: Vec<String>,
}

// ---------------------------------------------------------------------------
// Text helpers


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
    let Some(k) = sib.iter().position(|x| x.start == d.start && x.end == d.end) else { return true };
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
    ins_after_span(p, d.start..d.end, Some(d), b)
}

/// After the span `s`; `d` (a declaration) decides on a separating blank line,
/// statements (None) get none.
fn ins_after_span(p: &Parsed, s: Range<usize>, d: Option<&Decl>, b: &Block) -> Inserted {
    let indent = indent_at(&p.text, s.start);
    let body = place(b, &indent);
    let blank = d.is_some_and(|d| gap_blank(p, d, body.contains('\n')));
    let e = eol(&p.text, s.end);
    let rest = p.text[s.end..e].trim_start_matches([' ', '\t']);
    let rest = rest.strip_prefix(',').unwrap_or(rest);
    let pos = if is_blank(rest) { e } else { s.end };
    let ins = format!("\n{}{indent}{body}", if blank { "\n" } else { "" });
    let start = pos + 1 + usize::from(blank) + indent.len();
    let mut out = p.text.clone();
    out.insert_str(pos, &ins);
    (out, start..start + body.len())
}

fn ins_before_span(p: &Parsed, s: Range<usize>, d: Option<&Decl>, b: &Block) -> Inserted {
    let indent = indent_at(&p.text, s.start);
    let body = place(b, &indent);
    let blank = d.is_some_and(|d| gap_blank(p, d, body.contains('\n')));
    let ls = line_start(&p.text, s.start);
    let sep = if blank { "\n\n" } else { "\n" };
    let mut out = p.text.clone();
    if is_blank(&p.text[ls..s.start]) {
        out.insert_str(ls, &format!("{indent}{body}{sep}"));
        (out, ls + indent.len()..ls + indent.len() + body.len())
    } else {
        out.insert_str(s.start, &format!("{body}{sep}{indent}"));
        (out, s.start..s.start + body.len())
    }
}

fn ins_inside(p: &Parsed, d: &Decl, lang: Language, b: &Block, at_end: bool) -> Res<Inserted> {
    let (bs, be) = d.body.ok_or_else(|| {
        if matches!(d.kind.as_str(), "lexical_declaration" | "variable_declaration") {
            format!("{} has no block body to insert into (an expression-bodied arrow function or a plain value); use replace_symbol or edit_in_symbol", d.qname)
        } else {
            format!("{} has no body to insert into", d.qname)
        }
    })?;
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
    let p = parse_file(to_lf(&p.text), lang_of(&rel)?).ok_or_else(|| format!("{rel}: could not parse"))?;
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

/// Structural diff of this edit: the file texts before vs after, matched with
/// the same change-wide matcher as commits (so a declaration moved between the
/// files shows as a move). Only inside a nimt repository. Files that are new,
/// do not parse or have no structural edits fall back to a line diff, per file.
/// Returns the diff kind ("structural", "mixed", "line") and the text.
fn structural_diff(root: &Root, changes: &[&FileChange]) -> (&'static str, String) {
    let line_all = || ("line", changes.iter().map(|c| line_diff(c)).collect::<Vec<_>>().join(""));
    if nimt_store::Repo::open(root.dir()).is_err() {
        return line_all();
    }
    let parsed: Vec<(Option<Parsed>, Option<Parsed>)> = changes
        .iter()
        .map(|c| match parse_file(c.new.clone(), c.lang) {
            Some(n) => (c.old.clone().and_then(|o| parse_file(o, c.lang)), Some(n)),
            None => (None, None),
        })
        .collect();
    // Ids spread over the high bits so the short tags stay distinct.
    let mut next = 0u64;
    let old_ids: Vec<Vec<NodeId>> = parsed
        .iter()
        .map(|(o, _)| {
            o.as_ref()
                .map(|o| {
                    (0..o.tree.anchors.len())
                        .map(|_| {
                            next += 1;
                            NodeId(next << 32)
                        })
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect();
    let trees: Vec<_> = parsed.iter().map(|(o, n)| (o.as_ref().map(|p| &p.tree), n.as_ref().map(|p| &p.tree))).collect();
    let cm = nimt_diff::anchor::match_change(&trees);
    let refs: Vec<&[NodeId]> = old_ids.iter().map(|v| v.as_slice()).collect();
    let new_ids = nimt_diff::anchor::assign_change_ids(&refs, &cm, || {
        next += 1;
        NodeId(next << 32)
    });
    let files: Vec<(&str, nimt_store::edits::Side, nimt_store::edits::Side)> = changes
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let o = parsed[i].0.as_ref().map(|p| (&p.tree, old_ids[i].as_slice()));
            let n = parsed[i].1.as_ref().map(|p| (&p.tree, new_ids[i].as_slice()));
            (c.rel.as_str(), o, n)
        })
        .collect();
    let all_edits = nimt_store::edits::change_edits(&files, false);
    let mut labels: HashMap<NodeId, (String, Option<String>)> = HashMap::new();
    for (i, (o, n)) in parsed.iter().enumerate() {
        if let Some(n) = n {
            for (a, id) in n.tree.anchors.iter().zip(&new_ids[i]) {
                labels.insert(*id, (a.kind.clone(), a.name.clone()));
            }
        }
        if let Some(o) = o {
            for (a, id) in o.tree.anchors.iter().zip(&old_ids[i]) {
                labels.entry(*id).or_insert((a.kind.clone(), a.name.clone()));
            }
        }
    }
    let label = |id: NodeId| label_of(labels.get(&id).map(|(k, n)| (k.as_str(), n.as_deref())));
    let kind = |id: NodeId| labels.get(&id).map(|(k, _)| k.clone());
    let (mut out, mut structural, mut lined) = (String::new(), 0, 0);
    for (i, c) in changes.iter().enumerate() {
        let edits = &all_edits[i];
        let is_new = c.old.is_none();
        let can = parsed[i].1.is_some() && (is_new || parsed[i].0.is_some());
        let shown: Vec<&nimt_diff::anchor::Edit> =
            edits.iter().filter(|e| !is_new || matches!(e, nimt_diff::anchor::Edit::Move { .. })).collect();
        if !can || shown.is_empty() {
            out.push_str(&line_diff(c));
            lined += 1;
            continue;
        }
        let mut buf = Vec::new();
        let _ = writeln!(buf, "{} {}", if is_new { "A" } else { "M" }, c.rel);
        for e in shown {
            let _ = write_edit(&mut buf, e, &label, &kind);
        }
        out.push_str(&String::from_utf8_lossy(&buf));
        if is_new {
            // Only the moves are structural; show the file's content too.
            out.push_str(&line_diff(c));
        }
        structural += 1;
    }
    let kind = match (structural, lined) {
        (0, _) => "line",
        (_, 0) => "structural",
        _ => "mixed",
    };
    (kind, out)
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
    let (diff_kind, diff) = structural_diff(root, &changed);
    let (path, lines) = match focus {
        Some((f, r)) => {
            let c = changes.iter().find(|c| c.rel == f).ok_or_else(|| format!("{f}: not among the changed files"))?;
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
        imports_updated: Vec::new(),
    })
}

fn lang_of(rel: &str) -> Res<Language> {
    Language::detect(Path::new(rel)).ok_or_else(|| format!("{rel}: unsupported file type"))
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
// Working set: files edited in memory, validated and written once.

struct FileState {
    rel: String,
    lang: Language,
    orig: Option<String>,
    cur: String,
    crlf: bool,
}

/// The files an operation (or a batch) touches, as LF-normalised texts.
#[derive(Default)]
struct Work {
    files: Vec<FileState>,
    /// What import rewriting did (move_symbol).
    notes: Vec<String>,
    /// Anchoring remarks of statement selectors (blank / comment lines).
    stmt_notes: Vec<String>,
}

impl Work {
    fn get(&self, rel: &str) -> Option<&FileState> {
        self.files.iter().find(|f| f.rel == rel)
    }

    /// The current text of `path` (loaded from disk on first use), parsed.
    fn open(&mut self, root: &Root, path: &str) -> Res<(String, Parsed)> {
        let (_, rel) = root.resolve(path)?;
        if let Some(f) = self.get(&rel) {
            let p = parse_file(f.cur.clone(), f.lang).ok_or_else(|| format!("{rel}: could not parse (after the earlier edits)"))?;
            return Ok((rel, p));
        }
        let (rel, p, crlf) = load_eol(root, path)?;
        self.files.push(FileState { rel: rel.clone(), lang: lang_of(&rel)?, orig: Some(p.text.clone()), cur: p.text.clone(), crlf });
        Ok((rel, p))
    }

    /// Register `rel` if it exists on disk; false when it does not.
    fn ensure(&mut self, root: &Root, rel: &str) -> Res<bool> {
        if self.get(rel).is_some() {
            return Ok(true);
        }
        if !root.dir().join(rel).exists() {
            return Ok(false);
        }
        let (text, lang) = root.read(rel)?;
        let crlf = is_crlf(&text);
        let text = to_lf(&text);
        self.files.push(FileState { rel: rel.to_string(), lang, orig: Some(text.clone()), cur: text, crlf });
        Ok(true)
    }

    /// Current text of a file: this working set's, else the disk's (LF).
    fn text_of(&self, root: &Root, rel: &str) -> Option<String> {
        self.get(rel).map(|f| f.cur.clone()).or_else(|| root.read(rel).ok().map(|(t, _)| to_lf(&t)))
    }

    fn set(&mut self, rel: &str, text: String) {
        if let Some(f) = self.files.iter_mut().find(|f| f.rel == rel) {
            f.cur = text;
        }
    }

    fn create(&mut self, rel: &str, lang: Language, text: String, crlf: bool) {
        self.files.push(FileState { rel: rel.to_string(), lang, orig: None, cur: text, crlf });
    }

    /// Untouched so far (its text equals what is on disk).
    fn pristine(&self, rel: &str) -> bool {
        self.get(rel).is_some_and(|f| f.orig.as_deref() == Some(f.cur.as_str()))
    }

    fn changes(self) -> Vec<FileChange> {
        self.files.into_iter().map(|f| FileChange { rel: f.rel, lang: f.lang, old: f.orig, new: f.cur, crlf: f.crlf }).collect()
    }
}

fn finish(root: &Root, w: Work, dry_run: bool, focus: Option<(String, Range<usize>)>) -> Res<EditResult> {
    commit(root, w.changes(), dry_run, focus.as_ref().map(|(f, r)| (f.as_str(), r.clone())))
}

// ---------------------------------------------------------------------------
// Operations (shared by the single tools and `apply_edits`)

type Focus = (String, Range<usize>);

fn op_replace(w: &mut Work, root: &Root, path: &str, name: &str, new_text: &str) -> Res<Focus> {
    let (rel, p) = w.open(root, path)?;
    let d = unique(&p, &rel, name)?;
    let new_text = to_lf(new_text);
    let body = place(&Block::Raw(&new_text), &indent_at(&p.text, d.start));
    let mut new = p.text.clone();
    new.replace_range(d.start..d.end, &body);
    let r = d.start..d.start + body.len();
    w.set(&rel, new);
    Ok((rel, r))
}

fn op_edit_in(w: &mut Work, root: &Root, path: &str, name: &str, old: &str, new: &str, occurrence: Option<usize>) -> Res<Focus> {
    let (rel, p) = w.open(root, path)?;
    let d = unique(&p, &rel, name)?;
    let (old, new) = (to_lf(old), to_lf(new));
    if old.is_empty() {
        return Err(format!("{rel}: `old` must not be empty"));
    }
    let span = &p.text[d.start..d.end];
    let hits: Vec<usize> = span.match_indices(old.as_str()).map(|(i, _)| d.start + i).collect();
    let (l0, l1) = (p.lines.line(d.start), p.lines.line(d.end.saturating_sub(1).max(d.start)));
    let at = match (hits.as_slice(), occurrence) {
        ([], _) => return Err(format!("{rel}: `old` not found in {} (lines {l0}-{l1}); it must match the source text exactly, including whitespace", d.qname)),
        (_, Some(0)) => return Err("occurrence is 1-based".to_string()),
        (h, Some(n)) if n > h.len() => return Err(format!("{rel}: occurrence {n} requested but `old` occurs {} time(s) in {}", h.len(), d.qname)),
        (h, Some(n)) => h[n - 1],
        ([one], None) => *one,
        (h, None) => {
            let lines: Vec<String> = h.iter().enumerate().map(|(i, &o)| format!("#{} line {}", i + 1, p.lines.line(o))).collect();
            return Err(format!("{rel}: `old` is ambiguous: {} matches in {} ({}); pass occurrence=N or a longer `old`", h.len(), d.qname, lines.join(", ")));
        }
    };
    let mut text = p.text.clone();
    text.replace_range(at..at + old.len(), &new);
    let end = (d.end + new.len()).saturating_sub(old.len());
    w.set(&rel, text);
    Ok((rel, d.start..end))
}

/// Statement selector inside a declaration.
enum Sel<'a> {
    Line(usize),
    Contains(&'a str),
}

/// Span of the statement selected inside `d` (the innermost anchor around the
/// line, or around the first occurrence of the text, within the body).
fn stmt_span(p: &Parsed, rel: &str, d: &Decl, sel: &Sel) -> Res<(Range<usize>, Option<String>)> {
    let (bs, be) = d.body.ok_or_else(|| format!("{rel}: {} has no body to find statements in", d.qname))?;
    let a = &p.tree.anchors;
    let is_comment = |i: usize| a[i].kind.contains("comment");
    let mut note = None;
    let off = match sel {
        Sel::Line(l) => {
            let l = *l;
            if l == 0 || l > p.lines.starts.len() {
                return Err(format!("{rel}: line {l} out of range"));
            }
            let ls = p.lines.starts[l - 1];
            let le = p.lines.starts.get(l).copied().unwrap_or(p.text.len());
            let content_end = ls + p.text[ls..le].trim_end_matches(['\n', '\r']).len();
            let line = &p.text[ls..content_end];
            let off = ls + line.len() - line.trim_start().len();
            if off < bs || off >= be {
                return Err(format!("{rel}: line {l} is not inside the body of {} (lines {}-{})", d.qname, p.lines.line(bs), p.lines.line(be.saturating_sub(1))));
            }
            // Blank or comment-only line: the nearest statement at the same depth.
            let inside = |i: usize| a[i].span.0 as usize >= bs + 1 && a[i].span.1 as usize <= be;
            let blank = line.trim().is_empty();
            let at_comment = (0..a.len()).any(|i| inside(i) && is_comment(i) && a[i].span.0 as usize <= off && off < a[i].span.1 as usize);
            if blank || at_comment {
                // Innermost non-comment anchor enclosing the line (None: the body itself).
                let encl = (0..a.len())
                    .filter(|&i| inside(i) && !is_comment(i) && a[i].span.0 as usize <= ls && content_end <= a[i].span.1 as usize)
                    .min_by_key(|&i| a[i].span.1 - a[i].span.0);
                let sibs: Vec<usize> = match encl {
                    Some(e) => a[e].children.iter().copied().filter(|&c| !is_comment(c)).collect(),
                    None => (0..a.len()).filter(|&i| inside(i) && !is_comment(i) && a[i].parent.is_none_or(|pp| !inside(pp))).collect(),
                };
                let next = sibs.iter().copied().filter(|&c| a[c].span.0 as usize >= content_end).min_by_key(|&c| a[c].span.0);
                let prev = sibs.iter().copied().filter(|&c| a[c].span.1 as usize <= ls).max_by_key(|&c| a[c].span.1);
                let (pick, which) = match (next, prev) {
                    (Some(n), _) => (n, "next"),
                    (None, Some(pv)) => (pv, "previous"),
                    _ => return Err(format!("{rel}: line {l} is blank or a comment and {} has no statement at that depth", d.qname)),
                };
                let sp = a[pick].span.0 as usize..a[pick].span.1 as usize;
                note = Some(format!("line {l} is {}: anchored on the {which} statement (line {})", if blank { "blank" } else { "a comment" }, p.lines.line(sp.start)));
                return Ok((sp, note));
            }
            off
        }
        Sel::Contains(t) => {
            let t = to_lf(t);
            if t.is_empty() {
                return Err(format!("{rel}: `contains` must not be empty"));
            }
            bs + 1 + p.text[bs + 1..be].find(t.as_str()).ok_or_else(|| format!("{rel}: no statement in {} contains `{t}`", d.qname))?
        }
    };
    (0..a.len())
        .filter(|&i| {
            let (s, e) = (a[i].span.0 as usize, a[i].span.1 as usize);
            s >= bs + 1 && e <= be && s <= off && off < e && !is_comment(i)
        })
        .min_by_key(|&i| a[i].span.1 - a[i].span.0)
        .map(|i| (a[i].span.0 as usize..a[i].span.1 as usize, note.take()))
        .ok_or_else(|| format!("{rel}: no statement found at that position in {}", d.qname))
}

/// `name:LINE` -> (name, Some(LINE)); anything else unchanged.
fn split_line_sel(s: &str) -> (&str, Option<usize>) {
    match s.rsplit_once(':') {
        Some((n, l)) if !n.is_empty() && !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()) => (n, l.parse().ok()),
        _ => (s, None),
    }
}

fn op_insert(w: &mut Work, root: &Root, path: &str, text: &str, at: &InsertAt) -> Res<Focus> {
    let (rel, p) = w.open(root, path)?;
    let lang = lang_of(&rel)?;
    let text = to_lf(text);
    let b = Block::Raw(&text);
    let stmt_notes = std::cell::RefCell::new(Vec::<String>::new());
    let stmt = |name: &str, sel: Sel| -> Res<Range<usize>> {
        let (r, n) = stmt_span(&p, &rel, unique(&p, &rel, name)?, &sel)?;
        stmt_notes.borrow_mut().extend(n);
        Ok(r)
    };
    let (new, r) = match at {
        InsertAt::After(n) | InsertAt::Before(n) if split_line_sel(n).1.is_some() => {
            let (name, line) = split_line_sel(n);
            let line = line.ok_or_else(|| format!("{n}: missing line selector"))?;
            let s = stmt(name, Sel::Line(line))?;
            if matches!(at, InsertAt::After(_)) { ins_after_span(&p, s, None, &b) } else { ins_before_span(&p, s, None, &b) }
        }
        InsertAt::After(n) => {
            let d = unique(&p, &rel, n)?;
            ins_after_span(&p, d.start..d.end, Some(d), &b)
        }
        InsertAt::Before(n) => {
            let d = unique(&p, &rel, n)?;
            ins_before_span(&p, d.start..d.end, Some(d), &b)
        }
        InsertAt::AfterText(n, t) => ins_after_span(&p, stmt(n, Sel::Contains(t))?, None, &b),
        InsertAt::BeforeText(n, t) => ins_before_span(&p, stmt(n, Sel::Contains(t))?, None, &b),
        InsertAt::Inside(n, end) => ins_inside(&p, unique(&p, &rel, n)?, lang, &b, *end).map_err(|e| format!("{rel}: {e}"))?,
    };
    w.stmt_notes.extend(stmt_notes.into_inner());
    w.set(&rel, new);
    Ok((rel, r))
}

/// Build an `InsertAt` from the tool arguments.
pub fn insert_at(after: Option<&str>, before: Option<&str>, inside: Option<&str>, contains: Option<&str>, position_end: bool) -> Res<InsertAt> {
    let s = |x: Option<&str>| x.map(str::to_string);
    match (s(after), s(before), s(inside), s(contains)) {
        (Some(n), None, None, None) => Ok(InsertAt::After(n)),
        (None, Some(n), None, None) => Ok(InsertAt::Before(n)),
        (None, None, Some(n), None) => Ok(InsertAt::Inside(n, position_end)),
        (Some(n), None, None, Some(t)) if split_line_sel(&n).1.is_none() => Ok(InsertAt::AfterText(n, t)),
        (None, Some(n), None, Some(t)) if split_line_sel(&n).1.is_none() => Ok(InsertAt::BeforeText(n, t)),
        (_, _, _, Some(_)) => Err("`contains` goes with exactly one of `after`/`before` holding a plain declaration name (not name:LINE, not `inside`)".to_string()),
        _ => Err("give exactly one of `after`, `before`, `inside`".to_string()),
    }
}

fn op_delete(w: &mut Work, root: &Root, path: &str, name: &str) -> Res<()> {
    let (rel, p) = w.open(root, path)?;
    let d = unique(&p, &rel, name)?;
    let (new, _) = remove_range(&p.text, d.start..d.end);
    w.set(&rel, new);
    Ok(())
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

/// (focus, identifier renamed, whether the rename was scope-resolved)
fn op_rename(w: &mut Work, root: &Root, path: &str, name: &str, new_name: &str) -> Res<(Focus, String, bool)> {
    check_ident(new_name)?;
    let (rel, p) = w.open(root, path)?;
    let lang = lang_of(&rel)?;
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
    w.set(&rel, new);
    Ok(((rel, focus), word.to_string(), scoped))
}

/// Same-named identifiers in files other than `skip` (not changed).
fn other_file_matches(root: &Root, skip: &dyn Fn(&str) -> bool, word: &str, out: &mut Vec<RefSite>) {
    for f in root.source_files() {
        if skip(&f) {
            continue;
        }
        let Ok((text, _)) = root.read(&f) else { continue };
        let ls = Lines::new(&text);
        for o in word_matches(&text, word) {
            if out.len() >= MATCH_CAP {
                return;
            }
            out.push(site(&f, &ls, &text, o, false));
        }
    }
}

const OTHER_FILES_NOTE: &str = "textual_matches in other files were NOT changed; review them";

// ---------------------------------------------------------------------------
// Tools

/// Replace a declaration. The replaced range is its full anchor span (doc
/// comments, attributes and `export` included): `new_text` must contain them
/// to keep them. Indentation is adapted to the declaration's position.
pub fn replace_symbol(root: &Root, path: &str, name: &str, new_text: &str, dry_run: bool) -> Res<EditResult> {
    let mut w = Work::default();
    let f = op_replace(&mut w, root, path, name, new_text)?;
    finish(root, w, dry_run, Some(f))
}

/// Exact-substring replace inside one declaration's span: the default tool for
/// small changes. `old` must occur once (or pick `occurrence`, 1-based).
pub fn edit_in_symbol(root: &Root, path: &str, name: &str, old: &str, new: &str, occurrence: Option<usize>, dry_run: bool) -> Res<EditResult> {
    let mut w = Work::default();
    let f = op_edit_in(&mut w, root, path, name, old, new, occurrence)?;
    finish(root, w, dry_run, Some(f))
}

/// Where `insert` puts its text.
#[derive(Debug, Clone)]
pub enum InsertAt {
    /// After a declaration (`name`), or after the statement on a line inside
    /// one (`name:LINE`).
    After(String),
    Before(String),
    /// After / before the first statement of the declaration containing the text.
    AfterText(String, String),
    BeforeText(String, String),
    /// Into the body of the named declaration, at the end (true) or start.
    Inside(String, bool),
}

pub fn insert(root: &Root, path: &str, text: &str, at: InsertAt, dry_run: bool) -> Res<EditResult> {
    let mut w = Work::default();
    let f = op_insert(&mut w, root, path, text, &at)?;
    let notes = std::mem::take(&mut w.stmt_notes);
    let mut res = finish(root, w, dry_run, Some(f))?;
    res.note = (!notes.is_empty()).then(|| notes.join("; "));
    Ok(res)
}

/// Delete a declaration with its doc comments, whole lines like the editor.
pub fn delete_symbol(root: &Root, path: &str, name: &str, dry_run: bool) -> Res<EditResult> {
    let mut w = Work::default();
    op_delete(&mut w, root, path, name)?;
    finish(root, w, dry_run, None)
}

/// Scope-aware in-file rename of a declaration; same-named identifiers in
/// other files are reported (`textual_matches`), not changed.
pub fn rename(root: &Root, path: &str, name: &str, new_name: &str, dry_run: bool) -> Res<EditResult> {
    let mut w = Work::default();
    let (f, word, scoped) = op_rename(&mut w, root, path, name, new_name)?;
    let rel = f.0.clone();
    let mut res = finish(root, w, dry_run, Some(f))?;
    other_file_matches(root, &|f| f == rel, &word, &mut res.textual_matches);
    let mut notes = Vec::new();
    if !scoped {
        notes.push("not scope-resolvable: renamed every same-named identifier in the file".to_string());
    }
    if !res.textual_matches.is_empty() {
        notes.push(OTHER_FILES_NOTE.to_string());
    }
    res.note = (!notes.is_empty()).then(|| notes.join("; "));
    Ok(res)
}

/// Move a declaration (with its doc comment) after another declaration in the
/// same file, or into `to_path` (after `after`, else appended). In a nimt repo
/// the move is recorded as an intent so the next commit keeps its identity.
///
/// Moving to another file also rewrites imports (`update_imports`, see
/// `crate::imports`): TS `import`/`export` statements, Rust `use` paths.
pub fn move_symbol(root: &Root, path: &str, name: &str, to_path: Option<&str>, after: Option<&str>, update_imports: bool, dry_run: bool) -> Res<EditResult> {
    let mut w = Work::default();
    let (f, intent) = op_move(&mut w, root, path, name, to_path, after, update_imports)?;
    let notes = std::mem::take(&mut w.notes);
    let mut res = finish(root, w, dry_run, Some(f))?;
    res.imports_updated = notes;
    if let Some(i) = intent {
        res.intent_recorded = (!dry_run).then(|| nimt_store::Repo::open(root.dir()).and_then(|r| r.record_intent(i)).is_ok());
    }
    Ok(res)
}

fn op_move(w: &mut Work, root: &Root, path: &str, name: &str, to_path: Option<&str>, after: Option<&str>, update_imports: bool) -> Res<(Focus, Option<Intent>)> {
    let (rel, p) = w.open(root, path)?;
    let crlf = w.get(&rel).is_some_and(|f| f.crlf);
    let pristine = w.pristine(&rel);
    let lang = lang_of(&rel)?;
    let d = unique(&p, &rel, name)?;
    let src_indent = indent_at(&p.text, d.start);
    let block = Block::Moved { text: &p.text[d.start..d.end], from: &src_indent };
    let (removed, _) = remove_range(&p.text, d.start..d.end);
    let to_rel = match to_path {
        Some(t) => Some(resolve_dest(root, t)?),
        None => None,
    };
    let same = to_rel.as_ref().is_none_or(|t| *t == rel);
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
        w.set(&rel, new);
        focus_file = rel.clone();
        focus = r;
    } else {
        let to_rel = to_rel.ok_or("give `after` (a declaration to move behind) or `to_path`")?;
        let dlang = Language::detect(Path::new(&to_rel)).ok_or_else(|| format!("{to_rel}: unsupported file type"))?;
        if dlang != lang {
            return Err(format!("{to_rel}: cannot move between different languages"));
        }
        let exists = w.ensure(root, &to_rel)?;
        let (dtext, dcrlf) = match w.get(&to_rel).filter(|_| exists) {
            Some(f) => (Some(f.cur.clone()), if f.cur.contains('\n') { f.crlf } else { crlf }),
            None => (None, crlf),
        };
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
        let (mut removed, mut new, mut r) = (removed, new, r);
        if update_imports && d.qname == d.name {
            let mv = crate::imports::Move { src: &rel, dst: &to_rel, name: &d.name, kind: &d.kind, moved: &p.text[d.start..d.end], src_orig: &p.text, moved_range: d.start..d.end };
            let cur = |f: &str| w.text_of(root, f);
            let rw = crate::imports::rewrite_move(root, &cur, &mv, removed, new)?;
            w.notes.extend(rw.notes);
            let mut it = rw.texts.into_iter();
            removed = it.next().ok_or("rewrite_move: missing source text")?.1;
            new = it.next().ok_or("rewrite_move: missing destination text")?.1;
            for (f, t) in it {
                w.ensure(root, &f)?;
                w.set(&f, t);
            }
            if let Some(pd) = parse_file(new.clone(), lang) {
                let hits: Vec<&Decl> = find_decls(&pd, &d.name).into_iter().filter(|x| x.kind == d.kind && x.qname == x.name).collect();
                if let [h] = hits.as_slice() {
                    r = h.start..h.end;
                }
            }
        }
        w.set(&rel, removed);
        if exists {
            w.set(&to_rel, new);
            if let Some(f) = w.files.iter_mut().find(|f| f.rel == to_rel) {
                f.crlf = dcrlf;
            }
        } else {
            w.create(&to_rel, lang, new, dcrlf);
        }
        focus_file = to_rel;
        focus = r;
    }
    // The intent pins HEAD identity of the anchor as it is on disk: only
    // meaningful when this file was not edited earlier in the batch.
    let intent = if pristine { move_intent(root, &rel, &p, d, &focus_file) } else { None };
    Ok(((focus_file, focus), intent))
}

// ---------------------------------------------------------------------------
// apply_edits

/// One step of `apply_edits`; `op` selects the tool and the other fields are
/// that tool's arguments.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    ReplaceSymbol { path: String, name: String, new_text: String },
    EditInSymbol { path: String, name: String, old: String, new: String, occurrence: Option<usize> },
    Insert {
        path: String,
        text: String,
        after: Option<String>,
        before: Option<String>,
        inside: Option<String>,
        contains: Option<String>,
        position: Option<String>,
    },
    DeleteSymbol { path: String, name: String },
    Rename { path: String, name: String, new_name: String },
    MoveSymbol { path: String, name: String, to_path: Option<String>, after: Option<String>, update_imports: Option<bool> },
}

impl Op {
    fn label(&self) -> &'static str {
        match self {
            Op::ReplaceSymbol { .. } => "replace_symbol",
            Op::EditInSymbol { .. } => "edit_in_symbol",
            Op::Insert { .. } => "insert",
            Op::DeleteSymbol { .. } => "delete_symbol",
            Op::Rename { .. } => "rename",
            Op::MoveSymbol { .. } => "move_symbol",
        }
    }
}

/// Apply `ops` in order on in-memory texts (names are re-resolved against the
/// evolving text), validate every touched file once against its original, then
/// write all files together. Any failure leaves every file untouched.
pub fn apply_edits(root: &Root, ops: &[Op], dry_run: bool) -> Res<EditResult> {
    if ops.is_empty() {
        return Err("apply_edits: `edits` is empty".to_string());
    }
    let mut w = Work::default();
    let mut intents = Vec::new();
    let mut words: Vec<(String, String)> = Vec::new(); // (file, renamed identifier)
    let mut touched: Vec<(usize, String)> = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        let fail = |e: String| format!("apply_edits refused at op {} ({}): {e}; nothing was written", i + 1, op.label());
        let rel = match op {
            Op::ReplaceSymbol { path, name, new_text } => op_replace(&mut w, root, path, name, new_text).map(|f| f.0),
            Op::EditInSymbol { path, name, old, new, occurrence } => op_edit_in(&mut w, root, path, name, old, new, *occurrence).map(|f| f.0),
            Op::Insert { path, text, after, before, inside, contains, position } => {
                let end = match position.as_deref() {
                    None | Some("end") => true,
                    Some("start") => false,
                    Some(o) => return Err(fail(format!("position must be \"start\" or \"end\", got `{o}`"))),
                };
                insert_at(after.as_deref(), before.as_deref(), inside.as_deref(), contains.as_deref(), end)
                    .and_then(|at| op_insert(&mut w, root, path, text, &at))
                    .map(|f| f.0)
            }
            Op::DeleteSymbol { path, name } => op_delete(&mut w, root, path, name).and_then(|_| root.resolve(path).map(|x| x.1)),
            Op::Rename { path, name, new_name } => op_rename(&mut w, root, path, name, new_name).map(|(f, word, _)| {
                words.push((f.0.clone(), word));
                f.0
            }),
            Op::MoveSymbol { path, name, to_path, after, update_imports } => op_move(&mut w, root, path, name, to_path.as_deref(), after.as_deref(), update_imports.unwrap_or(true)).map(|(f, intent)| {
                intents.extend(intent);
                f.0
            }),
        }
        .map_err(fail)?;
        touched.push((i + 1, rel));
        if let Op::MoveSymbol { path, .. } = op {
            if let Ok((_, src)) = root.resolve(path) {
                touched.push((i + 1, src));
            }
        }
    }
    let import_notes = std::mem::take(&mut w.notes);
    let stmt_notes = std::mem::take(&mut w.stmt_notes);
    let mut res = commit(root, w.changes(), dry_run, None).map_err(|e| {
        let culprit: Vec<String> = touched
            .iter()
            .filter(|(_, rel)| e.starts_with(&format!("{rel}:")))
            .map(|(i, _)| format!("#{i} ({})", ops[i - 1].label()))
            .collect();
        if culprit.is_empty() {
            format!("apply_edits refused: {e}")
        } else {
            let mut seen = culprit;
            seen.dedup();
            format!("apply_edits refused: {e}; ops touching that file: {}; nothing was written", seen.join(", "))
        }
    })?;
    if !dry_run && !intents.is_empty() {
        let repo = nimt_store::Repo::open(root.dir());
        res.intent_recorded = Some(match repo {
            Ok(r) => intents.into_iter().all(|i| r.record_intent(i).is_ok()),
            Err(_) => false,
        });
    }
    res.imports_updated = import_notes;
    let files = res.files.clone();
    for (_, word) in &words {
        other_file_matches(root, &|f| files.iter().any(|x| x == f), word, &mut res.textual_matches);
    }
    let mut note = format!("{} op(s) applied{}", ops.len(), if dry_run { " (dry run)" } else { "" });
    if !res.textual_matches.is_empty() {
        note.push_str("; ");
        note.push_str(OTHER_FILES_NOTE);
    }
    for n in stmt_notes {
        note.push_str("; ");
        note.push_str(&n);
    }
    res.note = Some(note);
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
    crate::tools::rel_path(root.dir(), &rel)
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
    let lang = lang_of(&rel)?;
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
