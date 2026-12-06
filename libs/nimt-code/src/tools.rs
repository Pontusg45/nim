//! Read tools for coding agents: declaration-level views of source files.
//!
//! Pure functions returning serde-serializable structs; the MCP server and the
//! `nimt code` CLI both print them as JSON. Lines are 1-based, columns are
//! 1-based byte offsets within the line.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use nimt_core::anchor::{anchor_tree, Anchor, AnchorTree};
use nimt_core::format::AstFile;
use nimt_core::parser::parse;
use nimt_core::spec::LanguageSpec;
use nimt_core::Language;
use serde::Serialize;

use crate::fuzzy::{fuzzy_score, list_files};
use crate::scope::rename_sites;

type Res<T> = Result<T, String>;

const FILE_CAP: usize = 20_000;
const BODY_KINDS: &[&str] = &[
    "statement_block",
    "class_body",
    "block",
    "declaration_list",
    "field_declaration_list",
    "enum_body",
    "enum_variant_list",
    "interface_body",
    "object_type",
];

// ---------------------------------------------------------------------------
// Root and paths

/// `p` relative to `root`, `/`-separated. Errors (rather than panics) when `p`
/// is not under `root`.
pub(crate) fn rel_path(root: &Path, p: &Path) -> Res<String> {
    let rel = p.strip_prefix(root).map_err(|_| format!("{}: not under {}", p.display(), root.display()))?;
    Ok(rel.to_string_lossy().replace('\\', "/"))
}

/// The directory tools operate in; paths may not escape it.
#[derive(Debug, Clone)]
pub struct Root {
    dir: PathBuf,
}

impl Root {
    /// `dir` (or the working directory) — the nimt repo root when inside one.
    pub fn detect(dir: Option<&Path>) -> Res<Root> {
        let start = match dir {
            Some(d) => d.to_path_buf(),
            None => std::env::current_dir().map_err(|e| e.to_string())?,
        };
        let start = start.canonicalize().map_err(|e| format!("{}: {e}", start.display()))?;
        let dir = match nimt_store::repo::Repo::open(&start) {
            Ok(r) => r.root().to_path_buf(),
            Err(_) => start,
        };
        // Canonical once, so `rel_path` can strip it from canonical paths.
        let dir = dir.canonicalize().map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Root { dir })
    }

    /// Use `dir` exactly as the root (no repo discovery).
    pub fn exact(dir: &Path) -> Res<Root> {
        Ok(Root { dir: dir.canonicalize().map_err(|e| format!("{}: {e}", dir.display()))? })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Absolute path and `/`-separated relative path of `p` (relative to the
    /// root, or absolute inside it). Rejects anything escaping the root.
    pub(crate) fn resolve(&self, p: &str) -> Res<(PathBuf, String)> {
        let path = Path::new(p);
        let joined = if path.is_absolute() { path.to_path_buf() } else { self.dir.join(path) };
        let canon = joined.canonicalize().map_err(|_| format!("{p}: not found"))?;
        if !canon.starts_with(&self.dir) {
            return Err(format!("{p}: outside the root"));
        }
        let rel = rel_path(&self.dir, &canon)?;
        Ok((canon, if rel.is_empty() { ".".into() } else { rel }))
    }

    pub(crate) fn read(&self, rel: &str) -> Res<(String, Language)> {
        let abs = self.dir.join(rel);
        let lang = Language::detect(&abs).ok_or_else(|| format!("{rel}: unsupported file type (TypeScript, TSX, JavaScript, JSX, Rust only)"))?;
        let text = std::fs::read_to_string(&abs).map_err(|e| format!("{rel}: {e}"))?;
        Ok((text, lang))
    }

    pub(crate) fn source_files(&self) -> Vec<String> {
        list_files(&self.dir, FILE_CAP).into_iter().filter(|f| Language::detect(Path::new(f)).is_some()).collect()
    }
}

// ---------------------------------------------------------------------------
// Declarations

#[derive(Debug, Clone)]
pub(crate) struct Decl {
    pub(crate) name: String,
    pub(crate) qname: String,
    pub(crate) kind: String,
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// Byte range of the body, braces included, when the declaration has one.
    pub(crate) body: Option<(usize, usize)>,
    pub(crate) children: Vec<Decl>,
}

pub(crate) struct Lines {
    pub(crate) starts: Vec<usize>,
}

impl Lines {
    pub(crate) fn new(text: &str) -> Lines {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Lines { starts }
    }
    /// 1-based line of a byte offset.
    pub(crate) fn line(&self, off: usize) -> usize {
        self.starts.partition_point(|&s| s <= off)
    }
    fn col(&self, off: usize) -> usize {
        off - self.starts[self.line(off) - 1] + 1
    }
    fn offset(&self, line: usize, col: usize) -> Option<usize> {
        Some(self.starts.get(line.checked_sub(1)?)? + col.saturating_sub(1))
    }
}

pub(crate) struct Parsed {
    pub(crate) text: String,
    pub(crate) lines: Lines,
    pub(crate) tree: AnchorTree,
    pub(crate) decls: Vec<Decl>,
}

struct Walker<'a> {
    a: &'a [Anchor],
    ast: &'a AstFile,
    spec: &'a LanguageSpec,
}

