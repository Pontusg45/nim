use crate::error::{Error, Result};
use crate::hash::Hash;
use crate::object::{Conflict, CstItem, FileObject, NodeObject, Object};
use crate::store::Store;
use nimt_core::format::{AstFile, FLAG_ANCHOR, NULL_INDEX};
use std::cell::RefCell;
use std::collections::HashMap;

/// Store the CST of a lossless `AstFile` as a DAG of `NodeObject`s.
/// The returned `FileObject` is not stored; the caller puts it.
pub fn store_cst(store: &Store, ast: &AstFile) -> Result<FileObject> {
    store_cst_anchors(store, ast).map(|(f, _)| f)
}

/// Like [`store_cst`], also returning the object hash of every anchor,
/// keyed by its index in `ast.nodes`. Each `FLAG_ANCHOR` node is its own
/// `NodeObject`; everything else is inlined into its enclosing anchor.
pub fn store_cst_anchors(store: &Store, ast: &AstFile) -> Result<(FileObject, HashMap<u32, Hash>)> {
    if !ast.lossless {
        return Err(Error::NotLossless);
    }
    let trailing = if ast.trailing == NULL_INDEX {
        String::new()
    } else {
        ast.strings.get(ast.trailing).ok_or_else(bad)?.to_string()
    };
    let n = ast.nodes.len();

    // Own tokens per node, and index of the first token of each subtree.
    let mut own: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut first_tok: Vec<usize> = vec![usize::MAX; n];
    for (ti, t) in ast.tokens.iter().enumerate() {
        let owner = t.owner as usize;
        if owner >= n {
            return Err(bad());
        }
        own[owner].push(ti);
        let mut cur = owner as u32;
        loop {
            let slot = &mut first_tok[cur as usize];
            if *slot != usize::MAX {
                break;
            }
            *slot = ti;
            match ast.nodes[cur as usize].parent_idx() {
                Some(p) => cur = p,
                None => break,
            }
        }
    }

    let grammar = nimt_core::spec::by_id(ast.language).map(|s| (s.ts_language)());
    let ctx = Ctx { store, ast, own: &own, first_tok: &first_tok, anchors: RefCell::default(), grammar };
    let root = if n == 0 {
        store.put(&Object::Node(NodeObject { items: Vec::new() }))?
    } else {
        let mut items = Vec::new();
        ctx.emit(0, &mut items)?;
        store.put(&Object::Node(NodeObject { items }))?
    };
    Ok((FileObject::Cst { language: ast.language, root, trailing }, ctx.anchors.into_inner()))
}

fn bad() -> Error {
    Error::Encode("invalid ast: dangling index".into())
}

struct Ctx<'a> {
    store: &'a Store,
    ast: &'a AstFile,
    own: &'a [Vec<usize>],
    first_tok: &'a [usize],
    anchors: RefCell<HashMap<u32, Hash>>,
    /// The file's grammar, for kind ids.
    grammar: Option<tree_sitter::Language>,
}

impl Ctx<'_> {
    fn s(&self, id: u32) -> Result<String> {
        Ok(self.ast.strings.get(id).ok_or_else(bad)?.to_string())
    }

    /// Emit Open, interleaved tokens/children, Close for node `idx`.
    /// Anchor children become their own objects.
    fn emit(&self, idx: u32, out: &mut Vec<CstItem>) -> Result<()> {
        let node = &self.ast.nodes[idx as usize];
        let kind = self.ast.kind_table.get(node.kind).ok_or_else(bad)?;
        out.push(match self.grammar.as_ref().and_then(|g| nimt_core::spec::kind_id(g, kind, true)) {
            Some(id) => CstItem::OpenId(id),
            None => CstItem::Open { kind: kind.to_string() },
        });

        // Child ordering key: first token index in subtree; tokenless
        // children inherit the previous child's key (they render nothing).
        let mut children: Vec<(usize, u32)> = Vec::new();
        let mut prev_key = 0usize;
        for ci in self.ast.children(idx) {
            let ft = self.first_tok[ci as usize];
            let key = if ft == usize::MAX { prev_key } else { ft };
            prev_key = key;
            children.push((key, ci));
        }

        let own = &self.own[idx as usize];
        let mut oi = 0;
        for (key, ci) in children {
            while oi < own.len() && own[oi] < key {
                out.push(self.token(own[oi])?);
                oi += 1;
            }
            if self.ast.nodes[ci as usize].flags & FLAG_ANCHOR != 0 {
                let mut sub = Vec::new();
                self.emit(ci, &mut sub)?;
                let h = self.store.put(&Object::Node(NodeObject { items: sub }))?;
                self.anchors.borrow_mut().insert(ci, h);
                out.push(CstItem::Anchor(h));
            } else {
                self.emit(ci, out)?;
            }
        }
        while oi < own.len() {
            out.push(self.token(own[oi])?);
            oi += 1;
        }
        out.push(CstItem::Close);
        Ok(())
    }

    fn token(&self, ti: usize) -> Result<CstItem> {
        let t = &self.ast.tokens[ti];
        let kind = self.ast.kind_table.get(t.kind).ok_or_else(bad)?;
        let (leading, text) = (self.s(t.leading)?, self.s(t.text)?);
        Ok(match self.grammar.as_ref().and_then(|g| nimt_core::spec::kind_id(g, kind, t.named)) {
            Some(kind) => CstItem::TokenId { kind, leading, text },
            None => CstItem::Token { kind: kind.to_string(), named: t.named, leading, text },
        })
    }
}

