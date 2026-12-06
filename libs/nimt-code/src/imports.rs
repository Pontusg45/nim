//! Import resolution for TypeScript / TSX / JavaScript (relative specifiers only) and Rust
//! (the `mod` tree of a crate plus `use` paths).
//!
//! Two consumers: `references` marks cross-file uses `exact` when they resolve
//! to a definition (`exact_sites`), and `move_symbol` rewrites imports /
//! `use` paths (`rewrite_move`). Bare package specifiers, `#[path]` and
//! macro-generated modules are ignored.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

use nimt_core::text::line_start;
use nimt_core::Language;
use tree_sitter::Node;

use crate::scope::{external_refs, rename_sites};
use crate::tools::{find_decls, is_ident, parse_file, word_matches, Root};

type Res<T> = Result<T, String>;

/// File access: `cur` (texts of an in-flight edit) wins over the disk.
pub(crate) struct Files<'a> {
    pub root: &'a Root,
    pub cur: &'a dyn Fn(&str) -> Option<String>,
}

impl Files<'_> {
    fn exists(&self, rel: &str) -> bool {
        (self.cur)(rel).is_some() || self.root.dir().join(rel).is_file()
    }
    fn read(&self, rel: &str) -> Option<String> {
        (self.cur)(rel).or_else(|| std::fs::read_to_string(self.root.dir().join(rel)).ok())
    }
}

fn parse(text: &str, lang: Language) -> Option<tree_sitter::Tree> {
    nimt_core::parser::new_parser(lang)?.parse(text, None)
}

fn lang_of(rel: &str) -> Option<Language> {
    Language::detect(Path::new(rel))
}

fn is_ts(rel: &str) -> bool {
    matches!(lang_of(rel), Some(Language::TypeScript | Language::Tsx | Language::JavaScript))
}

fn txt<'a>(text: &'a str, n: Node) -> &'a str {
    &text[n.start_byte()..n.end_byte()]
}

fn rng(n: Node) -> Range<usize> {
    n.start_byte()..n.end_byte()
}

fn parent_dir(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |x| x.0)
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

fn normalize(path: &str) -> Option<String> {
    let mut out: Vec<&str> = Vec::new();
    for s in path.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            s => out.push(s),
        }
    }
    Some(out.join("/"))
}

// ---------------------------------------------------------------------------
// Text helpers


/// Remove `r`; when it leaves its line empty, the whole line goes. Returns the
/// new text and the position where the removed text was.
fn delete_range(text: &str, r: Range<usize>) -> (String, usize) {
    let ls = line_start(text, r.start);
    let le = text[r.end..].find('\n').map_or(text.len(), |p| r.end + p);
    let (s, e) = if text[ls..r.start].trim().is_empty() && text[r.end..le].trim().is_empty() {
        (ls, (le + 1).min(text.len()))
    } else {
        (r.start, r.end)
    };
    let mut out = text.to_string();
    out.replace_range(s..e, "");
    (out, s)
}

/// Remove item `idx` of a comma separated list whose items are `sibs`.
fn remove_list_item(text: &str, sibs: &[Range<usize>], idx: usize) -> String {
    let it = sibs[idx].clone();
    let b = text.as_bytes();
    let mut j = it.end;
    while j < b.len() && (b[j] as char).is_whitespace() {
        j += 1;
    }
    if b.get(j) == Some(&b',') {
        let mut end = j + 1;
        while end < b.len() && (b[end] == b' ' || b[end] == b'\t') {
            end += 1;
        }
        // Keep the next item on its own line when this one was alone on its.
        return delete_range(text, it.start..end).0;
    }
    let mut k = it.start;
    while k > 0 && (b[k - 1] as char).is_whitespace() {
        k -= 1;
    }
    if k > 0 && b[k - 1] == b',' {
        let mut out = text.to_string();
        out.replace_range(k - 1..it.end, "");
        return out;
    }
    delete_range(text, it).0
}

/// Offset of the declaration proper: past doc comments, comments, attributes
/// and decorators at the start of `s`.
fn head_offset(s: &str) -> usize {
    let mut i = 0;
    loop {
        let rest = &s[i..];
        let t = rest.trim_start();
        let at = i + (rest.len() - t.len());
        if t.starts_with("//") {
            i = at + t.find('\n').map_or(t.len(), |p| p + 1);
        } else if t.starts_with("/*") {
            i = at + t.find("*/").map_or(t.len(), |p| p + 2);
        } else if t.starts_with("#[") || t.starts_with('@') {
            let mut depth = 0i32;
            let mut end = t.len();
            let mut seen_open = false;
            for (k, c) in t.char_indices() {
                match c {
                    '[' | '(' => {
                        depth += 1;
                        seen_open = true;
                    }
                    ']' | ')' => {
                        depth -= 1;
                        if depth <= 0 && seen_open {
                            end = k + 1;
                            if t.starts_with('@') && t[end..].starts_with('(') {
                                continue;
                            }
                            break;
                        }
                    }
                    '\n' if t.starts_with('@') && !seen_open => {
                        end = k;
                        break;
                    }
                    _ => {}
                }
            }
            i = at + end;
        } else {
            return at;
        }
    }
}

/// Find the unique top-level declaration `name` in `text` and prefix its head
/// with `prefix` (e.g. `export ` / `pub(crate) `).
fn prefix_decl(text: &str, lang: Language, name: &str, kind: &str, prefix: &str) -> Option<String> {
    let p = parse_file(text.to_string(), lang)?;
    let hits: Vec<_> = find_decls(&p, name).into_iter().filter(|d| d.qname == d.name && d.kind == kind).collect();
    let d = match hits.as_slice() {
        [d] => *d,
        _ => return None,
    };
    let at = d.start + head_offset(&text[d.start..d.end]);
    let mut out = text.to_string();
    out.insert_str(at, prefix);
    Some(out)
}

fn in_any(ranges: &[Range<usize>], off: usize) -> bool {
    ranges.iter().any(|r| r.contains(&off))
}

// ---------------------------------------------------------------------------
// TypeScript

#[derive(Clone, Debug)]
pub(crate) struct Named {
    pub imported: String,
    pub local: String,
    /// The whole specifier (`a as b`, `type T`).
    pub range: Range<usize>,
    pub name_range: Range<usize>,
    pub local_range: Range<usize>,
}

#[derive(Clone, Debug)]
pub(crate) struct TsImport {
    pub stmt: Range<usize>,
    pub spec: String,
    pub quote: char,
    pub semi: bool,
    pub is_export: bool,
    pub type_only: bool,
    /// `export * from`
    pub star: bool,
    pub default: Option<(String, Range<usize>)>,
    pub ns: Option<(String, Range<usize>)>,
    pub named: Vec<Named>,
    pub braces: Option<Range<usize>>,
}

pub(crate) fn ts_imports(text: &str, lang: Language) -> Vec<TsImport> {
    let Some(tree) = parse(text, lang) else { return vec![] };
    let root = tree.root_node();
    let mut c = root.walk();
    let mut out = Vec::new();
    for n in root.children(&mut c) {
        let is_export = match n.kind() {
            "import_statement" => false,
            "export_statement" => true,
            _ => continue,
        };
        let Some(src) = n.child_by_field_name("source") else { continue };
        let s = txt(text, src);
        let mut imp = TsImport {
            stmt: rng(n),
            spec: s.get(1..s.len().saturating_sub(1)).unwrap_or("").to_string(),
            quote: s.chars().next().unwrap_or('"'),
            semi: txt(text, n).trim_end().ends_with(';'),
            is_export,
            type_only: false,
            star: false,
            default: None,
            ns: None,
            named: vec![],
            braces: None,
        };
        let mut k = n.walk();
        let kids: Vec<Node> = n.children(&mut k).collect();
        for ch in kids {
            match ch.kind() {
                "type" => imp.type_only = true,
                "*" => imp.star = true,
                "namespace_export" => {
                    imp.star = false;
                    let mut q = ch.walk();
                    let id = ch.named_children(&mut q).next();
                    if let Some(id) = id {
                        imp.ns = Some((txt(text, id).to_string(), rng(id)));
                    }
                }
                "import_clause" => {
                    let mut q = ch.walk();
                    let parts: Vec<Node> = ch.named_children(&mut q).collect();
                    for p in parts {
                        match p.kind() {
                            "identifier" => imp.default = Some((txt(text, p).to_string(), rng(p))),
                            "namespace_import" => {
                                let mut q2 = p.walk();
                                let id = p.named_children(&mut q2).next();
                                if let Some(id) = id {
                                    imp.ns = Some((txt(text, id).to_string(), rng(id)));
                                }
                            }
                            "named_imports" => named_of(text, p, &mut imp),
                            _ => {}
                        }
                    }
                }
                "export_clause" => named_of(text, ch, &mut imp),
                _ => {}
            }
        }
        out.push(imp);
    }
    out
}