impl Walker<'_> {
    fn listed(&self, i: usize) -> bool {
        let a = self.a;
        let Some(name) = &a[i].name else { return false };
        let wrapper = self.spec.names_via_child(&a[i].kind) && a[i].children.iter().any(|&c| a[c].name.as_ref() == Some(name));
        self.spec.is_decl(&a[i].kind) && !wrapper
    }

    fn walk(&self, ids: &[usize], prefix: &str, parent_kind: &str, out: &mut Vec<Decl>) {
        let a = self.a;
        for &i in ids {
            if !self.listed(i) {
                self.walk(&a[i].children, prefix, parent_kind, out);
                continue;
            }
            // Locals of a function body are not part of the outline.
            let local = matches!(a[i].kind.as_str(), "lexical_declaration" | "variable_declaration" | "let_declaration");
            if local && (parent_kind.contains("function") || parent_kind.contains("method")) {
                continue;
            }
            let name = a[i].name.clone().unwrap_or_default();
            let qname = if prefix.is_empty() { name.clone() } else { format!("{prefix}.{name}") };
            // Include a borrowing wrapper (`export function f`) and its prefix.
            let (mut start, mut end) = (a[i].span.0 as usize, a[i].span.1 as usize);
            if let Some(p) = a[i].parent {
                if self.spec.names_via_child(&a[p].kind) && a[p].name == a[i].name {
                    start = start.min(a[p].span.0 as usize);
                    end = end.max(a[p].span.1 as usize);
                }
            }
            let body_of = |node: u32| {
                self.ast.children(node).find_map(|c| {
                    let n = &self.ast.nodes[c as usize];
                    self.ast.kind_str(n).filter(|k| BODY_KINDS.contains(k)).map(|_| (n.span_start as usize, n.span_end as usize))
                })
            };
            let mut body = body_of(a[i].node);
            // `const f = (x) => {…}` / `const f = function () {…}`: the function's block is the body.
            if body.is_none() && matches!(a[i].kind.as_str(), "lexical_declaration" | "variable_declaration") {
                body = self.ast.children(a[i].node).find_map(|vd| {
                    let vn = &self.ast.nodes[vd as usize];
                    if self.ast.kind_str(vn) != Some("variable_declarator") {
                        return None;
                    }
                    self.ast.children(vd).find_map(|f| {
                        let fnode = &self.ast.nodes[f as usize];
                        let k = self.ast.kind_str(fnode)?;
                        matches!(k, "arrow_function" | "function_expression" | "function" | "generator_function").then(|| body_of(f)).flatten()
                    })
                });
            }
            let mut children = Vec::new();
            self.walk(&a[i].children, &qname, &a[i].kind, &mut children);
            out.push(Decl { name, qname, kind: a[i].kind.clone(), start, end, body, children });
        }
    }
}

