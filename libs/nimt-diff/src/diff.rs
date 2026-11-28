use std::collections::HashMap;

use nimt_core::format::{AstFile, FLAG_EXTRA};
use xxhash_rust::xxh3::Xxh3;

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

    let (oh, nh) = (legacy_hashes(old), legacy_hashes(new));
    diff_nodes(old, &oh, 0, new, &nh, 0, &mut edits);
    DiffResult { edits }
}

/// Per-node hash for this named-node diff: `shape_hash` plus every child's
/// hash *including* comments, so comment edits still show up here (and in
/// the editor gutter) even though `shape_hash` ignores them.
fn legacy_hashes(ast: &AstFile) -> Vec<u64> {
    let mut out = vec![0; ast.nodes.len()];
    if ast.nodes.is_empty() {
        return out;
    }
    // Preorder via an explicit stack, then fold in reverse (children first).
    let mut pre = Vec::with_capacity(ast.nodes.len());
    let mut stack = vec![0u32];
    while let Some(i) = stack.pop() {
        pre.push(i);
        stack.extend(ast.children(i));
    }
    for &idx in pre.iter().rev() {
        let node = &ast.nodes[idx as usize];
        let mut h = Xxh3::new();
        h.update(&node.shape_hash.to_le_bytes());
        if node.flags & FLAG_EXTRA != 0 {
            h.update(ast.identity_str(node).unwrap_or("").as_bytes());
        }
        for c in ast.children(idx) {
            h.update(&out[c as usize].to_le_bytes());
        }
        out[idx as usize] = h.digest();
    }
    out
}

fn diff_nodes(
    old: &AstFile,
    oh: &[u64],
    old_idx: u32,
    new: &AstFile,
    nh: &[u64],
    new_idx: u32,
    edits: &mut Vec<Edit>,
) {
    if old.node(old_idx).is_none() || new.node(new_idx).is_none() {
        return;
    }

    if oh[old_idx as usize] == nh[new_idx as usize] {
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

            if oh[old_child as usize] != nh[new_child as usize] {
                edits.push(Edit::Update {
                    node: node_ref(new, new_child),
                    old: old_ref,
                });
            }

            diff_nodes(old, oh, old_child, new, nh, new_child, edits);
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
