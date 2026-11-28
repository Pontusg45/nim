//! Anchors: the units of identity, diff and merge (spec §3.3).

use xxhash_rust::xxh3::Xxh3;

use crate::format::{AstFile, FLAG_ANCHOR, FLAG_ERROR, FLAG_EXTRA};
use crate::spec;

/// One item of an anchor's own content, in document order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnItem {
    /// A token not inside any child anchor. `trivia` marks comment tokens.
    Token { kind: String, leading: String, text: String, trivia: bool },
    /// Placeholder for child anchor `anchors[i]`.
    Child(usize),
}

#[derive(Debug, Clone)]
pub struct Anchor {
    /// Index into `AstFile.nodes`.
    pub node: u32,
    pub kind: String,
    pub name: Option<String>,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// BLAKE3 over every token (kind, leading trivia, text) in the subtree.
    pub content_hash: [u8; 32],
    /// `Node.shape_hash` of the anchor node.
    pub shape_hash: u64,
    /// BLAKE3 over own tokens (child anchors excluded, so adding or removing
    /// a child does not change it).
    pub own_content: [u8; 32],
    /// xxh3 over own non-trivia token texts.
    pub own_shape: u64,
    pub own: Vec<OwnItem>,
    /// Sorted xxh3 hashes of every code (non-trivia) token text in the
    /// subtree: the multiset used for body similarity.
    pub token_bag: Vec<u64>,
    /// An ERROR/MISSING node lies in this anchor's own region.
    pub error: bool,
    pub span: (u32, u32),
}

/// Anchors of one file in preorder (= document order).
#[derive(Debug, Clone, Default)]
pub struct AnchorTree {
    pub anchors: Vec<Anchor>,
    /// Top-level anchors (no enclosing anchor), in order.
    pub roots: Vec<usize>,
    /// Own items of the file root: tokens outside every anchor and a
    /// `Child` slot per root anchor. The file's trailing bytes (after the
    /// last token) are a final token of kind [`EOF_KIND`] with empty text.
    pub root_own: Vec<OwnItem>,
}

/// Kind of the pseudo-token holding a file's trailing bytes in `root_own`.
pub const EOF_KIND: &str = "<eof>";

impl AnchorTree {
    pub fn len(&self) -> usize {
        self.anchors.len()
    }
    pub fn is_empty(&self) -> bool {
        self.anchors.is_empty()
    }
    /// Children of `parent` (`None` = file root).
    pub fn children_of(&self, parent: Option<usize>) -> &[usize] {
        match parent {
            Some(p) => &self.anchors[p].children,
            None => &self.roots,
        }
    }
}

fn s(ast: &AstFile, id: u32) -> &str {
    ast.strings.get(id).unwrap_or("")
}

fn node_name(ast: &AstFile, idx: u32, spec: Option<&spec::LanguageSpec>) -> Option<String> {
    let node = ast.node(idx)?;
    if node.first_child_idx().is_some() {
        if let Some(id) = node.identity_idx() {
            return ast.strings.get(id).map(str::to_string);
        }
    }
    let kind = ast.kind_str(node)?;
    if spec.is_some_and(|sp| sp.names_via_child(kind)) {
        for c in ast.children(idx) {
            if ast.nodes[c as usize].flags & FLAG_EXTRA != 0 {
                continue;
            }
            return node_name(ast, c, spec);
        }
    }
    None
}