pub(crate) fn parse_file(text: String, lang: Language) -> Option<Parsed> {
    let ast = parse(&text, lang).ok()?;
    let tree = anchor_tree(&ast);
    let mut decls = Vec::new();
    Walker { a: &tree.anchors, ast: &ast, spec: lang.spec() }.walk(&tree.roots, "", "", &mut decls);
    sort_decls(&mut decls);
    let lines = Lines::new(&text);
    Some(Parsed { text, lines, tree, decls })
}

fn sort_decls(d: &mut [Decl]) {
    d.sort_by_key(|x| x.start);
    for x in d {
        sort_decls(&mut x.children);
    }
}

pub(crate) fn flatten<'a>(d: &'a [Decl], out: &mut Vec<&'a Decl>) {
    for x in d {
        out.push(x);
        flatten(&x.children, out);
    }
}

pub(crate) fn load(root: &Root, path: &str) -> Res<(String, Parsed)> {
    let (_, rel) = root.resolve(path)?;
    let (text, lang) = root.read(&rel)?;
    let p = parse_file(text, lang).ok_or_else(|| format!("{rel}: could not parse"))?;
    Ok((rel, p))
}

// ---------------------------------------------------------------------------
// outline

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OutlineNode {
    pub name: String,
    pub kind: String,
    pub start_line: usize,
    pub end_line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    pub children: Vec<OutlineNode>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileOutline {
    pub path: String,
    pub declarations: Vec<OutlineNode>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutlineResult {
    pub files: Vec<FileOutline>,
    pub truncated: bool,
}

/// Start of the declaration proper: after doc comments and attributes.
fn code_start(p: &Parsed, d: &Decl) -> usize {
    let mut pos = d.start;
    for line in p.text[d.start..d.end].split_inclusive('\n') {
        let t = line.trim_start();
        if t.starts_with("//") || t.starts_with("#[") || t.starts_with("/*") || t.starts_with('*') {
            pos += line.len();
        } else {
            return pos + (line.len() - t.len());
        }
    }
    d.start
}

fn signature(p: &Parsed, d: &Decl) -> String {
    let start = code_start(p, d);
    match d.body {
        Some((b, _)) if b > start => format!("{} {{ … }}", p.text[start..b].trim_end()),
        _ => {
            let t = &p.text[start..d.end];
            let first = t.lines().next().unwrap_or("");
            if t.lines().count() > 1 { format!("{} …", first.trim_end()) } else { first.to_string() }
        }
    }
}

pub(crate) fn end_line(p: &Parsed, d: &Decl) -> usize {
    p.lines.line(d.end.saturating_sub(1).max(d.start))
}

fn to_node(p: &Parsed, d: &Decl, skeleton: bool, budget: &mut usize) -> Option<OutlineNode> {
    if *budget == 0 {
        return None;
    }
    *budget -= 1;
    let children = d.children.iter().map_while(|c| to_node(p, c, skeleton, budget)).collect();
    Some(OutlineNode {
        name: d.name.clone(),
        kind: d.kind.clone(),
        start_line: p.lines.line(d.start),
        end_line: end_line(p, d),
        signature: skeleton.then(|| signature(p, d)),
        children,
    })
}

/// Declarations tree of a file, or of every TS/TSX/JS/Rust file under a directory.
pub fn outline(root: &Root, path_or_dir: &str, skeleton: bool, max_results: usize) -> Res<OutlineResult> {
    let (abs, rel) = root.resolve(path_or_dir)?;
    let is_dir = abs.is_dir();
    let files: Vec<String> = if is_dir {
        let prefix = if rel == "." { String::new() } else { format!("{rel}/") };
        root.source_files().into_iter().filter(|f| f.starts_with(&prefix)).collect()
    } else {
        vec![rel]
    };
    let mut budget = max_results;
    let mut out = Vec::new();
    let mut truncated = false;
    for f in files {
        if budget == 0 {
            truncated = true;
            break;
        }
        let (text, lang) = match root.read(&f) {
            Ok(v) => v,
            Err(e) if !is_dir => return Err(e),
            Err(_) => continue,
        };
        let Some(p) = parse_file(text, lang) else { continue };
        if p.decls.is_empty() && is_dir {
            continue;
        }
        let declarations: Vec<OutlineNode> = p.decls.iter().map_while(|d| to_node(&p, d, skeleton, &mut budget)).collect();
        if declarations.len() < p.decls.len() || budget == 0 {
            truncated = true;
        }
        out.push(FileOutline { path: f, declarations });
    }
    Ok(OutlineResult { files: out, truncated })
}

// ---------------------------------------------------------------------------
// symbol

#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub name: String,
    pub kind: String,
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SymbolResult {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub truncated: bool,
    /// Set when `name` matched several declarations (none returned).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<Candidate>,
}

pub(crate) fn find_decls<'a>(p: &'a Parsed, name: &str) -> Vec<&'a Decl> {
    let mut all = Vec::new();
    flatten(&p.decls, &mut all);
    let exact: Vec<&Decl> = all.iter().copied().filter(|d| d.qname == name).collect();
    if !exact.is_empty() {
        return exact;
    }
    let suffix = format!(".{name}");
    all.into_iter().filter(|d| d.qname.ends_with(&suffix)).collect()
}

