use nimt_core::format::AstFile;

use crate::config::RenderConfig;

pub fn render_tree(ast: &AstFile, _config: &RenderConfig) -> String {
    if ast.nodes.is_empty() {
        return String::new();
    }
    let mut output = String::new();
    render_node(ast, 0, 0, &mut output);
    output
}

fn render_node(ast: &AstFile, idx: u32, depth: usize, output: &mut String) {
    let Some(node) = ast.node(idx) else {
        return;
    };
    let kind = ast.kind_str(node).unwrap_or("unknown");
    let indent = "  ".repeat(depth);

    match ast.identity_str(node) {
        Some(name) => output.push_str(&format!("{indent}{kind}: {name}\n")),
        None => output.push_str(&format!("{indent}{kind}\n")),
    }

    for child_idx in ast.children(idx) {
        render_node(ast, child_idx, depth + 1, output);
    }
}
