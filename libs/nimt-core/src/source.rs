use crate::format::{AstFile, NULL_INDEX};

/// Rebuild the exact source text from the token table.
/// Returns `None` when the file is not lossless or a string id is invalid.
pub fn render_source(ast: &AstFile) -> Option<String> {
    if !ast.lossless {
        return None;
    }
    let mut out = String::new();
    for t in &ast.tokens {
        out.push_str(ast.strings.get(t.leading)?);
        out.push_str(ast.strings.get(t.text)?);
    }
    if ast.trailing != NULL_INDEX {
        out.push_str(ast.strings.get(ast.trailing)?);
    }
    Some(out)
}