/// Up to 5 qualified names resembling `query`: same last segment or suffix
/// matches first, then fuzzy matches, then close spellings.
pub(crate) fn similar_names(query: &str, names: Vec<&str>) -> Vec<String> {
    let mut names: Vec<&str> = names;
    names.sort_unstable();
    names.dedup();
    let q = query.rsplit('.').next().unwrap_or(query).to_lowercase();
    let mut out: Vec<String> = Vec::new();
    let mut add = |n: &str| {
        if out.len() < 5 && !out.iter().any(|o| o == n) {
            out.push(n.to_string());
        }
    };
    for n in &names {
        let last = n.rsplit('.').next().unwrap_or(n).to_lowercase();
        if last == q || n.to_lowercase().ends_with(&query.to_lowercase()) {
            add(n);
        }
    }
    let owned: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    for i in crate::fuzzy::rank(query, &owned, 5) {
        add(&owned[i]);
    }
    let mut close: Vec<(f32, &str)> = names
        .iter()
        .filter_map(|n| {
            let last = n.rsplit('.').next().unwrap_or(n).to_lowercase();
            let r = similar::TextDiff::from_chars(q.as_str(), last.as_str()).ratio();
            (r >= 0.6).then_some((r, *n))
        })
        .collect();
    close.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(b.1)));
    for (_, n) in close {
        add(n);
    }
    out
}

/// `no declaration named X; did you mean A, B?` for a name lookup in `p`.
pub(crate) fn not_found(p: &Parsed, rel: &str, name: &str) -> String {
    let mut all = Vec::new();
    flatten(&p.decls, &mut all);
    let sug = similar_names(name, all.iter().map(|d| d.qname.as_str()).collect());
    if sug.is_empty() {
        format!("{rel}: no declaration named {name}")
    } else {
        format!("{rel}: no declaration named {name}; did you mean {}?", sug.join(", "))
    }
}

pub(crate) fn candidate(p: &Parsed, d: &Decl) -> Candidate {
    Candidate { name: d.qname.clone(), kind: d.kind.clone(), start_line: p.lines.line(d.start), end_line: end_line(p, d) }
}

/// Full text of one declaration (with its doc comments and attributes),
/// addressed by qualified dotted name (`Cart.checkout`) or a unique suffix.
pub fn symbol(root: &Root, path: &str, name: &str, max_lines: usize) -> Res<SymbolResult> {
    let (rel, p) = load(root, path)?;
    let hits = find_decls(&p, name);
    let mut res = SymbolResult {
        path: rel,
        name: None,
        kind: None,
        start_line: None,
        end_line: None,
        text: None,
        truncated: false,
        candidates: Vec::new(),
    };
    match hits.as_slice() {
        [] => return Err(not_found(&p, &res.path, name)),
        [d] => {
            let c = candidate(&p, d);
            let lines: Vec<&str> = p.text[d.start..d.end].lines().collect();
            res.truncated = lines.len() > max_lines;
            res.text = Some(lines[..lines.len().min(max_lines)].join("\n"));
            res.name = Some(c.name);
            res.kind = Some(c.kind);
            res.start_line = Some(c.start_line);
            res.end_line = Some(c.end_line);
        }
        many => res.candidates = many.iter().map(|d| candidate(&p, d)).collect(),
    }
    Ok(res)
}