/// Build the anchor tree of `ast` from its `FLAG_ANCHOR` nodes.
pub fn anchor_tree(ast: &AstFile) -> AnchorTree {
    let spec = spec::by_id(ast.language);
    let n = ast.nodes.len();
    let mut tree = AnchorTree::default();
    // Innermost enclosing anchor (inclusive) of each node.
    let mut enc: Vec<Option<usize>> = vec![None; n];
    // Depth-first preorder: doc-comment attachment can re-parent a node to a
    // later index, so `nodes` order is not necessarily preorder.
    let mut order = Vec::with_capacity(n);
    let mut stack = if n > 0 { vec![0u32] } else { Vec::new() };
    while let Some(i) = stack.pop() {
        order.push(i as usize);
        let kids: Vec<u32> = ast.children(i).collect();
        stack.extend(kids.into_iter().rev());
    }
    for i in order {
        let node = &ast.nodes[i];
        let up = node.parent_idx().and_then(|p| enc.get(p as usize).copied().flatten());
        if node.flags & FLAG_ANCHOR != 0 {
            let a = tree.anchors.len();
            tree.anchors.push(Anchor {
                node: i as u32,
                kind: ast.kind_str(node).unwrap_or("unknown").to_string(),
                name: node_name(ast, i as u32, spec),
                parent: up,
                children: Vec::new(),
                content_hash: [0; 32],
                shape_hash: node.shape_hash,
                own_content: [0; 32],
                own_shape: 0,
                own: Vec::new(),
                token_bag: Vec::new(),
                error: false,
                span: (node.span_start, node.span_end),
            });
            match up {
                Some(p) => tree.anchors[p].children.push(a),
                None => tree.roots.push(a),
            }
            enc[i] = Some(a);
        } else {
            enc[i] = up;
        }
    }

    let chain = |mut a: Option<usize>, anchors: &[Anchor]| {
        let mut v = Vec::new();
        while let Some(x) = a {
            v.push(x);
            a = anchors[x].parent;
        }
        v
    };

    // Error regions.
    for (node, inner) in ast.nodes.iter().zip(&enc) {
        if let (true, Some(inner)) = (node.flags & FLAG_ERROR != 0, inner) {
            tree.anchors[*inner].error = true;
        }
    }

    // Tokens: content hashes and own items.
    let mut content: Vec<blake3::Hasher> = vec![blake3::Hasher::new(); tree.anchors.len()];
    for t in &ast.tokens {
        let kind = ast.kind_table.get(t.kind).unwrap_or("");
        let (leading, text) = (s(ast, t.leading), s(ast, t.text));
        let trivia = ast.nodes.get(t.owner as usize).is_some_and(|n| n.flags & FLAG_EXTRA != 0);
        let Some(inner) = enc.get(t.owner as usize).copied().flatten() else {
            tree.root_own.push(OwnItem::Token {
                kind: kind.to_string(),
                leading: leading.to_string(),
                text: text.to_string(),
                trivia,
            });
            continue;
        };
        let top = *chain(Some(inner), &tree.anchors).last().expect("non-empty chain");
        if tree.root_own.last() != Some(&OwnItem::Child(top)) {
            tree.root_own.push(OwnItem::Child(top));
        }
        let ch = chain(Some(inner), &tree.anchors);
        let text_hash = xxhash_rust::xxh3::xxh3_64(text.as_bytes());
        for (k, &a) in ch.iter().enumerate() {
            if !trivia {
                tree.anchors[a].token_bag.push(text_hash);
            }
            for part in [kind, leading, text] {
                content[a].update(&(part.len() as u32).to_le_bytes());
                content[a].update(part.as_bytes());
            }
            let own = &mut tree.anchors[a].own;
            if k == 0 {
                own.push(OwnItem::Token {
                    kind: kind.to_string(),
                    leading: leading.to_string(),
                    text: text.to_string(),
                    trivia,
                });
            } else {
                let child = ch[k - 1];
                if own.last() != Some(&OwnItem::Child(child)) {
                    own.push(OwnItem::Child(child));
                }
            }
        }
    }

    tree.root_own.push(OwnItem::Token {
        kind: EOF_KIND.to_string(),
        leading: s(ast, ast.trailing).to_string(),
        text: String::new(),
        trivia: false,
    });

    for (a, hasher) in content.into_iter().enumerate() {
        let anchor = &mut tree.anchors[a];
        anchor.content_hash = *hasher.finalize().as_bytes();
        anchor.token_bag.sort_unstable();
        let mut oc = blake3::Hasher::new();
        let mut os = Xxh3::new();
        for item in &anchor.own {
            match item {
                OwnItem::Token { kind, leading, text, trivia } => {
                    oc.update(b"T");
                    for part in [kind, leading, text] {
                        oc.update(&(part.len() as u32).to_le_bytes());
                        oc.update(part.as_bytes());
                    }
                    if !trivia {
                        os.update(&(text.len() as u32).to_le_bytes());
                        os.update(text.as_bytes());
                    }
                }
                OwnItem::Child(_) => {}
            }
        }
        anchor.own_content = *oc.finalize().as_bytes();
        anchor.own_shape = os.digest();
    }
    tree
}

