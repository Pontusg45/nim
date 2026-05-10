use crate::format::AstFile;

pub struct SearchQuery {
    pub kind: Option<String>,
    pub identity: Option<String>,
    pub max_depth: Option<usize>,
    pub max_results: Option<usize>,
}

pub struct SearchMatch {
    pub kind: String,
    pub identity: Option<String>,
    pub span_start: u32,
    pub span_end: u32,
    pub depth: usize,
}

pub fn search(ast: &AstFile, query: &SearchQuery) -> Vec<SearchMatch> {
    let mut matches = Vec::new();
    let max_results = query.max_results.unwrap_or(usize::MAX);

    if ast.nodes.is_empty() {
        return matches;
    }

    // Walk depth-first using a stack of (node_index, depth)
    let mut stack: Vec<(u32, usize)> = vec![(0, 0)];

    while let Some((idx, depth)) = stack.pop() {
        if matches.len() >= max_results {
            break;
        }

        if let Some(max_d) = query.max_depth {
            if depth > max_d {
                continue;
            }
        }

        let Some(node) = ast.node(idx) else { continue };

        let kind_str = ast.kind_str(node).unwrap_or("").to_string();
        let identity_str = ast.identity_str(node).map(|s| s.to_string());

        let kind_matches = match &query.kind {
            Some(k) => kind_str == *k,
            None => true,
        };

        let identity_matches = match &query.identity {
            Some(q) => identity_str
                .as_ref()
                .map_or(false, |id| id.contains(q.as_str())),
            None => true,
        };

        if kind_matches && identity_matches {
            matches.push(SearchMatch {
                kind: kind_str,
                identity: identity_str,
                span_start: node.span_start,
                span_end: node.span_end,
                depth,
            });
        }

        // Push children in reverse order so we visit them left-to-right
        let children: Vec<u32> = ast.children(idx).collect();
        for &child_idx in children.iter().rev() {
            stack.push((child_idx, depth + 1));
        }
    }

    matches
}