// ---------------------------------------------------------------------------
// find_symbol

#[derive(Debug, Clone, Serialize)]
pub struct SymbolHit {
    pub name: String,
    pub kind: String,
    pub path: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct FindResult {
    pub results: Vec<SymbolHit>,
    pub truncated: bool,
    /// Only when `results` is empty: similar declaration names.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub did_you_mean: Vec<String>,
}

#[derive(Debug, Clone)]
struct Entry {
    name: String,
    qname: String,
    kind: String,
    line: usize,
}

/// Files larger than this are not indexed.
const INDEX_MAX_BYTES: u64 = 1_000_000;

type FileEntries = (SystemTime, Vec<Entry>);

fn index_file(root: &Root, f: &str) -> Vec<Entry> {
    root.read(f)
        .ok()
        .and_then(|(text, lang)| parse_file(text, lang))
        .map(|p| {
            let mut all = Vec::new();
            flatten(&p.decls, &mut all);
            all.iter().map(|d| Entry { name: d.name.clone(), qname: d.qname.clone(), kind: d.kind.clone(), line: p.lines.line(d.start) }).collect()
        })
        .unwrap_or_default()
}

/// Parse the files of `current` whose mtime differs from `known`, in parallel.
fn build_entries(root: &Root, current: &[String], known: &HashMap<String, FileEntries>) -> Vec<(String, FileEntries)> {
    use rayon::prelude::*;
    let stale: Vec<(&String, SystemTime, u64)> = current
        .iter()
        .filter_map(|f| {
            let m = std::fs::metadata(root.dir.join(f)).ok()?;
            let t = m.modified().ok()?;
            (!known.get(f).is_some_and(|(k, _)| *k == t)).then_some((f, t, m.len()))
        })
        .collect();
    stale
        .into_par_iter()
        .map(|(f, t, len)| (f.clone(), (t, if len > INDEX_MAX_BYTES { Vec::new() } else { index_file(root, f) })))
        .collect()
}

/// In-memory declaration index of a root, refreshed by file mtime.
pub struct SymbolIndex {
    root: Root,
    files: HashMap<String, FileEntries>,
    warming: Option<std::thread::JoinHandle<Vec<(String, FileEntries)>>>,
}

impl SymbolIndex {
    pub fn new(root: Root) -> SymbolIndex {
        SymbolIndex { root, files: HashMap::new(), warming: None }
    }

    /// Start building the index on a background thread (picked up by the next
    /// `refresh`/`find`).
    pub fn warm(&mut self) {
        if self.warming.is_some() || !self.files.is_empty() {
            return;
        }
        let root = self.root.clone();
        self.warming = Some(std::thread::spawn(move || {
            let current = root.source_files();
            build_entries(&root, &current, &HashMap::new())
        }));
    }

    /// Re-read files whose mtime changed; drop deleted ones.
    pub fn refresh(&mut self) {
        if let Some(h) = self.warming.take() {
            if let Ok(built) = h.join() {
                self.files.extend(built);
            }
        }
        let current = self.root.source_files();
        let keep: std::collections::HashSet<&String> = current.iter().collect();
        self.files.retain(|f, _| keep.contains(f));
        let built = build_entries(&self.root, &current, &self.files);
        self.files.extend(built);
    }