fn named_of(text: &str, list: Node, imp: &mut TsImport) {
    imp.braces = Some(rng(list));
    let mut q = list.walk();
    let specs: Vec<Node> = list.named_children(&mut q).collect();
    for s in specs {
        let Some(name) = s.child_by_field_name("name") else { continue };
        let alias = s.child_by_field_name("alias");
        imp.named.push(Named {
            imported: txt(text, name).to_string(),
            local: txt(text, alias.unwrap_or(name)).to_string(),
            range: rng(s),
            name_range: rng(name),
            local_range: rng(alias.unwrap_or(name)),
        });
    }
}

pub(crate) fn resolve_ts(files: &Files, from: &str, spec: &str) -> Option<String> {
    if !spec.starts_with('.') {
        return None;
    }
    let base = normalize(&join(parent_dir(from), spec))?;
    let stem = ["js", "jsx", "mjs", "cjs"].iter().find_map(|e| base.strip_suffix(&format!(".{e}"))).map(str::to_string);
    const EXTS: [&str; 6] = ["ts", "tsx", "js", "jsx", "mjs", "cjs"];
    let mut cands = vec![];
    if EXTS.iter().any(|e| base.ends_with(&format!(".{e}"))) {
        cands.push(base.clone());
    }
    if let Some(s) = &stem {
        cands.push(format!("{s}.ts"));
        cands.push(format!("{s}.tsx"));
    }
    for ext in EXTS {
        cands.push(format!("{base}.{ext}"));
    }
    for ext in EXTS {
        cands.push(join(&base, &format!("index.{ext}")));
    }
    cands.into_iter().find(|c| files.exists(c))
}

/// Specifier text for importing `target` (a normalised path) from file `from`.
fn rel_spec(from: &str, target: &str, strip_ext: bool) -> String {
    let t = if strip_ext {
        target.strip_suffix(".tsx").or_else(|| target.strip_suffix(".ts")).unwrap_or(target)
    } else {
        target
    };
    let from_dir: Vec<&str> = parent_dir(from).split('/').filter(|s| !s.is_empty()).collect();
    let tp: Vec<&str> = t.split('/').collect();
    let common = from_dir.iter().zip(&tp).take_while(|(a, b)| a == b).count().min(tp.len().saturating_sub(1));
    let ups = from_dir.len() - common;
    let rest = tp[common..].join("/");
    if ups == 0 { format!("./{rest}") } else { format!("{}{rest}", "../".repeat(ups)) }
}

/// Add `export` / `pub(crate)` style prefixes etc. live in `prefix_decl`; this
/// is TS import maintenance.
#[derive(Clone, Copy)]
enum Which {
    Named(usize),
    Default,
    Ns,
}

fn render_import(imp: &TsImport, text: &str, drop: Which) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let (Some((d, _)), false) = (&imp.default, matches!(drop, Which::Default)) {
        parts.push(d.clone());
    }
    if let (Some((n, _)), false) = (&imp.ns, matches!(drop, Which::Ns)) {
        parts.push(format!("* as {n}"));
    }
    let named: Vec<&str> = imp.named.iter().enumerate().filter(|(i, _)| !matches!(drop, Which::Named(k) if k == *i)).map(|(_, n)| &text[n.range.clone()]).collect();
    if !named.is_empty() {
        parts.push(format!("{{ {} }}", named.join(", ")));
    }
    format!(
        "{}{} {} from {q}{}{q}{}",
        if imp.is_export { "export" } else { "import" },
        if imp.type_only { " type" } else { "" },
        parts.join(", "),
        imp.spec,
        if imp.semi { ";" } else { "" },
        q = imp.quote
    )
}

/// Remove one binding. Returns the text, the insertion anchor for a
/// replacement statement and whether the whole statement vanished.
fn ts_remove(text: &str, imp: &TsImport, which: Which) -> (String, usize, bool) {
    if let Which::Named(i) = which {
        if imp.named.len() > 1 {
            let sibs: Vec<Range<usize>> = imp.named.iter().map(|n| n.range.clone()).collect();
            let out = remove_list_item(text, &sibs, i);
            let anchor = (imp.stmt.end as isize + out.len() as isize - text.len() as isize) as usize;
            return (out, anchor, false);
        }
    }
    let others = imp.default.is_some() as usize + imp.ns.is_some() as usize + imp.named.len()
        - match which {
            Which::Default | Which::Ns => 1,
            Which::Named(_) => 1,
        };
    if others == 0 {
        let (out, pos) = delete_range(text, imp.stmt.clone());
        return (out, pos, true);
    }
    let new = render_import(imp, text, which);
    let mut out = text.to_string();
    out.replace_range(imp.stmt.clone(), &new);
    (out, imp.stmt.start + new.len(), false)
}

enum Bind {
    Named { text: String, local: String },
    Default(String),
    Ns(String),
}

struct Target<'a> {
    spec: &'a str,
    file: Option<&'a str>,
    type_only: bool,
    is_export: bool,
}

/// Add a binding from `t` to `text` (file `f`): merged into a matching
/// statement when possible, else a new statement at `at` (position, whether
/// the old statement was deleted) or after the last import.
fn ts_add(files: &Files, text: &str, lang: Language, f: &str, t: &Target, bind: &Bind, at: Option<(usize, bool)>) -> String {
    let imps = ts_imports(text, lang);
    let local = match bind {
        Bind::Named { local, .. } | Bind::Default(local) | Bind::Ns(local) => local.as_str(),
    };
    if imps.iter().any(|i| !i.is_export && !i.type_only == !t.type_only && (i.default.as_ref().is_some_and(|d| d.0 == local) || i.ns.as_ref().is_some_and(|d| d.0 == local) || i.named.iter().any(|n| n.local == local))) {
        return text.to_string();
    }
    let same_target = |i: &TsImport| i.spec == t.spec || (t.file.is_some() && resolve_ts(files, f, &i.spec).as_deref() == t.file);
    let host = imps.iter().find(|i| i.is_export == t.is_export && i.type_only == t.type_only && !i.star && same_target(i));
    let mut out = text.to_string();
    if let Some(h) = host {
        match bind {
            Bind::Named { text: b, .. } if h.braces.is_some() => {
                if let Some(br) = &h.braces {
                    match h.named.last() {
                        Some(l) => out.insert_str(l.range.end, &format!(", {b}")),
                        None => out.replace_range(br.clone(), &format!("{{ {b} }}")),
                    }
                    return out;
                }
            }
            Bind::Named { text: b, .. } if h.default.is_some() && h.ns.is_none() => {
                if let Some(d) = &h.default {
                    out.insert_str(d.1.end, &format!(", {{ {b} }}"));
                    return out;
                }
            }
            Bind::Default(d) if h.default.is_none() && h.ns.is_none() && h.braces.is_some() => {
                if let Some(br) = &h.braces {
                    out.insert_str(br.start, &format!("{d}, "));
                    return out;
                }
            }
            _ => {}
        }
    }
    let (q, semi) = imps.first().map_or(('"', true), |i| (i.quote, i.semi));
    let clause = match bind {
        Bind::Named { text, .. } => format!("{{ {text} }}"),
        Bind::Default(d) => d.clone(),
        Bind::Ns(n) => format!("* as {n}"),
    };
    let stmt = format!(
        "{}{} {clause} from {q}{}{q}{}",
        if t.is_export { "export" } else { "import" },
        if t.type_only { " type" } else { "" },
        t.spec,
        if semi { ";" } else { "" }
    );
    match at {
        Some((pos, true)) => out.insert_str(pos, &format!("{stmt}\n")),
        Some((pos, false)) => out.insert_str(pos, &format!("\n{stmt}")),
        None => match imps.iter().filter(|i| !i.is_export).last() {
            Some(l) => out.insert_str(l.stmt.end, &format!("\n{stmt}")),
            None if text.is_empty() => out = format!("{stmt}\n"),
            None => out.insert_str(0, &format!("{stmt}\n\n")),
        },
    }
    out
}

fn uses_outside(text: &str, skip: &[Range<usize>], word: &str) -> bool {
    word_matches(text, word).into_iter().any(|o| !in_any(skip, o))
}