/// Render a tree's text from its own items (`root_own` and each anchor's `own`).
pub fn render_anchor_tree(tree: &AnchorTree) -> String {
    fn walk(tree: &AnchorTree, items: &[OwnItem], out: &mut String) {
        for item in items {
            match item {
                OwnItem::Token { leading, text, .. } => {
                    out.push_str(leading);
                    out.push_str(text);
                }
                OwnItem::Child(c) => walk(tree, &tree.anchors[*c].own, out),
            }
        }
    }
    let mut out = String::new();
    walk(tree, &tree.root_own, &mut out);
    out
}

/// Anchors that own each line of the source (0-based lines; a trailing
/// newline does not start a line).
///
/// A line's owners are the innermost anchors of the tokens whose text lies on
/// it. A line with no token text (blank) gets the anchor of the token whose
/// leading trivia covers it. Lines outside every anchor are empty.
pub fn line_owners(ast: &AstFile, tree: &AnchorTree) -> Vec<Vec<usize>> {
    let n = ast.nodes.len();
    let mut at: Vec<Option<usize>> = vec![None; n];
    for (a, an) in tree.anchors.iter().enumerate() {
        if let Some(slot) = at.get_mut(an.node as usize) {
            *slot = Some(a);
        }
    }
    // Innermost enclosing anchor (inclusive) per node, memoised.
    let mut enc: Vec<Option<Option<usize>>> = vec![None; n];
    let mut enclosing = |start: u32| -> Option<usize> {
        let mut path = Vec::new();
        let mut cur = Some(start);
        let found = loop {
            let Some(i) = cur else { break None };
            let iu = i as usize;
            if iu >= n {
                break None;
            }
            if let Some(e) = enc[iu] {
                break e;
            }
            if let Some(a) = at[iu] {
                path.push(iu);
                break Some(a);
            }
            path.push(iu);
            cur = ast.nodes[iu].parent_idx();
        };
        for p in path {
            enc[p] = Some(found);
        }
        found
    };

    let mut lines: Vec<Vec<usize>> = vec![Vec::new()];
    let mut fallback: Vec<Option<usize>> = vec![None];
    let mut ends_newline = false;
    for t in &ast.tokens {
        let owner = enclosing(t.owner);
        let (leading, text) = (s(ast, t.leading), s(ast, t.text));
        for _ in leading.matches('\n') {
            lines.push(Vec::new());
            fallback.push(owner);
        }
        if !text.is_empty() {
            if let Some(o) = owner {
                lines.last_mut().unwrap().push(o);
            }
            for rest in text.split('\n').skip(1) {
                // Only lines that hold some of this token's text.
                lines.push(if rest.is_empty() { Vec::new() } else { owner.into_iter().collect() });
                fallback.push(owner);
            }
            ends_newline = text.ends_with('\n');
        } else if !leading.is_empty() {
            ends_newline = leading.ends_with('\n');
        }
    }
    let trailing = ast.strings.get(ast.trailing).unwrap_or("");
    for _ in trailing.matches('\n') {
        lines.push(Vec::new());
        fallback.push(None);
    }
    if !trailing.is_empty() {
        ends_newline = trailing.ends_with('\n');
    }
    if ends_newline {
        lines.pop();
        fallback.pop();
    }
    for (l, f) in lines.iter_mut().zip(fallback) {
        if l.is_empty() {
            l.extend(f);
        }
        l.sort_unstable();
        l.dedup();
    }
    lines
}
