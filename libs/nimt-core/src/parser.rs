use tree_sitter::Parser;

use crate::format::{self, AstFile, Node, Token, FLAG_ANCHOR, FLAG_ERROR, FLAG_EXTRA, FLAG_NAMED, NULL_INDEX};
use crate::spec::LanguageSpec;
use crate::Language;

pub fn parse(source: &str, language: Language) -> crate::Result<AstFile> {
    let spec = language.spec();
    let mut parser = Parser::new();
    let ts_lang = (spec.ts_language)();
    parser
        .set_language(&ts_lang)
        .map_err(|e| crate::Error::Parse(e.to_string()))?;

    let tree = parser
        .parse(source, None)
        .ok_or_else(|| crate::Error::Parse("tree-sitter parse returned None".into()))?;

    let source_hash = format::compute_source_hash(source.as_bytes());
    let mut ast = AstFile::new(language.id(), source_hash);

    let root = tree.root_node();
    let mut ctx = TokenCtx { source, spec, prev_end: 0, ok: true, tokens: Vec::new() };
    build_node(&mut ast, &root, NULL_INDEX, &mut ctx);
    if ctx.ok {
        let trailing = &source[ctx.prev_end..];
        ast.trailing = if trailing.is_empty() { NULL_INDEX } else { ast.strings.intern(trailing) };
        ast.tokens = ctx
            .tokens
            .into_iter()
            .map(|(mut t, kind)| {
                t.kind = ast.kind_table.intern(kind);
                t
            })
            .collect();
        ast.lossless = true;
    }
    compute_hashes(&mut ast);

    Ok(ast)
}

fn extract_identity(
    strings: &mut crate::format::StringTable,
    ts_node: &tree_sitter::Node,
    source: &[u8],
    spec: &LanguageSpec,
) -> u32 {
    if let Some(name_node) = ts_node.child_by_field_name(spec.name_field_for(ts_node.kind())) {
        let name = name_node.utf8_text(source).unwrap_or_default();
        return strings.intern(name);
    }
    if ts_node.named_child_count() == 0 {
        let text = ts_node.utf8_text(source).unwrap_or_default();
        return strings.intern(text);
    }
    NULL_INDEX
}

struct TokenCtx<'a> {
    source: &'a str,
    spec: &'static LanguageSpec,
    prev_end: usize,
    ok: bool,
    /// Token kinds are interned after the named-node pass so named kind ids
    /// (which feed `shape_hash`) stay identical to the pre-token layout.
    tokens: Vec<(Token, &'static str)>,
}

fn push_token(ast: &mut AstFile, ts_node: &tree_sitter::Node, owner: u32, ctx: &mut TokenCtx) {
    if !ctx.ok {
        return;
    }
    let (start, end) = (ts_node.start_byte(), ts_node.end_byte());
    if start < ctx.prev_end
        || !ctx.source.is_char_boundary(start)
        || !ctx.source.is_char_boundary(end)
    {
        ctx.ok = false;
        ctx.tokens.clear();
        return;
    }
    let leading = ast.strings.intern(&ctx.source[ctx.prev_end..start]);
    let text = ast.strings.intern(&ctx.source[start..end]);
    if ts_node.is_missing() || ts_node.is_error() {
        ast.nodes[owner as usize].flags |= FLAG_ERROR;
    }
    let token = Token { owner, kind: 0, named: ts_node.is_named(), leading, text };
    ctx.tokens.push((token, ts_node.kind()));
    ctx.prev_end = end;
}

fn build_node(ast: &mut AstFile, ts_node: &tree_sitter::Node, parent: u32, ctx: &mut TokenCtx) -> u32 {
    let source = ctx.source.as_bytes();
    let kind_id = ast.kind_table.intern(ts_node.kind());

    let identity = extract_identity(&mut ast.strings, ts_node, source, ctx.spec);

    let mut flags = FLAG_NAMED;
    if ts_node.is_extra() {
        flags |= FLAG_EXTRA;
    }
    if ts_node.is_error() || ts_node.is_missing() {
        flags |= FLAG_ERROR;
    }
    if !ts_node.is_extra() && parent != NULL_INDEX {
        let parent_kind = ast.kind_table.get(ast.nodes[parent as usize].kind).unwrap_or("");
        if ctx.spec.is_decl(ts_node.kind()) || ctx.spec.is_container(parent_kind) {
            flags |= FLAG_ANCHOR;
        }
    }

    let node_idx = ast.nodes.len() as u32;
    ast.nodes.push(Node {
        kind: kind_id,
        flags,
        identity,
        parent,
        first_child: NULL_INDEX,
        next_sibling: NULL_INDEX,
        shape_hash: 0,
        span_start: ts_node.start_byte() as u32,
        span_end: ts_node.end_byte() as u32,
    });

    if ts_node.child_count() == 0 {
        push_token(ast, ts_node, node_idx, ctx);
    } else {
        let mut prev_child = NULL_INDEX;
        visit_children(ast, ts_node, node_idx, &mut prev_child, ctx);
    }

    node_idx
}

/// Walk all children (named and anonymous) in document order. Named children
/// become AstFile nodes linked under `owner`; leaves become tokens.
fn visit_children(
    ast: &mut AstFile,
    ts_node: &tree_sitter::Node,
    owner: u32,
    prev_child: &mut u32,
    ctx: &mut TokenCtx,
) {
    for i in 0..ts_node.child_count() {
        let Some(child) = ts_node.child(i) else { continue };
        if child.is_named() {
            let child_idx = build_node(ast, &child, owner, ctx);
            if *prev_child == NULL_INDEX {
                ast.nodes[owner as usize].first_child = child_idx;
            } else {
                ast.nodes[*prev_child as usize].next_sibling = child_idx;
            }
            *prev_child = child_idx;
        } else if child.child_count() == 0 {
            push_token(ast, &child, owner, ctx);
        } else {
            visit_children(ast, &child, owner, prev_child, ctx);
        }
    }
}

fn compute_hashes(ast: &mut AstFile) {
    // Own token texts per node, in document order.
    let mut own: Vec<Vec<u32>> = vec![Vec::new(); ast.nodes.len()];
    for t in &ast.tokens {
        if let Some(v) = own.get_mut(t.owner as usize) {
            v.push(t.text);
        }
    }
    for i in (0..ast.nodes.len()).rev() {
        let mut child_hashes = Vec::new();
        let mut child_idx = ast.nodes[i].first_child_idx();
        while let Some(idx) = child_idx {
            let child = &ast.nodes[idx as usize];
            if child.flags & FLAG_EXTRA == 0 {
                child_hashes.push(child.shape_hash);
            }
            child_idx = child.next_sibling_idx();
        }
        let node = &ast.nodes[i];
        let identity_bytes = node.identity_idx()
            .and_then(|id| ast.strings.get(id))
            .map(|s| s.as_bytes())
            .unwrap_or(b"");
        let texts: Vec<&str> = own[i].iter().filter_map(|&id| ast.strings.get(id)).collect();
        ast.nodes[i].shape_hash =
            format::compute_shape_hash(ast.kind_table.get(node.kind).unwrap_or(""), identity_bytes, &texts, &child_hashes);
    }
}