fn exports_default(text: &str, name: &str) -> bool {
    text.lines().any(|l| l.trim_start().starts_with("export default") && word_matches(l, name).len() > 0)
}

// ---------------------------------------------------------------------------
// Rust

#[derive(Clone, Debug)]
pub(crate) struct UseDecl {
    pub range: Range<usize>,
    pub vis: String,
    pub modctx: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct UseLeaf {
    /// Segments as written (`self`, `super`, `crate` included); for a glob the
    /// prefix, for a `{self}` leaf the module path.
    pub path: Vec<String>,
    pub alias: Option<String>,
    pub glob: bool,
    pub self_leaf: bool,
    pub name_range: Range<usize>,
    pub alias_range: Option<Range<usize>>,
    /// The path without `as alias`.
    pub path_range: Range<usize>,
    pub in_group: bool,
    pub decl: usize,
    pub modctx: Vec<String>,
    /// Enclosing list positions, innermost first: (element, siblings in its list).
    pub chain: Vec<(usize, Vec<Range<usize>>)>,
}

impl UseLeaf {
    fn local(&self) -> Option<&str> {
        if self.glob || self.self_leaf {
            return None;
        }
        self.alias.as_deref().or(self.path.last().map(String::as_str))
    }
}

fn segs(text: &str, n: Node) -> Vec<String> {
    txt(text, n).split("::").map(|s| s.trim().to_string()).collect()
}

struct UseCx<'a> {
    text: &'a str,
    decl: usize,
    modctx: &'a [String],
}

fn flat(cx: &UseCx, n: Node, prefix: &[String], chain: &[(usize, Vec<Range<usize>>)], out: &mut Vec<UseLeaf>) {
    let in_group = !chain.is_empty();
    let name_of = |p: Node| -> Range<usize> {
        if p.kind() == "scoped_identifier" { p.child_by_field_name("name").map_or(rng(p), rng) } else { rng(p) }
    };
    let mk = |path: Vec<String>, alias: Option<String>, glob: bool, self_leaf: bool, name_range, alias_range, path_range| UseLeaf {
        path, alias, glob, self_leaf, name_range, alias_range, path_range, in_group, decl: cx.decl, modctx: cx.modctx.to_vec(), chain: chain.to_vec(),
    };
    match n.kind() {
        "self" if in_group => out.push(mk(prefix.to_vec(), None, false, true, rng(n), None, rng(n))),
        "identifier" | "self" | "super" | "crate" | "scoped_identifier" => {
            let mut p = prefix.to_vec();
            p.extend(segs(cx.text, n));
            out.push(mk(p, None, false, false, name_of(n), None, rng(n)));
        }
        "use_as_clause" => {
            let (Some(path), Some(alias)) = (n.child_by_field_name("path"), n.child_by_field_name("alias")) else { return };
            let mut p = prefix.to_vec();
            p.extend(segs(cx.text, path));
            out.push(mk(p, Some(txt(cx.text, alias).to_string()), false, false, name_of(path), Some(rng(alias)), rng(path)));
        }
        "scoped_use_list" => {
            let mut p = prefix.to_vec();
            if let Some(path) = n.child_by_field_name("path") {
                p.extend(segs(cx.text, path));
            }
            if let Some(list) = n.child_by_field_name("list") {
                list_items(cx, list, &p, chain, out);
            }
        }
        "use_list" => list_items(cx, n, prefix, chain, out),
        "use_wildcard" => {
            let mut p = prefix.to_vec();
            let mut q = n.walk();
            let first = n.named_children(&mut q).next();
            if let Some(f) = first {
                p.extend(segs(cx.text, f));
            }
            out.push(mk(p, None, true, false, rng(n), None, rng(n)));
        }
        _ => {}
    }
}

fn list_items(cx: &UseCx, list: Node, prefix: &[String], chain: &[(usize, Vec<Range<usize>>)], out: &mut Vec<UseLeaf>) {
    let mut q = list.walk();
    let items: Vec<Node> = list.named_children(&mut q).filter(|c| !c.kind().contains("comment")).collect();
    let sibs: Vec<Range<usize>> = items.iter().map(|i| rng(*i)).collect();
    for (k, it) in items.into_iter().enumerate() {
        let mut ch = vec![(k, sibs.clone())];
        ch.extend_from_slice(chain);
        flat(cx, it, prefix, &ch, out);
    }
}

pub(crate) fn rust_uses(text: &str) -> (Vec<UseDecl>, Vec<UseLeaf>) {
    let mut decls = Vec::new();
    let mut leaves = Vec::new();
    let Some(tree) = parse(text, Language::Rust) else { return (decls, leaves) };
    fn walk(text: &str, n: Node, modctx: &mut Vec<String>, decls: &mut Vec<UseDecl>, leaves: &mut Vec<UseLeaf>) {
        let mut c = n.walk();
        let kids: Vec<Node> = n.children(&mut c).collect();
        for k in kids {
            match k.kind() {
                "use_declaration" => {
                    let mut q = k.walk();
                    let vis = k.children(&mut q).find(|x| x.kind() == "visibility_modifier").map(|v| format!("{} ", txt(text, v))).unwrap_or_default();
                    let arg = k.child_by_field_name("argument").or_else(|| {
                        let mut q = k.walk();
                        let found = k.named_children(&mut q).find(|x| x.kind() != "visibility_modifier");
                        found
                    });
                    decls.push(UseDecl { range: rng(k), vis, modctx: modctx.clone() });
                    if let Some(a) = arg {
                        let cx = UseCx { text, decl: decls.len() - 1, modctx };
                        flat(&cx, a, &[], &[], leaves);
                    }
                }
                "mod_item" => {
                    if let (Some(name), Some(body)) = (k.child_by_field_name("name"), k.child_by_field_name("body")) {
                        modctx.push(txt(text, name).to_string());
                        walk(text, body, modctx, decls, leaves);
                        modctx.pop();
                    }
                }
                _ => {}
            }
        }
    }
    walk(text, tree.root_node(), &mut Vec::new(), &mut decls, &mut leaves);
    (decls, leaves)
}

/// Names of the top-level items of a Rust file (including `mod x;`).
fn rust_defs(text: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let Some(tree) = parse(text, Language::Rust) else { return out };
    let root = tree.root_node();
    let mut c = root.walk();
    for n in root.children(&mut c) {
        if matches!(n.kind(), "function_item" | "struct_item" | "enum_item" | "trait_item" | "type_item" | "const_item" | "static_item" | "mod_item" | "union_item" | "macro_definition") {
            if let Some(nm) = n.child_by_field_name("name") {
                out.insert(txt(text, nm).to_string());
            }
        }
    }
    out
}

/// The module tree of a crate: module path -> file, and back.
pub(crate) struct Crate {
    pub mods: HashMap<Vec<String>, String>,
    pub file_mod: HashMap<String, Vec<String>>,
}

fn mod_decls(text: &str, n: Node, inline: &mut Vec<String>, out: &mut Vec<(Vec<String>, String)>) {
    let mut c = n.walk();
    let kids: Vec<Node> = n.children(&mut c).collect();
    for k in kids {
        if k.kind() != "mod_item" {
            continue;
        }
        let Some(name) = k.child_by_field_name("name") else { continue };
        let name = txt(text, name).to_string();
        match k.child_by_field_name("body") {
            Some(body) => {
                inline.push(name);
                mod_decls(text, body, inline, out);
                inline.pop();
            }
            None => out.push((inline.clone(), name)),
        }
    }
}

fn build_crate(files: &Files, root_file: &str) -> Crate {
    let mut c = Crate { mods: HashMap::new(), file_mod: HashMap::new() };
    c.mods.insert(vec![], root_file.to_string());
    c.file_mod.insert(root_file.to_string(), vec![]);
    let mut stack = vec![(root_file.to_string(), Vec::<String>::new(), parent_dir(root_file).to_string())];
    while let Some((file, mpath, mdir)) = stack.pop() {
        let Some(text) = files.read(&file) else { continue };
        let Some(tree) = parse(&text, Language::Rust) else { continue };
        let mut decls = Vec::new();
        mod_decls(&text, tree.root_node(), &mut Vec::new(), &mut decls);
        for (inline, name) in decls {
            let dir = inline.iter().fold(mdir.clone(), |d, s| join(&d, s));
            let flat_file = join(&dir, &format!("{name}.rs"));
            let mod_file = join(&join(&dir, &name), "mod.rs");
            let Some(child) = [flat_file, mod_file].into_iter().find(|f| files.exists(f)) else { continue };
            let mut cp = mpath.clone();
            cp.extend(inline);
            cp.push(name.clone());
            if c.file_mod.contains_key(&child) {
                continue;
            }
            c.mods.insert(cp.clone(), child.clone());
            c.file_mod.insert(child.clone(), cp.clone());
            stack.push((child, cp, join(&dir, &name)));
        }
    }
    c
}

