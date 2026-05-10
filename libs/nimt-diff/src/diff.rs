use std::collections::HashMap;

use nimt_core::format::AstFile;

#[derive(Debug, Clone, PartialEq)]
pub struct NodeRef {
    pub kind: String,
    pub identity: Option<String>,
    pub span_start: u32,
    pub span_end: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    Insert { parent: NodeRef, node: NodeRef },
    Delete { node: NodeRef },
    Update { node: NodeRef, old: NodeRef },
}

#[derive(Debug, Clone)]
pub struct DiffResult {
    pub edits: Vec<Edit>,
}

impl std::fmt::Display for Edit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Edit::Insert { parent, node } => {
                write!(
                    f,
                    "  + {} {}",
                    node.kind,
                    node.identity.as_deref().unwrap_or("")
                )?;
                if let Some(name) = &parent.identity {
                    write!(f, " (in {name})")?;
                }
                write!(f, " [{}..{}]", node.span_start, node.span_end)
            }
            Edit::Delete { node } => {
                write!(
                    f,
                    "  - {} {} [{}..{}]",
                    node.kind,
                    node.identity.as_deref().unwrap_or(""),
                    node.span_start,
                    node.span_end
                )
            }
            Edit::Update { node, .. } => {
                write!(
                    f,
                    "  ~ {} {} [{}..{}]",
                    node.kind,
                    node.identity.as_deref().unwrap_or(""),
                    node.span_start,
                    node.span_end
                )
            }
        }
    }
}

pub fn diff(old: &AstFile, new: &AstFile) -> DiffResult {
    let mut edits = Vec::new();

    if old.nodes.is_empty() && new.nodes.is_empty() {
        return DiffResult { edits };
    }

    if old.nodes.is_empty() {
        edits.push(Edit::Insert {
            parent: NodeRef {
                kind: "root".into(),
                identity: None,
                span_start: 0,
                span_end: 0,
            },
            node: node_ref(new, 0),
        });
        return DiffResult { edits };
    }

    if new.nodes.is_empty() {
        edits.push(Edit::Delete {
            node: node_ref(old, 0),
        });
        return DiffResult { edits };
    }

    diff_nodes(old, 0, new, 0, &mut edits);
    DiffResult { edits }
}

fn diff_nodes(old: &AstFile, old_idx: u32, new: &AstFile, new_idx: u32, edits: &mut Vec<Edit>) {
    let (Some(old_node), Some(new_node)) = (old.node(old_idx), new.node(new_idx)) else {
        return;
    };

    if old_node.subtree_hash == new_node.subtree_hash {
        return;
    }

    let old_children: Vec<u32> = old.children(old_idx).collect();
    let new_children: Vec<u32> = new.children(new_idx).collect();

    // Build HashMap of new children keyed by (kind, identity) for O(1) lookup
    let mut new_lookup: HashMap<(String, Option<String>), Vec<usize>> = HashMap::new();
    for (j, &new_child) in new_children.iter().enumerate() {
        let r = node_ref(new, new_child);
        new_lookup
            .entry((r.kind, r.identity))
            .or_default()
            .push(j);
    }

    let mut matched_new = vec![false; new_children.len()];

    for &old_child in &old_children {
        let old_ref = node_ref(old, old_child);
        let key = (old_ref.kind.clone(), old_ref.identity.clone());

        let matched = new_lookup
            .get(&key)
            .and_then(|candidates| candidates.iter().find(|&&j| !matched_new[j]).copied());

        if let Some(j) = matched {
            matched_new[j] = true;
            let new_child = new_children[j];

            let old_child_node = old.node(old_child).unwrap();
            let new_child_node = new.node(new_child).unwrap();
            if old_child_node.subtree_hash != new_child_node.subtree_hash {
                edits.push(Edit::Update {
                    node: node_ref(new, new_child),
                    old: old_ref,
                });
            }

            diff_nodes(old, old_child, new, new_child, edits);
        } else {
            edits.push(Edit::Delete { node: old_ref });
        }
    }

    let parent_ref = node_ref(new, new_idx);
    for (j, &new_child) in new_children.iter().enumerate() {
        if !matched_new[j] {
            edits.push(Edit::Insert {
                parent: parent_ref.clone(),
                node: node_ref(new, new_child),
            });
        }
    }
}

fn node_ref(ast: &AstFile, idx: u32) -> NodeRef {
    let Some(node) = ast.node(idx) else {
        return NodeRef {
            kind: "unknown".into(),
            identity: None,
            span_start: 0,
            span_end: 0,
        };
    };
    NodeRef {
        kind: ast.kind_str(node).unwrap_or("unknown").to_string(),
        identity: ast.identity_str(node).map(|s| s.to_string()),
        span_start: node.span_start,
        span_end: node.span_end,
    }
}