    /// Declarations matching `query` (fuzzy, on the qualified name), best first.
    pub fn find(&mut self, query: &str, max_results: usize) -> FindResult {
        self.refresh();
        let mut scored: Vec<(i32, &String, &Entry)> = Vec::new();
        for (path, (_, entries)) in &self.files {
            for e in entries {
                // The bare name counts most; the qualified name lets `Cart.add` match.
                let s = [fuzzy_score(query, &e.name).map(|s| s + 200), fuzzy_score(query, &e.qname)].into_iter().flatten().max();
                if let Some(s) = s {
                    let exact = if e.name.eq_ignore_ascii_case(query) || e.qname.eq_ignore_ascii_case(query) { 100_000 } else { 0 };
                    scored.push((s + exact, path, e));
                }
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)).then_with(|| a.2.line.cmp(&b.2.line)));
        let truncated = scored.len() > max_results;
        let results: Vec<SymbolHit> = scored
            .into_iter()
            .take(max_results)
            .map(|(_, path, e)| SymbolHit { name: e.qname.clone(), kind: e.kind.clone(), path: path.clone(), line: e.line })
            .collect();
        let did_you_mean = if results.is_empty() {
            let names: Vec<&str> = self.files.values().flat_map(|(_, es)| es.iter().map(|e| e.qname.as_str())).collect();
            similar_names(query, names)
        } else {
            Vec::new()
        };
        FindResult { results, truncated, did_you_mean }
    }
}

/// One-shot `SymbolIndex::find`.
pub fn find_symbol(root: &Root, query: &str, max_results: usize) -> FindResult {
    SymbolIndex::new(root.clone()).find(query, max_results)
}

// ---------------------------------------------------------------------------
// context