pub(crate) fn crate_of(files: &Files, rel: &str) -> Option<Crate> {
    let mut dir = parent_dir(rel).to_string();
    loop {
        for cand in ["lib.rs", "main.rs", "src/lib.rs", "src/main.rs"] {
            let f = join(&dir, cand);
            if files.exists(&f) {
                let c = build_crate(files, &f);
                if c.file_mod.contains_key(rel) {
                    return Some(c);
                }
            }
        }
        if dir.is_empty() {
            return None;
        }
        dir = parent_dir(&dir).to_string();
    }
}

fn abs_path(c: &Crate, cur: &[String], path: &[String]) -> Option<Vec<String>> {
    let first = path.first()?.as_str();
    match first {
        "crate" => Some(path[1..].to_vec()),
        "self" => Some(cur.iter().chain(&path[1..]).cloned().collect()),
        "super" => {
            let mut m = cur.to_vec();
            let mut i = 0;
            while path.get(i).map(String::as_str) == Some("super") {
                m.pop()?;
                i += 1;
            }
            m.extend(path[i..].iter().cloned());
            Some(m)
        }
        f => {
            let mut k = cur.to_vec();
            k.push(f.to_string());
            c.mods.contains_key(&k).then(|| cur.iter().chain(path).cloned().collect())
        }
    }
}

struct RFile {
    leaves: Vec<UseLeaf>,
    decls: Vec<UseDecl>,
    defs: HashSet<String>,
}

struct RustCx<'a> {
    files: &'a Files<'a>,
    c: Crate,
    cache: RefCell<HashMap<String, Rc<RFile>>>,
}

impl RustCx<'_> {
    fn file(&self, rel: &str) -> Option<Rc<RFile>> {
        if let Some(f) = self.cache.borrow().get(rel) {
            return Some(f.clone());
        }
        let text = self.files.read(rel)?;
        let (decls, leaves) = rust_uses(&text);
        let f = Rc::new(RFile { leaves, decls, defs: rust_defs(&text) });
        self.cache.borrow_mut().insert(rel.to_string(), f.clone());
        Some(f)
    }

    /// Follow `name` in `module` through `use` re-exports to its definition.
    fn resolve_item(&self, module: &[String], name: &str, depth: usize) -> Option<(String, String)> {
        if depth > 8 {
            return None;
        }
        let file = self.c.mods.get(module)?;
        let f = self.file(file)?;
        if f.defs.contains(name) {
            return Some((file.clone(), name.to_string()));
        }
        for l in f.leaves.iter().filter(|l| l.modctx.is_empty()) {
            let Some(abs) = abs_path(&self.c, module, &l.path) else { continue };
            if l.glob {
                if let Some(r) = self.resolve_item(&abs, name, depth + 1) {
                    return Some(r);
                }
            } else if l.local() == Some(name) && !abs.is_empty() {
                if let Some(r) = self.resolve_item(&abs[..abs.len() - 1], &abs[abs.len() - 1], depth + 1) {
                    return Some(r);
                }
            }
        }
        None
    }
}

fn qualified(text: &str, name: &str, skip: &[Range<usize>]) -> Vec<(usize, usize, Vec<String>)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    for off in word_matches(text, name) {
        if !text[..off].ends_with("::") || in_any(skip, off) {
            continue;
        }
        let mut p = off - 2;
        let mut segs: Vec<String> = Vec::new();
        let mut ok = true;
        loop {
            let end = p;
            let mut s = end;
            while s > 0 && is_ident(b[s - 1]) {
                s -= 1;
            }
            if s == end {
                ok = false;
                break;
            }
            segs.insert(0, text[s..end].to_string());
            p = s;
            if text[..p].ends_with("::") {
                p -= 2;
            } else {
                break;
            }
        }
        if ok {
            out.push((p, off, segs));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Exact references

/// Offsets (per file, other than `def_rel`) of identifiers that resolve through
/// imports to the top-level declaration `name` of `def_rel`.
pub(crate) fn exact_sites(root: &Root, def_rel: &str, name: &str) -> HashMap<String, Vec<usize>> {
    let none = |_: &str| None;
    let files = Files { root, cur: &none };
    match lang_of(def_rel) {
        Some(Language::TypeScript | Language::Tsx | Language::JavaScript) => ts_exact(&files, def_rel, name),
        Some(Language::Rust) => rust_exact(&files, def_rel, name),
        None => HashMap::new(),
    }
}

fn binding_sites(text: &str, lang: Language, local: &str, at: usize) -> Vec<usize> {
    match rename_sites(text, lang, at) {
        Some(s) if !s.is_empty() => s.into_iter().map(|r| r.start).collect(),
        _ => word_matches(text, local),
    }
}

/// `ns.name` member accesses of `ns` for names exported by `g` in `set`.
fn ns_member_sites(text: &str, ns: &str, set: &HashSet<(String, String)>, g: &str, sites: &mut Vec<usize>) {
    for n in set.iter().filter(|(gf, _)| gf == g).map(|(_, n)| n.clone()).collect::<Vec<_>>() {
        for o in word_matches(text, ns) {
            let after = &text[o + ns.len()..];
            if after.starts_with('.') && after[1..].starts_with(&n) && word_matches(&after[1..1 + n.len()], &n).len() == 1 && !after[1 + n.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_') {
                sites.push(o + ns.len() + 1);
            }
        }
    }
}

enum ReqBinding {
    /// `const x = require("./m")`: the whole module bound to `x`.
    Whole(String, Range<usize>),
    /// `const { a, b: c } = require("./m")`: (imported, its range, local, local range).
    Destructured(Vec<(String, Range<usize>, String, Range<usize>)>),
    /// `require("./m").name`
    Member(String, Range<usize>),
}

struct Require {
    spec: String,
    binding: ReqBinding,
}

/// CommonJS `require("<relative spec>")` calls with a recognisable binding
/// (report-only: `move_symbol` never rewrites them).
fn js_requires(text: &str, lang: Language) -> Vec<Require> {
    let Some(tree) = parse(text, lang) else { return vec![] };
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        let mut c = n.walk();
        stack.extend(n.children(&mut c));
        if n.kind() != "call_expression" {
            continue;
        }
        let is_require = n.child_by_field_name("function").is_some_and(|f| f.kind() == "identifier" && txt(text, f) == "require");
        let Some(args) = n.child_by_field_name("arguments").filter(|_| is_require) else { continue };
        let mut q = args.walk();
        let a: Vec<Node> = args.named_children(&mut q).collect();
        let [lit] = a.as_slice() else { continue };
        if lit.kind() != "string" {
            continue;
        }
        let t = txt(text, *lit);
        let spec = t.get(1..t.len().saturating_sub(1)).unwrap_or("").to_string();
        let Some(parent) = n.parent() else { continue };
        let binding = match parent.kind() {
            "variable_declarator" if parent.child_by_field_name("value").is_some_and(|v| v.id() == n.id()) => {
                let Some(name) = parent.child_by_field_name("name") else { continue };
                match name.kind() {
                    "identifier" => ReqBinding::Whole(txt(text, name).to_string(), rng(name)),
                    "object_pattern" => {
                        let mut items = Vec::new();
                        let mut q = name.walk();
                        for p in name.named_children(&mut q) {
                            match p.kind() {
                                "shorthand_property_identifier_pattern" => {
                                    items.push((txt(text, p).to_string(), rng(p), txt(text, p).to_string(), rng(p)));
                                }
                                "pair_pattern" => {
                                    let (Some(k), Some(v)) = (p.child_by_field_name("key"), p.child_by_field_name("value")) else { continue };
                                    if v.kind() == "identifier" {
                                        items.push((txt(text, k).to_string(), rng(k), txt(text, v).to_string(), rng(v)));
                                    }
                                }
                                _ => {}
                            }
                        }
                        ReqBinding::Destructured(items)
                    }
                    _ => continue,
                }
            }
            "member_expression" if parent.child_by_field_name("object").is_some_and(|v| v.id() == n.id()) => {
                let Some(p) = parent.child_by_field_name("property") else { continue };
                ReqBinding::Member(txt(text, p).to_string(), rng(p))
            }
            _ => continue,
        };
        out.push(Require { spec, binding });
    }
    out
}

/// `ns.word` member accesses: (start of `ns`, end of `word`).
fn ns_word_sites(text: &str, ns: &str, word: &str) -> Vec<(usize, usize)> {
    word_matches(text, ns)
        .into_iter()
        .filter_map(|o| {
            let after = &text[o + ns.len()..];
            let rest = after.strip_prefix('.')?.strip_prefix(word)?;
            (!rest.starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '$')).then_some((o, o + ns.len() + 1 + word.len()))
        })
        .collect()
}