/// Reconstruct the exact source bytes of a stored file. Conflicted files
/// get conflict markers.
pub fn render_file(store: &Store, file: &FileObject) -> Result<Vec<u8>> {
    match file {
        FileObject::Opaque { bytes } => Ok(bytes.clone()),
        FileObject::Conflicted { view, conflicts } => {
            Ok(render_markers(&render_view(store, &file_object(store, view)?)?, conflicts))
        }
        FileObject::Cst { root, trailing, .. } => {
            let mut out = String::new();
            render_node(store, root, &mut out)?;
            out.push_str(trailing);
            Ok(out.into_bytes())
        }
    }
}

/// Bytes of a file, with ours' side in conflict regions (no markers).
pub fn render_view(store: &Store, file: &FileObject) -> Result<Vec<u8>> {
    match file {
        FileObject::Conflicted { view, .. } => render_view(store, &file_object(store, view)?),
        f => render_file(store, f),
    }
}

pub fn file_object(store: &Store, h: &Hash) -> Result<FileObject> {
    match store.get(h)? {
        Object::File(f) => Ok(f),
        _ => Err(Error::WrongObjectType { hash: *h, expected: "file" }),
    }
}

pub const MARKER_OURS: &str = "<<<<<<< ours";
pub const MARKER_BASE: &str = "||||||| base";
pub const MARKER_SEP: &str = "=======";
pub const MARKER_THEIRS: &str = ">>>>>>> theirs";

/// The view with each conflict region replaced by git-style markers
/// (diff3 style, with the base section). Markers always start a line.
pub fn render_markers(view: &[u8], conflicts: &[Conflict]) -> Vec<u8> {
    let mut out = Vec::with_capacity(view.len());
    let mut pos = 0usize;
    let mut sorted: Vec<&Conflict> = conflicts.iter().collect();
    sorted.sort_by_key(|c| (c.start, c.end));
    for c in sorted {
        let (start, end) = (c.start as usize, (c.end as usize).max(c.start as usize));
        if start < pos || end > view.len() {
            continue; // overlapping or out of range: leave the view as is
        }
        // Keep the region's leading whitespace up to its last newline outside
        // the markers, so they start a line.
        let lead = if c.id.is_some() { leading_lines(&view[start..end]) } else { 0 };
        out.extend_from_slice(&view[pos..start + lead]);
        if !out.is_empty() && out.last() != Some(&b'\n') {
            out.push(b'\n');
        }
        let side = |out: &mut Vec<u8>, marker: &str, text: &Option<Vec<u8>>| {
            out.extend_from_slice(marker.as_bytes());
            out.push(b'\n');
            if let Some(t) = text {
                // Anchor sides start with the anchor's leading whitespace; line
                // and whole-file sides are kept as they are.
                let t = if c.id.is_some() { &t[leading_lines(t)..] } else { &t[..] };
                let t = t.strip_suffix(b"\n").unwrap_or(t);
                if !t.is_empty() {
                    out.extend_from_slice(t);
                    out.push(b'\n');
                }
            }
        };
        side(&mut out, MARKER_OURS, &c.ours);
        side(&mut out, MARKER_BASE, &c.base);
        side(&mut out, MARKER_SEP, &c.theirs);
        out.extend_from_slice(MARKER_THEIRS.as_bytes());
        let rest = &view[end..];
        if !rest.starts_with(b"\n") {
            out.push(b'\n');
        }
        pos = end;
    }
    out.extend_from_slice(&view[pos..]);
    out
}

/// Length of the leading whitespace of `t` up to and including its last newline.
fn leading_lines(t: &[u8]) -> usize {
    let ws = t.iter().take_while(|b| b.is_ascii_whitespace()).count();
    t[..ws].iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1)
}

fn render_node(store: &Store, h: &Hash, out: &mut String) -> Result<()> {
    match store.get(h)? {
        Object::Node(n) => {
            for item in &n.items {
                match item {
                    CstItem::Token { leading, text, .. } | CstItem::TokenId { leading, text, .. } => {
                        out.push_str(leading);
                        out.push_str(text);
                    }
                    CstItem::Anchor(a) => render_node(store, a, out)?,
                    CstItem::Open { .. } | CstItem::OpenId(_) | CstItem::Close => {}
                }
            }
            Ok(())
        }
        _ => Err(Error::WrongObjectType { hash: *h, expected: "node" }),
    }
}
