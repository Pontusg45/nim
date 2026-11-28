use crate::error::{Error, Result};
use crate::hash::Hash;
use crate::object::{CstItem, FileObject, NodeObject, Object};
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

    let ctx = Ctx { store, ast, own: &own, first_tok: &first_tok, anchors: RefCell::default() };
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
}

impl Ctx<'_> {
    fn s(&self, id: u32) -> Result<String> {
        Ok(self.ast.strings.get(id).ok_or_else(bad)?.to_string())
    }

    /// Emit Open, interleaved tokens/children, Close for node `idx`.
    /// Anchor children become their own objects.
    fn emit(&self, idx: u32, out: &mut Vec<CstItem>) -> Result<()> {
        let node = &self.ast.nodes[idx as usize];
        let kind = self.ast.kind_table.get(node.kind).ok_or_else(bad)?.to_string();
        out.push(CstItem::Open { kind });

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
        Ok(CstItem::Token {
            kind: self.ast.kind_table.get(t.kind).ok_or_else(bad)?.to_string(),
            named: t.named,
            leading: self.s(t.leading)?,
            text: self.s(t.text)?,
        })
    }
}

/// Reconstruct the exact source bytes of a stored file.
pub fn render_file(store: &Store, file: &FileObject) -> Result<Vec<u8>> {
    match file {
        FileObject::Opaque { bytes } => Ok(bytes.clone()),
        FileObject::Cst { root, trailing, .. } => {
            let mut out = String::new();
            render_node(store, root, &mut out)?;
            out.push_str(trailing);
            Ok(out.into_bytes())
        }
    }
}

fn render_node(store: &Store, h: &Hash, out: &mut String) -> Result<()> {
    match store.get(h)? {
        Object::Node(n) => {
            for item in &n.items {
                match item {
                    CstItem::Token { leading, text, .. } => {
                        out.push_str(leading);
                        out.push_str(text);
                    }
                    CstItem::Anchor(a) => render_node(store, a, out)?,
                    CstItem::Open { .. } | CstItem::Close => {}
                }
            }
            Ok(())
        }
        _ => Err(Error::WrongObjectType { hash: *h, expected: "node" }),
    }
}