/// Dynamic `import("<spec>")` calls: (specifier, offset).
fn dyn_imports(text: &str, lang: Language) -> Vec<(String, usize)> {
    let Some(tree) = parse(text, lang) else { return vec![] };
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        let mut c = n.walk();
        stack.extend(n.children(&mut c));
        if n.kind() != "call_expression" || !n.child_by_field_name("function").is_some_and(|f| f.kind() == "import") {
            continue;
        }
        let Some(args) = n.child_by_field_name("arguments") else { continue };
        let mut q = args.walk();
        let first = args.named_children(&mut q).next();
        if let Some(lit) = first.filter(|l| l.kind() == "string") {
            let t = txt(text, lit);
            out.push((t.get(1..t.len().saturating_sub(1)).unwrap_or("").to_string(), n.start_byte()));
        }
    }
    out
}

fn ts_exact(files: &Files, def_rel: &str, name: &str) -> HashMap<String, Vec<usize>> {
    let mut texts: Vec<(String, String, Language, Vec<TsImport>)> = Vec::new();
    for f in files.root.source_files() {
        if !is_ts(&f) {
            continue;
        }
        let (Some(t), Some(l)) = (files.read(&f), lang_of(&f)) else { continue };
        let imps = ts_imports(&t, l);
        texts.push((f, t, l, imps));
    }
    let mut set: HashSet<(String, String)> = HashSet::new();
    set.insert((def_rel.to_string(), name.to_string()));
    if let Some((_, t, _, _)) = texts.iter().find(|x| x.0 == def_rel) {
        if exports_default(t, name) {
            set.insert((def_rel.to_string(), "default".into()));
        }
    }
    // `export * as NS from "./m"`: (file, NS) -> m.
    let mut nsmap: HashMap<(String, String), String> = HashMap::new();
    let resolved: Vec<Vec<Option<String>>> = texts.iter().map(|(f, _, _, imps)| imps.iter().map(|i| resolve_ts(files, f, &i.spec)).collect()).collect();
    loop {
        let before = set.len();
        for (fi, (f, _, _, imps)) in texts.iter().enumerate() {
            for (ii, imp) in imps.iter().enumerate() {
                let Some(g) = &resolved[fi][ii] else { continue };
                if imp.is_export {
                    if let Some((nsn, _)) = &imp.ns {
                        nsmap.insert((f.clone(), nsn.clone()), g.clone());
                    }
                    for n in &imp.named {
                        if let Some(t) = nsmap.get(&(g.clone(), n.imported.clone())).cloned() {
                            nsmap.insert((f.clone(), n.local.clone()), t);
                        }
                    }
                    if imp.star {
                        let add: Vec<String> = set.iter().filter(|(gf, n)| gf == g && n != "default").map(|(_, n)| n.clone()).collect();
                        for n in add {
                            set.insert((f.clone(), n));
                        }
                    }
                    for n in &imp.named {
                        if set.contains(&(g.clone(), n.imported.clone())) {
                            set.insert((f.clone(), n.local.clone()));
                        }
                    }
                }
            }
        }
        if set.len() == before {
            break;
        }
    }
    let mut out: HashMap<String, Vec<usize>> = HashMap::new();
    for (fi, (f, text, lang, imps)) in texts.iter().enumerate() {
        if f == def_rel {
            continue;
        }
        let mut sites: Vec<usize> = Vec::new();
        for (ii, imp) in imps.iter().enumerate() {
            let Some(g) = &resolved[fi][ii] else { continue };
            if imp.is_export {
                for n in imp.named.iter().filter(|n| set.contains(&(g.clone(), n.imported.clone()))) {
                    sites.push(n.name_range.start);
                }
                continue;
            }
            for n in imp.named.iter().filter(|n| set.contains(&(g.clone(), n.imported.clone()))) {
                sites.push(n.name_range.start);
                sites.extend(binding_sites(text, *lang, &n.local, n.local_range.start));
            }
            for n in &imp.named {
                if let Some(t) = nsmap.get(&(g.clone(), n.imported.clone())) {
                    ns_member_sites(text, &n.local, &set, t, &mut sites);
                }
            }
            if let Some((d, r)) = &imp.default {
                if set.contains(&(g.clone(), "default".into())) {
                    sites.extend(binding_sites(text, *lang, d, r.start));
                }
            }
            if let Some((ns, _)) = &imp.ns {
                ns_member_sites(text, ns, &set, g, &mut sites);
            }
        }
        if *lang == Language::JavaScript {
            for rq in js_requires(text, *lang) {
                let Some(g) = resolve_ts(files, f, &rq.spec) else { continue };
                match rq.binding {
                    ReqBinding::Whole(name, r) => {
                        if set.contains(&(g.clone(), "default".into())) {
                            sites.extend(binding_sites(text, *lang, &name, r.start));
                        }
                        ns_member_sites(text, &name, &set, &g, &mut sites);
                    }
                    ReqBinding::Destructured(items) => {
                        for (imported, ir, local, lr) in items {
                            if set.contains(&(g.clone(), imported)) {
                                sites.push(ir.start);
                                sites.extend(binding_sites(text, *lang, &local, lr.start));
                            }
                        }
                    }
                    ReqBinding::Member(name, r) => {
                        if set.contains(&(g.clone(), name)) {
                            sites.push(r.start);
                        }
                    }
                }
            }
        }
        sites.sort_unstable();
        sites.dedup();
        if !sites.is_empty() {
            out.insert(f.clone(), sites);
        }
    }
    out
}

