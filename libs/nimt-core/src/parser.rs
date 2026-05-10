use tree_sitter::Parser;

use crate::format::{self, AstFile, Node, NULL_INDEX};
use crate::Language;

pub fn parse(source: &str, language: Language) -> crate::Result<AstFile> {
    let mut parser = Parser::new();
    let ts_lang = match language {
        Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        Language::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
    };
    parser
        .set_language(&ts_lang)
        .map_err(|e| crate::Error::Parse(e.to_string()))?;

    let tree = parser
        .parse(source, None)
        .ok_or_else(|| crate::Error::Parse("tree-sitter parse returned None".into()))?;

    let source_hash = format::compute_source_hash(source.as_bytes());
    let mut ast = AstFile::new(language.id(), source_hash);

    let root = tree.root_node();
    build_node(&mut ast, &root, NULL_INDEX, source.as_bytes());
    compute_hashes(&mut ast);

    Ok(ast)
}

fn extract_identity(
    strings: &mut crate::format::StringTable,
    ts_node: &tree_sitter::Node,
    source: &[u8],
) -> u32 {
    if let Some(name_node) = ts_node.child_by_field_name("name") {
        let name = name_node.utf8_text(source).unwrap_or_default();
        return strings.intern(name);
    }
    if ts_node.named_child_count() == 0 {
        let text = ts_node.utf8_text(source).unwrap_or_default();
        return strings.intern(text);
    }
    NULL_INDEX
}

fn build_node(ast: &mut AstFile, ts_node: &tree_sitter::Node, parent: u32, source: &[u8]) -> u32 {
    let kind_id = ast.kind_table.intern(ts_node.kind());

    let identity = extract_identity(&mut ast.strings, ts_node, source);

    let node_idx = ast.nodes.len() as u32;
    ast.nodes.push(Node {
        kind: kind_id,
        flags: 0,
        identity,
        parent,
        first_child: NULL_INDEX,
        next_sibling: NULL_INDEX,
        subtree_hash: 0,
        span_start: ts_node.start_byte() as u32,
        span_end: ts_node.end_byte() as u32,
    });

    let mut prev_child = NULL_INDEX;
    let child_count = ts_node.named_child_count();

    for i in 0..child_count {
        if let Some(child) = ts_node.named_child(i) {
            let child_idx = build_node(ast, &child, node_idx, source);
            if prev_child == NULL_INDEX {
                ast.nodes[node_idx as usize].first_child = child_idx;
            } else {
                ast.nodes[prev_child as usize].next_sibling = child_idx;
            }
            prev_child = child_idx;
        }
    }

    node_idx
}

fn compute_hashes(ast: &mut AstFile) {
    for i in (0..ast.nodes.len()).rev() {
        let mut child_hashes = Vec::new();
        let mut child_idx = ast.nodes[i].first_child_idx();
        while let Some(idx) = child_idx {
            child_hashes.push(ast.nodes[idx as usize].subtree_hash);
            child_idx = ast.nodes[idx as usize].next_sibling_idx();
        }
        let node = &ast.nodes[i];
        let identity_bytes = node.identity_idx()
            .and_then(|id| ast.strings.get(id))
            .map(|s| s.as_bytes())
            .unwrap_or(b"");
        ast.nodes[i].subtree_hash =
            format::compute_subtree_hash(node.kind, identity_bytes, &child_hashes);
    }
}
