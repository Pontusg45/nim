use tree_sitter::Parser;

use crate::format::{self, AstFile, Node, Token, FLAG_ANCHOR, FLAG_ERROR, FLAG_EXTRA, FLAG_NAMED, NULL_INDEX};
use crate::spec::LanguageSpec;
use crate::Language;

/// A tree-sitter parser configured for `lang`. `None` if the grammar cannot
/// be loaded (an ABI mismatch, i.e. a build bug).
pub fn new_parser(lang: Language) -> Option<Parser> {
    let mut parser = Parser::new();
    parser.set_language(&(lang.spec().ts_language)()).ok()?;
    Some(parser)
}

pub fn parse(source: &str, language: Language) -> crate::Result<AstFile> {
    let mut parser = new_parser(language).ok_or_else(|| crate::Error::Parse("grammar failed to load".into()))?;

    let tree = parser
        .parse(source, None)
        .ok_or_else(|| crate::Error::Parse("tree-sitter parse returned None".into()))?;
    Ok(ast_from_tree(&tree, source, language))
}

/// Build the `AstFile` of `source` from its tree-sitter tree.
pub fn ast_from_tree(tree: &tree_sitter::Tree, source: &str, language: Language) -> AstFile {
    let spec = language.spec();
    let source_hash = format::compute_source_hash(source.as_bytes());
    let mut ast = AstFile::new(language.id(), source_hash);

    let root = tree.root_node();
    let mut ctx = TokenCtx { source, spec, prev_end: 0, ok: true, tokens: Vec::new() };
    build_node(&mut ast, &root, NULL_INDEX, &mut ctx);
    attach_doc_comments(&mut ast, source, spec);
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
    ast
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

/// Children of `idx` as a vector.
fn child_vec(ast: &AstFile, idx: u32) -> Vec<u32> {
    ast.children(idx).collect()
}

fn relink(ast: &mut AstFile, parent: u32, children: &[u32]) {
    ast.nodes[parent as usize].first_child = children.first().copied().unwrap_or(NULL_INDEX);
    for (k, &c) in children.iter().enumerate() {
        let node = &mut ast.nodes[c as usize];
        node.parent = parent;
        node.next_sibling = children.get(k + 1).copied().unwrap_or(NULL_INDEX);
    }
}

/// True when only spaces/tabs separate `pos` from the start of its line.
fn at_line_start(source: &str, pos: usize) -> bool {
    source[..pos].chars().rev().take_while(|&c| c != '\n').all(|c| c == ' ' || c == '\t' || c == '\u{FEFF}')
}

/// Whitespace with at most one newline (no blank line) between `a` and `b`.
fn adjacent(source: &str, a: usize, b: usize) -> bool {
    let gap = &source[a..b];
    gap.chars().all(char::is_whitespace) && gap.matches('\n').count() <= 1
}

/// Move doc comments directly above a declaration anchor into that anchor,
/// so they move with it and hash with it (spec §10 open question, resolved).
/// A comment qualifies when it starts its own line and no blank line separates
/// it from the declaration (or from the next comment of the same run).
fn attach_doc_comments(ast: &mut AstFile, source: &str, spec: &LanguageSpec) {
    for p in 0..ast.nodes.len() as u32 {
        let kids = child_vec(ast, p);
        if kids.len() < 2 {
            continue;
        }
        let mut moves: Vec<(u32, Vec<u32>)> = Vec::new();
        let mut taken = std::collections::HashSet::new();
        for k in 1..kids.len() {
            let d = &ast.nodes[kids[k] as usize];
            let kind = ast.kind_table.get(d.kind).unwrap_or("");
            // Doc comments attach to declarations; prefix code (attributes)
            // to any anchor, so it moves with the statement it annotates.
            let decl = spec.is_decl(kind);
            if d.flags & FLAG_ANCHOR == 0 || (!decl && spec.attached_prefix_kinds.is_empty()) {
                continue;
            }
            let mut start = d.span_start as usize;
            let mut run = Vec::new();
            for j in (0..k).rev() {
                let c = &ast.nodes[kids[j] as usize];
                let ckind = ast.kind_table.get(c.kind).unwrap_or("");
                let doc = decl && c.flags & FLAG_EXTRA != 0 && spec.doc_comment_kinds.contains(&ckind);
                let prefix = spec.attached_prefix_kinds.contains(&ckind);
                if !(doc || prefix)
                    || taken.contains(&kids[j])
                    || !adjacent(source, c.span_end as usize, start)
                    || !at_line_start(source, c.span_start as usize)
                {
                    break;
                }
                start = c.span_start as usize;
                run.push(kids[j]);
            }
            if !run.is_empty() {
                run.reverse();
                taken.extend(run.iter().copied());
                moves.push((kids[k], run));
            }
        }
        if moves.is_empty() {
            continue;
        }
        let remaining: Vec<u32> = kids.iter().copied().filter(|c| !taken.contains(c)).collect();
        relink(ast, p, &remaining);
        for (d, run) in moves {
            for &r in &run {
                ast.nodes[r as usize].flags &= !FLAG_ANCHOR;
            }
            let mut dk = run.clone();
            dk.extend(child_vec(ast, d));
            relink(ast, d, &dk);
            ast.nodes[d as usize].span_start = ast.nodes[run[0] as usize].span_start;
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
    for i in postorder(ast) {
        let i = i as usize;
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

/// Node indices with every child before its parent.
fn postorder(ast: &AstFile) -> Vec<u32> {
    let mut out = Vec::with_capacity(ast.nodes.len());
    if ast.nodes.is_empty() {
        return out;
    }
    let mut pre = Vec::with_capacity(ast.nodes.len());
    let mut stack = vec![0u32];
    while let Some(i) = stack.pop() {
        pre.push(i);
        let kids: Vec<u32> = ast.children(i).collect();
        stack.extend(kids.into_iter().rev());
    }
    out.extend(pre.into_iter().rev());
    out
}