#[derive(Debug, Clone, Serialize)]
pub struct Statement {
    pub kind: String,
    pub start_line: usize,
    pub end_line: usize,
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContextResult {
    pub path: String,
    pub line: usize,
    /// Enclosing declarations, outermost first.
    pub chain: Vec<Candidate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement: Option<Statement>,
}

const STATEMENT_LINES: usize = 40;

/// What encloses `line`: the declaration chain and the innermost statement.
pub fn context(root: &Root, path: &str, line: usize) -> Res<ContextResult> {
    let (rel, p) = load(root, path)?;
    if line == 0 || line > p.lines.starts.len() {
        return Err(format!("{rel}: line {line} out of range"));
    }
    // First non-blank byte of the line (else its start).
    let ls = p.lines.starts[line - 1];
    let le = p.lines.starts.get(line).copied().unwrap_or(p.text.len());
    let off = ls + p.text[ls..le].len() - p.text[ls..le].trim_start().len();
    let off = off.min(p.text.len().saturating_sub(1));
    let mut chain = Vec::new();
    let mut d: &[Decl] = &p.decls;
    while let Some(x) = d.iter().find(|x| x.start <= off && off < x.end) {
        chain.push(candidate(&p, x));
        d = &x.children;
    }
    let a = &p.tree.anchors;
    let inner = (0..a.len())
        .filter(|&i| (a[i].span.0 as usize) <= off && off < a[i].span.1 as usize)
        .min_by_key(|&i| a[i].span.1 - a[i].span.0);
    let statement = inner.map(|i| {
        let (s, e) = (a[i].span.0 as usize, a[i].span.1 as usize);
        let lines: Vec<&str> = p.text[s..e].lines().collect();
        Statement {
            kind: a[i].kind.clone(),
            start_line: p.lines.line(s),
            end_line: p.lines.line(e.saturating_sub(1).max(s)),
            truncated: lines.len() > STATEMENT_LINES,
            text: lines[..lines.len().min(STATEMENT_LINES)].join("\n"),
        }
    });
    Ok(ContextResult { path: rel, line, chain, statement })
}

// ---------------------------------------------------------------------------
// references

/// What `references` looks for.
#[derive(Debug, Clone)]
pub enum RefTarget {
    /// A (possibly dotted) name; the last segment is the identifier.
    Name(String),
    /// A 1-based line and column.
    Pos(usize, usize),
}

#[derive(Debug, Clone, Serialize)]
pub struct RefSite {
    pub path: String,
    pub line: usize,
    pub col: usize,
    pub text: String,
    /// True for scope-resolved sites in the file and for other files' uses that
    /// resolve through imports to the definition; false for textual matches.
    pub exact: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RefsResult {
    pub name: String,
    pub references: Vec<RefSite>,
    pub truncated: bool,
}

pub(crate) fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80
}

pub(crate) fn word_matches(text: &str, word: &str) -> Vec<usize> {
    let b = text.as_bytes();
    text.match_indices(word)
        .map(|(i, _)| i)
        .filter(|&i| (i == 0 || !is_ident(b[i - 1])) && b.get(i + word.len()).is_none_or(|&c| !is_ident(c)))
        .collect()
}

pub(crate) fn site(rel: &str, lines: &Lines, text: &str, off: usize, exact: bool) -> RefSite {
    let l = lines.line(off);
    let s = lines.starts[l - 1];
    let e = lines.starts.get(l).copied().unwrap_or(text.len());
    let t: String = text[s..e].trim().chars().take(200).collect();
    RefSite { path: rel.to_string(), line: l, col: lines.col(off), text: t, exact }
}

/// Uses of an identifier: scope-aware sites in `path` plus textual matches in
/// the other files of the root (`exact: false`).
pub fn references(root: &Root, path: &str, target: RefTarget, max_results: usize) -> Res<RefsResult> {
    let (rel, p) = load(root, path)?;
    let lang = Language::detect(Path::new(&rel)).ok_or_else(|| format!("{rel}: unsupported file type"))?;
    let (word, anchor_off) = match &target {
        RefTarget::Pos(line, col) => {
            let off = p.lines.offset(*line, *col).filter(|&o| o <= p.text.len()).ok_or_else(|| format!("{rel}: position out of range"))?;
            let b = p.text.as_bytes();
            let mut s = off;
            while s > 0 && is_ident(b[s - 1]) {
                s -= 1;
            }
            let mut e = off;
            while e < b.len() && is_ident(b[e]) {
                e += 1;
            }
            if s == e {
                return Err(format!("{rel}:{line}:{col}: no identifier there"));
            }
            (p.text[s..e].to_string(), Some(s))
        }
        RefTarget::Name(n) => {
            let w = n.rsplit('.').next().unwrap_or(n).to_string();
            let decl = find_decls(&p, n).first().map(|d| d.start);
            let hits = word_matches(&p.text, &w);
            // Anchor on the declaration's own identifier when it exists.
            let off = decl.and_then(|s| hits.iter().copied().find(|&h| h >= s)).or_else(|| hits.first().copied());
            (w, off)
        }
    };
    let mut refs = Vec::new();
    let mut in_file: Vec<usize> = Vec::new();
    let mut exact = false;
    if let Some(off) = anchor_off {
        if let Some(sites) = rename_sites(&p.text, lang, off) {
            in_file = sites.into_iter().map(|r| r.start).collect();
            exact = true;
        }
    }
    if !exact {
        in_file = word_matches(&p.text, &word);
    }
    for o in in_file {
        refs.push(site(&rel, &p.lines, &p.text, o, exact));
    }
    // Uses in other files that resolve through imports to this top-level
    // declaration are exact (aliases followed); other same-named hits stay textual.
    let mut resolved = if p.decls.iter().any(|d| d.name == word) { crate::imports::exact_sites(root, &rel, &word) } else { HashMap::new() };
    for f in root.source_files() {
        if f == rel {
            continue;
        }
        let Ok((text, _)) = root.read(&f) else { continue };
        let ex = resolved.remove(&f).unwrap_or_default();
        let mut offs: Vec<usize> = word_matches(&text, &word);
        offs.extend(ex.iter().copied());
        offs.sort_unstable();
        offs.dedup();
        if offs.is_empty() {
            continue;
        }
        let lines = Lines::new(&text);
        for o in offs {
            refs.push(site(&f, &lines, &text, o, ex.contains(&o)));
        }
    }
    let truncated = refs.len() > max_results;
    refs.truncate(max_results);
    Ok(RefsResult { name: word, references: refs, truncated })
}