fn rust_exact(files: &Files, def_rel: &str, name: &str) -> HashMap<String, Vec<usize>> {
    let mut out: HashMap<String, Vec<usize>> = HashMap::new();
    let Some(c) = crate_of(files, def_rel) else { return out };
    let cx = RustCx { files, c, cache: RefCell::new(HashMap::new()) };
    let all: Vec<String> = cx.c.file_mod.keys().cloned().collect();
    for f in all {
        if f == def_rel {
            continue;
        }
        let (Some(rf), Some(text)) = (cx.file(&f), files.read(&f)) else { continue };
        let fm = cx.c.file_mod[&f].clone();
        let mut sites: Vec<usize> = Vec::new();
        for l in &rf.leaves {
            let Some(local) = l.local() else { continue };
            let mut cur = fm.clone();
            cur.extend(l.modctx.iter().cloned());
            let Some(abs) = abs_path(&cx.c, &cur, &l.path) else { continue };
            let Some((last, module)) = abs.split_last() else { continue };
            if cx.resolve_item(module, last, 0) != Some((def_rel.to_string(), name.to_string())) {
                continue;
            }
            sites.push(l.name_range.start);
            let decl_ranges: Vec<Range<usize>> = rf.decls.iter().map(|d| d.range.clone()).collect();
            let uses = binding_sites(&text, Language::Rust, local, l.alias_range.clone().unwrap_or(l.name_range.clone()).start);
            sites.extend(uses.into_iter().filter(|o| !in_any(&decl_ranges, *o) && !text[..*o].ends_with("::")));
        }
        let decl_ranges: Vec<Range<usize>> = rf.decls.iter().map(|d| d.range.clone()).collect();
        for (_, off, segs) in qualified(&text, name, &decl_ranges) {
            if let Some(m) = abs_path(&cx.c, &fm, &segs) {
                if cx.resolve_item(&m, name, 0) == Some((def_rel.to_string(), name.to_string())) {
                    sites.push(off);
                }
            }
        }
        sites.sort_unstable();
        sites.dedup();
        if !sites.is_empty() {
            out.insert(f, sites);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// move_symbol rewriting

pub(crate) struct Move<'a> {
    pub src: &'a str,
    pub dst: &'a str,
    pub name: &'a str,
    pub kind: &'a str,
    /// The declaration's text as it was in the source (docs, `export` included).
    pub moved: &'a str,
    pub src_orig: &'a str,
    /// Where `moved` sits in `src_orig`.
    pub moved_range: Range<usize>,
}

pub(crate) struct Rewrite {
    /// Changed texts, by file: always the source and destination, plus importers.
    pub texts: Vec<(String, String)>,
    pub notes: Vec<String>,
}

/// Rewrite imports for `mv`; `src_new` / `dst_new` are the texts after the
/// declaration was moved. `cur` gives the current text of other files.
pub(crate) fn rewrite_move(root: &Root, cur: &dyn Fn(&str) -> Option<String>, mv: &Move, src_new: String, dst_new: String) -> Res<Rewrite> {
    let lang = lang_of(mv.src).ok_or("unsupported file")?;
    let overlay = |rel: &str| -> Option<String> {
        if rel == mv.src {
            Some(src_new.clone())
        } else if rel == mv.dst {
            Some(dst_new.clone())
        } else {
            cur(rel)
        }
    };
    let files = Files { root, cur: &overlay };
    let mut rw = Rewrite { texts: vec![], notes: vec![] };
    let (s, d) = match lang {
        Language::Rust => rewrite_rust(&files, cur, mv, src_new.clone(), dst_new.clone(), &mut rw)?,
        _ => rewrite_ts(&files, cur, mv, lang, src_new.clone(), dst_new.clone(), &mut rw)?,
    };
    rw.texts.insert(0, (mv.dst.to_string(), d));
    rw.texts.insert(0, (mv.src.to_string(), s));
    Ok(rw)
}

fn rewrite_ts(files: &Files, cur: &dyn Fn(&str) -> Option<String>, mv: &Move, lang: Language, mut src: String, mut dst: String, rw: &mut Rewrite) -> Res<(String, String)> {
    let word = mv.name;
    let head = &mv.moved[head_offset(mv.moved)..];
    if head.starts_with("export default") {
        rw.notes.push(format!("{word} is a default export: imports were not updated"));
        return Ok((src, dst));
    }
    let had_export = head.starts_with("export");
    let (src_f, dst_f) = (mv.src, mv.dst);

    // Importers of `word` from the source file.
    let mut importers = false;
    for f in files.root.source_files() {
        if !is_ts(&f) || f == src_f {
            continue;
        }
        let Some(fl) = lang_of(&f) else { continue };
        let mut text = if f == dst_f { dst.clone() } else { match cur(&f).or_else(|| files.read(&f)) { Some(t) => t, None => continue } };
        if !text.contains(word) {
            continue;
        }
        let orig = text.clone();
        for _ in 0..50 {
            let imps = ts_imports(&text, fl);
            let hit = imps.iter().find_map(|i| {
                if i.star || resolve_ts(files, &f, &i.spec).as_deref() != Some(src_f) {
                    return None;
                }
                i.named.iter().position(|n| n.imported == word).map(|k| (i.clone(), k))
            });
            let Some((imp, k)) = hit else { break };
            let binding = text[imp.named[k].range.clone()].to_string();
            let local = imp.named[k].local.clone();
            let (t1, anchor, deleted) = ts_remove(&text, &imp, Which::Named(k));
            text = if f == dst_f {
                t1
            } else {
                let spec = rel_spec(&f, dst_f, true);
                let t = Target { spec: &spec, file: Some(dst_f), type_only: imp.type_only, is_export: imp.is_export };
                ts_add(files, &t1, fl, &f, &t, &Bind::Named { text: binding, local }, Some((anchor, deleted)))
            };
            importers = true;
        }
        // `import * as ns from "<src>"` users: `ns.word`.
        let mut done: Vec<String> = Vec::new();
        loop {
            let imps = ts_imports(&text, fl);
            let Some((imp, ns)) = imps.iter().find_map(|i| {
                let ns = i.ns.as_ref()?.0.clone();
                (!i.is_export && !done.contains(&ns) && resolve_ts(files, &f, &i.spec).as_deref() == Some(src_f)).then(|| (i.clone(), ns))
            }) else { break };
            done.push(ns.clone());
            let sites = ns_word_sites(&text, &ns, word);
            if sites.is_empty() {
                continue;
            }
            let lines: Vec<String> = sites.iter().map(|(s, _)| (text[..*s].matches('\n').count() + 1).to_string()).collect();
            let inside = |o: usize| sites.iter().any(|(s, e)| o >= *s && o < *e);
            let clash = word_matches(&text, word).into_iter().any(|o| !inside(o));
            if clash && f != dst_f {
                rw.notes.push(format!("{f}: `{ns}.{word}` (line {}) needs manual update: `{word}` is already used in this file; import it from \"{}\"", lines.join(", "), rel_spec(&f, dst_f, true)));
                continue;
            }
            for (s, e) in sites.iter().rev() {
                text.replace_range(*s..*e, word);
            }
            if f != dst_f {
                let spec = rel_spec(&f, dst_f, true);
                let t = Target { spec: &spec, file: Some(dst_f), type_only: imp.type_only, is_export: false };
                text = ts_add(files, &text, fl, &f, &t, &Bind::Named { text: word.to_string(), local: word.to_string() }, None);
            }
            let bare = word_matches(&text, &ns).into_iter().any(|o| !text[o + ns.len()..].starts_with('.') && !in_any(&ts_imports(&text, fl).iter().map(|i| i.stmt.clone()).collect::<Vec<_>>(), o));
            rw.notes.push(format!("{f}: `{ns}.{word}` (line {}) rewritten to `{word}`{}", lines.join(", "), if f == dst_f { "" } else { " with an import from the destination" }));
            if bare {
                rw.notes.push(format!("{f}: `{ns}` is also used as a whole value: needs manual update if it reaches `{word}`"));
            }
            importers = true;
        }
        // Dynamic `import("<src>")` / `require("<src>")`: report, never rewrite.
        if f != dst_f {
            for (spec, off) in dyn_imports(&text, fl) {
                if resolve_ts(files, &f, &spec).as_deref() == Some(src_f) {
                    rw.notes.push(format!("{f}: dynamic import of \"{spec}\" (line {}) may use `{word}`: needs manual update", text[..off].matches('\n').count() + 1));
                }
            }
            if fl == Language::JavaScript {
                for rq in js_requires(&text, fl) {
                    if resolve_ts(files, &f, &rq.spec).as_deref() != Some(src_f) {
                        continue;
                    }
                    let (hit, at) = match &rq.binding {
                        ReqBinding::Whole(n, r) => (!ns_word_sites(&text, n, word).is_empty(), r.start),
                        ReqBinding::Destructured(items) => (items.iter().any(|i| i.0 == word), items.first().map_or(0, |i| i.1.start)),
                        ReqBinding::Member(n, r) => (n == word, r.start),
                    };
                    if hit {
                        rw.notes.push(format!("{f}: require(\"{}\") (line {}) uses `{word}`: needs manual update", rq.spec, text[..at].matches('\n').count() + 1));
                    }
                }
            }
        }
        if text != orig {
            rw.notes.push(format!("{f}: import of `{word}` {}", if f == dst_f { "removed (now local)" } else { "retargeted to the destination" }));
            if f == dst_f {
                dst = text;
            } else {
                rw.texts.push((f, text));
            }
        }
    }

    // Moved code's own imports.
    let refs = external_refs(mv.src_orig, lang, mv.moved_range.clone());
    let uses = |n: &str| refs.as_ref().map_or_else(|| !word_matches(mv.moved, n).is_empty(), |r| r.iter().any(|e| e.name == n));
    let src_imps = ts_imports(mv.src_orig, lang);
    let mut to_drop: Vec<(String, String)> = Vec::new(); // (spec, local) used by the moved code
    for imp in src_imps.iter().filter(|i| !i.is_export && !i.star) {
        let target = resolve_ts(files, src_f, &imp.spec);
        let spec_for_dst = if target.as_deref() == Some(dst_f) {
            None
        } else if imp.spec.starts_with('.') {
            let t = target.clone().or_else(|| normalize(&join(parent_dir(src_f), &imp.spec))).unwrap_or_default();
            Some(rel_spec(dst_f, &t, target.is_some()))
        } else {
            Some(imp.spec.clone())
        };
        let mut binds: Vec<Bind> = Vec::new();
        if let Some((d, _)) = &imp.default {
            if uses(d) {
                binds.push(Bind::Default(d.clone()));
            }
        }
        if let Some((n, _)) = &imp.ns {
            if uses(n) {
                binds.push(Bind::Ns(n.clone()));
            }
        }
        for n in &imp.named {
            if uses(&n.local) {
                binds.push(Bind::Named { text: mv.src_orig[n.range.clone()].to_string(), local: n.local.clone() });
            }
        }
        for b in binds {
            let local = match &b {
                Bind::Named { local, .. } | Bind::Default(local) | Bind::Ns(local) => local.clone(),
            };
            if let Some(spec) = &spec_for_dst {
                let t = Target { spec, file: if spec.starts_with('.') { target.as_deref() } else { None }, type_only: imp.type_only, is_export: false };
                let nd = ts_add(files, &dst, lang, dst_f, &t, &b, None);
                if nd != dst {
                    rw.notes.push(format!("{dst_f}: added import of `{local}` from \"{spec}\" for the moved code"));
                }
                dst = nd;
            }
            to_drop.push((imp.spec.clone(), local));
        }
    }
    // Top-level declarations of the source the moved code uses: export them
    // from the source and import them into the destination.
    if let Some(refs) = &refs {
        let dst_decls = parse_file(dst.clone(), lang).map(|p| flatten_names(&p)).unwrap_or_default();
        for e in refs.iter().filter(|e| e.top_level && e.name != word) {
            let n = &e.name;
            let dst_imps = ts_imports(&dst, lang);
            if dst_decls.contains(n) || dst_imps.iter().any(|i| !i.is_export && (i.default.as_ref().is_some_and(|d| d.0 == *n) || i.ns.as_ref().is_some_and(|d| d.0 == *n) || i.named.iter().any(|x| x.local == *n))) {
                continue;
            }
            let Some(sp) = parse_file(src.clone(), lang) else { continue };
            let hits: Vec<_> = find_decls(&sp, n).into_iter().filter(|d| d.qname == d.name).collect();
            let [sd] = hits.as_slice() else {
                rw.notes.push(format!("{src_f}: `{n}` (used by the moved code) is declared more than once: needs manual update in {dst_f}"));
                continue;
            };
            let kind = sd.kind.clone();
            let exported = src[sd.start + head_offset(&src[sd.start..sd.end])..sd.end].starts_with("export");
            if !exported {
                match prefix_decl(&src, lang, n, &kind, "export ") {
                    Some(t) => {
                        src = t;
                        rw.notes.push(format!("{src_f}: `{n}` is now exported (the moved code uses it)"));
                    }
                    None => {
                        rw.notes.push(format!("{src_f}: could not export `{n}`: needs manual update"));
                        continue;
                    }
                }
            }
            let spec = rel_spec(dst_f, src_f, true);
            let type_only = matches!(kind.as_str(), "interface_declaration" | "type_alias_declaration");
            let t = Target { spec: &spec, file: Some(src_f), type_only, is_export: false };
            dst = ts_add(files, &dst, lang, dst_f, &t, &Bind::Named { text: n.clone(), local: n.clone() }, None);
            rw.notes.push(format!("{dst_f}: imports `{n}` from \"{spec}\" (the moved code uses it)"));
        }
    }
    // Drop from the source what the moved code used and nothing else does.
    for (spec, local) in to_drop {
        let imps = ts_imports(&src, lang);
        let skip: Vec<Range<usize>> = imps.iter().map(|i| i.stmt.clone()).collect();
        if uses_outside(&src, &skip, &local) {
            continue;
        }
        let Some(imp) = imps.iter().find(|i| !i.is_export && i.spec == spec && (i.default.as_ref().is_some_and(|d| d.0 == local) || i.ns.as_ref().is_some_and(|d| d.0 == local) || i.named.iter().any(|n| n.local == local))) else { continue };
        let which = if imp.default.as_ref().is_some_and(|d| d.0 == local) {
            Which::Default
        } else if imp.ns.as_ref().is_some_and(|d| d.0 == local) {
            Which::Ns
        } else {
            let Some(i) = imp.named.iter().position(|n| n.local == local) else { continue };
            Which::Named(i)
        };
        src = ts_remove(&src, imp, which).0;
        rw.notes.push(format!("{src_f}: removed unused import of `{local}`"));
    }

    // Source still needs the declaration; the destination must export it.
    let imps = ts_imports(&src, lang);
    let skip: Vec<Range<usize>> = imps.iter().map(|i| i.stmt.clone()).collect();
    let used_in_src = uses_outside(&src, &skip, word);
    if !had_export && (used_in_src || importers) {
        match prefix_decl(&dst, lang, word, mv.kind, "export ") {
            Some(t) => {
                dst = t;
                rw.notes.push(format!("{dst_f}: `{word}` is now exported"));
            }
            None => rw.notes.push(format!("{dst_f}: could not add `export` to `{word}`")),
        }
    }
    if used_in_src {
        let spec = rel_spec(src_f, dst_f, true);
        let t = Target { spec: &spec, file: Some(dst_f), type_only: false, is_export: false };
        src = ts_add(files, &src, lang, src_f, &t, &Bind::Named { text: word.to_string(), local: word.to_string() }, None);
        rw.notes.push(format!("{src_f}: imports `{word}` from \"{spec}\""));
    }
    Ok((src, dst))
}

fn flatten_names(p: &crate::tools::Parsed) -> HashSet<String> {
    p.decls.iter().map(|d| d.name.clone()).collect()
}

fn module_expr(m: &[String], name: &str) -> String {
    let mut p = vec!["crate".to_string()];
    p.extend(m.iter().cloned());
    p.push(name.to_string());
    p.join("::")
}

/// Insert a `use` line after the last top-level `use`, else at the top
/// (after inner attributes and `//!` docs).
fn add_use_line(text: &str, line: &str) -> String {
    let (decls, _) = rust_uses(text);
    let mut out = text.to_string();
    if decls.iter().any(|d| d.modctx.is_empty() && text[d.range.clone()].trim_end_matches(';').trim() == line.trim_end_matches(';').trim()) {
        return out;
    }
    if let Some(last) = decls.iter().filter(|d| d.modctx.is_empty()).last() {
        out.insert_str(last.range.end, &format!("\n{line}"));
        return out;
    }
    let mut pos = 0;
    for l in text.split_inclusive('\n') {
        let t = l.trim();
        if t.starts_with("//!") || t.starts_with("#![") || t.is_empty() && pos > 0 {
            pos += l.len();
        } else {
            break;
        }
    }
    out.insert_str(pos, &format!("{line}\n{}", if text[pos..].trim().is_empty() { "" } else { "\n" }));
    out
}

fn remove_leaf(text: &str, l: &UseLeaf, d: &UseDecl) -> (String, usize, bool) {
    for (idx, sibs) in &l.chain {
        if sibs.len() > 1 {
            let out = remove_list_item(text, sibs, *idx);
            let anchor = (d.range.end as isize + out.len() as isize - text.len() as isize) as usize;
            return (out, anchor, false);
        }
    }
    let (out, pos) = delete_range(text, d.range.clone());
    (out, pos, true)
}

fn rewrite_rust(files: &Files, cur: &dyn Fn(&str) -> Option<String>, mv: &Move, mut src: String, mut dst: String, rw: &mut Rewrite) -> Res<(String, String)> {
    let (name, src_f, dst_f) = (mv.name, mv.src, mv.dst);
    if matches!(mv.kind, "impl_item" | "mod_item" | "macro_definition") {
        rw.notes.push(format!("{} blocks: imports were not updated", mv.kind));
        return Ok((src, dst));
    }
    let Some(c) = crate_of(files, src_f) else {
        rw.notes.push(format!("{src_f} is not in a crate module tree: imports were not updated"));
        return Ok((src, dst));
    };
    let Some(md) = c.file_mod.get(dst_f).cloned() else {
        rw.notes.push(format!("{dst_f} is not declared with `mod` in the crate: add `mod`, imports were not updated"));
        return Ok((src, dst));
    };
    let ms = c.file_mod[src_f].clone();
    let new_path = module_expr(&md, name);

    // Visibility.
    if !mv.moved[head_offset(mv.moved)..].starts_with("pub") {
        if let Some(t) = prefix_decl(&dst, Language::Rust, name, mv.kind, "pub(crate) ") {
            dst = t;
            rw.notes.push(format!("`{name}` was private: made pub(crate) so other modules can use it"));
        }
    }

    // Importers (every file of the module tree).
    let mut files_in_tree: Vec<String> = c.file_mod.keys().cloned().collect();
    files_in_tree.sort();
    for f in files_in_tree {
        let fm = c.file_mod[&f].clone();
        let is_dst = f == dst_f;
        let is_src = f == src_f;
        let mut text = if is_dst { dst.clone() } else if is_src { src.clone() } else { match cur(&f).or_else(|| files.read(&f)) { Some(t) => t, None => continue } };
        if !text.contains(name) {
            continue;
        }
        let orig = text.clone();
        let target_of = |l: &UseLeaf| -> bool {
            let mut cx = fm.clone();
            cx.extend(l.modctx.iter().cloned());
            l.local().is_some() && abs_path(&c, &cx, &l.path).is_some_and(|a| a.len() == ms.len() + 1 && a[..ms.len()] == ms[..] && a[ms.len()] == name)
        };
        if !is_src {
            for _ in 0..50 {
                let (decls, leaves) = rust_uses(&text);
                let Some(l) = leaves.iter().find(|l| target_of(l)) else { break };
                let d = &decls[l.decl];
                if is_dst && l.modctx.is_empty() {
                    text = if l.in_group { remove_leaf(&text, l, d).0 } else { delete_range(&text, d.range.clone()).0 };
                } else if !l.in_group {
                    text.replace_range(l.path_range.clone(), &new_path);
                } else {
                    let alias = l.alias.as_ref().map(|a| format!(" as {a}")).unwrap_or_default();
                    let line = format!("{}use {new_path}{alias};", d.vis);
                    let (t1, anchor, deleted) = remove_leaf(&text, l, d);
                    let ls = line_start(&text, d.range.start);
                    let indent = &text[ls..d.range.start];
                    let indent = if indent.trim().is_empty() { indent.to_string() } else { String::new() };
                    text = t1;
                    if deleted {
                        text.insert_str(anchor, &format!("{indent}{line}\n"));
                    } else {
                        text.insert_str(anchor, &format!("\n{indent}{line}"));
                    }
                }
            }
            // A glob import of the source module that supplied the name.
            let (decls, leaves) = rust_uses(&text);
            let skip: Vec<Range<usize>> = decls.iter().map(|d| d.range.clone()).collect();
            let globbed = leaves.iter().any(|l| l.glob && l.modctx.is_empty() && abs_path(&c, &fm, &l.path).is_some_and(|a| a == ms));
            let explicit = leaves.iter().any(|l| l.local() == Some(name));
            if !is_dst && globbed && !explicit && word_matches(&text, name).into_iter().any(|o| !in_any(&skip, o) && !text[..o].ends_with("::")) {
                text = add_use_line(&text, &format!("use {new_path};"));
            }
        }
        // Qualified paths in code (also through `use a::{self as aa}` / `use crate::a;`).
        let (decls, leaves) = rust_uses(&text);
        let skip: Vec<Range<usize>> = decls.iter().map(|d| d.range.clone()).collect();
        let mut aliases: HashMap<String, Vec<String>> = HashMap::new();
        for l in leaves.iter().filter(|l| l.modctx.is_empty() && !l.glob) {
            let mut path = l.path.clone();
            if l.self_leaf || path.last().map(String::as_str) == Some("self") && path.len() > 1 {
                if path.last().map(String::as_str) == Some("self") {
                    path.pop();
                }
            }
            let (Some(local), Some(abs)) = (l.local().map(str::to_string), abs_path(&c, &fm, &path)) else { continue };
            if c.mods.contains_key(&abs) {
                aliases.insert(local, abs);
            }
        }
        let mut qs = qualified(&text, name, &skip);
        qs.sort_by_key(|q| std::cmp::Reverse(q.0));
        for (start, off, segs) in qs {
            let resolved = match aliases.get(&segs[0]) {
                Some(m) => Some(m.iter().chain(&segs[1..]).cloned().collect::<Vec<_>>()),
                None => abs_path(&c, &fm, &segs),
            };
            if resolved.is_some_and(|a| a == ms) {
                text.replace_range(start..off, &if is_dst { String::new() } else { format!("{}::", module_expr(&md, "").trim_end_matches("::")) });
            }
        }
        if text != orig {
            rw.notes.push(format!("{f}: paths to `{name}` {}", if is_dst { "made local" } else { "now point at the destination module" }));
            if is_dst {
                dst = text;
            } else if is_src {
                src = text;
            } else {
                rw.texts.push((f, text));
            }
        }
    }

    // The source still uses it.
    let (decls, leaves) = rust_uses(&src);
    let skip: Vec<Range<usize>> = decls.iter().map(|d| d.range.clone()).collect();
    if word_matches(&src, name).into_iter().any(|o| !in_any(&skip, o) && !src[..o].ends_with("::")) && !leaves.iter().any(|l| l.local() == Some(name)) {
        src = add_use_line(&src, &format!("use {new_path};"));
        rw.notes.push(format!("{src_f}: added `use {new_path};`"));
    }

    // `use` lines the moved code relies on.
    let refs = external_refs(mv.src_orig, Language::Rust, mv.moved_range.clone());
    let uses = |n: &str| refs.as_ref().map_or_else(|| !word_matches(mv.moved, n).is_empty(), |r| r.iter().any(|e| e.name == n));
    let (_, src_leaves) = rust_uses(mv.src_orig);
    for l in src_leaves.iter().filter(|l| l.modctx.is_empty()) {
        let Some(local) = l.local() else { continue };
        if !uses(local) {
            continue;
        }
        let path = if matches!(l.path[0].as_str(), "crate" | "self" | "super") || c.mods.contains_key(&{ let mut k = ms.clone(); k.push(l.path[0].clone()); k }) {
            let Some(abs) = abs_path(&c, &ms, &l.path) else { continue };
            if abs.len() >= 1 && abs[..abs.len() - 1] == md[..] {
                // Defined in the destination module itself.
                drop_unused_leaf(&mut src, local, &l.path, &l.alias, rw, src_f);
                continue;
            }
            let mut p = vec!["crate".to_string()];
            p.extend(abs);
            p.join("::")
        } else {
            l.path.join("::")
        };
        let line = format!("use {path}{};", l.alias.as_ref().map(|a| format!(" as {a}")).unwrap_or_default());
        let (_, dl) = rust_uses(&dst);
        if !dl.iter().any(|x| x.local() == Some(local)) {
            dst = add_use_line(&dst, &line);
            rw.notes.push(format!("{dst_f}: added `{line}` for the moved code"));
        }
        drop_unused_leaf(&mut src, local, &l.path, &l.alias, rw, src_f);
    }

    // Items of the source module the moved code uses: make them reachable
    // (`pub(crate)` when private) and `use` them from the destination.
    if let Some(refs) = &refs {
        for e in refs.iter().filter(|e| e.top_level && e.name != name) {
            let n = &e.name;
            let (_, dl) = rust_uses(&dst);
            if rust_defs(&dst).contains(n) || dl.iter().any(|x| x.local() == Some(n.as_str())) {
                continue;
            }
            let Some(sp) = parse_file(src.clone(), Language::Rust) else { continue };
            let hits: Vec<_> = find_decls(&sp, n).into_iter().filter(|d| d.qname == d.name).collect();
            let [sd] = hits.as_slice() else { continue };
            let kind = sd.kind.clone();
            if !src[sd.start + head_offset(&src[sd.start..sd.end])..sd.end].starts_with("pub") {
                match prefix_decl(&src, Language::Rust, n, &kind, "pub(crate) ") {
                    Some(t) => {
                        src = t;
                        rw.notes.push(format!("{src_f}: `{n}` was private: made pub(crate) (the moved code uses it)"));
                    }
                    None => {
                        rw.notes.push(format!("{src_f}: could not make `{n}` pub(crate): needs manual update"));
                        continue;
                    }
                }
            }
            let line = format!("use {};", module_expr(&ms, n));
            dst = add_use_line(&dst, &line);
            rw.notes.push(format!("{dst_f}: added `{line}` for the moved code"));
        }
    }
    Ok((src, dst))
}

fn drop_unused_leaf(src: &mut String, local: &str, path: &[String], alias: &Option<String>, rw: &mut Rewrite, src_f: &str) {
    let (decls, leaves) = rust_uses(src);
    let skip: Vec<Range<usize>> = decls.iter().map(|d| d.range.clone()).collect();
    if uses_outside(src, &skip, local) {
        return;
    }
    if let Some(l) = leaves.iter().find(|l| l.modctx.is_empty() && l.path == path && l.alias == *alias) {
        *src = remove_leaf(src, l, &decls[l.decl]).0;
        rw.notes.push(format!("{src_f}: removed unused `use` of `{local}`"));
    }
}
