//! Declaration-level summary of one change (`nimt vcs log`, `nimt vcs show`).
//!
//! Computed on read from the change's stored `EditsObject`: every edit is
//! attributed to its nearest named anchor (function, class, struct, ...), so
//! a change reads as "+fn getUser ~fn parse -const OLD" instead of a list of
//! statement edits.

use crate::error::{Error, Result};
use crate::hash::Hash;
use crate::history::{parse_cst, FileAnchors};
use crate::identity::{attach, IdentityMap};
use crate::repo::{FileStatus, Repo};
use nimt_diff::anchor::{Edit, NodeId};
use std::collections::{BTreeSet, HashMap};

/// How a declaration changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclChange {
    Added,
    Deleted,
    /// Body or signature changed.
    Modified,
    /// Only whitespace/comments changed.
    Format,
    Renamed { old: String },
    /// Moved to another place (or file) without other changes.
    Moved,
}

/// One changed declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclSummary {
    /// Short kind (`fn`, `class`, `struct`, ...).
    pub kind: String,
    /// Name after the change (before it, for a deleted declaration).
    pub name: String,
    pub change: DeclChange,
}

/// One changed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSummary {
    pub path: String,
    pub status: FileStatus,
    /// Changed declarations, in document order (deleted ones last).
    pub decls: Vec<DeclSummary>,
    /// Edits outside any named declaration (top-level statements).
    pub other_edits: usize,
}

/// Summary of one change against its first parent (a root change lists its
/// files as added, without declarations).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeSummary {
    /// Changed files, sorted by path.
    pub files: Vec<FileSummary>,
}

impl ChangeSummary {
    pub fn decls(&self) -> impl Iterator<Item = &DeclSummary> {
        self.files.iter().flat_map(|f| f.decls.iter())
    }
}

impl Repo {
    /// Declaration-level summary of `change` against its first parent.
    pub fn summary(&self, change: &Hash) -> Result<ChangeSummary> {
        let c = self.change(change)?;
        let new_files = self.file_hashes(change)?;
        let Some(&parent) = c.parents.first() else {
            let files = new_files
                .into_keys()
                .map(|path| FileSummary { path, status: FileStatus::Added, decls: Vec::new(), other_edits: 0 })
                .collect();
            return Ok(ChangeSummary { files });
        };
        let old_files = self.file_hashes(&parent)?;
        let paths: BTreeSet<&String> = old_files.keys().chain(new_files.keys()).collect();
        let mut files: Vec<FileSummary> = paths
            .into_iter()
            .filter_map(|p| {
                let status = match (old_files.get(p), new_files.get(p)) {
                    (None, Some(_)) => FileStatus::Added,
                    (Some(_), None) => FileStatus::Deleted,
                    (Some(a), Some(b)) if a != b => FileStatus::Modified,
                    _ => return None,
                };
                Some(FileSummary { path: p.clone(), status, decls: Vec::new(), other_edits: 0 })
            })
            .collect();

        let edits = self.edits(change)?;
        if edits.files.is_empty() {
            return Ok(ChangeSummary { files });
        }
        let new_ids = self.identities(change)?;
        let mut old_ids: Option<IdentityMap> = None;
        // Old-side anchors of every file an edit may refer to (deletes, and
        // moves from another file), loaded on demand.
        let mut old_anchors: HashMap<String, Option<FileAnchors>> = HashMap::new();

        for fe in &edits.files {
            let new_fa = if new_files.contains_key(&fe.path) {
                self.summary_anchors(change, &new_ids, &fe.path)?
            } else {
                None
            };
            let needs_old = fe.edits.iter().any(|e| matches!(e, Edit::Delete { .. }));
            if needs_old && !old_anchors.contains_key(&fe.path) {
                let ids = match &mut old_ids {
                    Some(m) => m,
                    None => old_ids.insert(self.identities(&parent)?),
                };
                let fa = match old_files.contains_key(&fe.path) {
                    true => self.summary_anchors(&parent, ids, &fe.path)?,
                    false => None,
                };
                old_anchors.insert(fe.path.clone(), fa);
            }
            let old_fa = old_anchors.get(&fe.path).and_then(Option::as_ref);
            let (decls, other) = summarize_file(&fe.edits, new_fa.as_ref(), old_fa);
            match files.iter_mut().find(|f| f.path == fe.path) {
                Some(f) => {
                    f.decls = decls;
                    f.other_edits = other;
                }
                // Edits on a file whose bytes did not change (identity-only).
                None if !decls.is_empty() => files.push(FileSummary {
                    path: fe.path.clone(),
                    status: FileStatus::Modified,
                    decls,
                    other_edits: other,
                }),
                None => {}
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(ChangeSummary { files })
    }

    /// Anchors of `path` at `rev` given its identity map; `None` when the
    /// file is not structural there or its ids no longer line up.
    fn summary_anchors(&self, rev: &Hash, map: &IdentityMap, path: &str) -> Result<Option<FileAnchors>> {
        let Some(bytes) = self.read_view(Some(*rev), path)? else { return Ok(None) };
        let (ast, tree) = match parse_cst(path, &bytes) {
            Ok(x) => x,
            Err(Error::NotStructural(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        let Some(entries) = map.get(path) else { return Ok(None) };
        let Some(ids) = attach(&tree, entries) else { return Ok(None) };
        Ok(Some(FileAnchors::new(&ast, tree, ids)))
    }
}

/// Which side an anchor was found on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    New,
    Old,
}

/// Declarations touched by one file's edits, plus the count of edits outside
/// any declaration.
fn summarize_file(edits: &[Edit], new_fa: Option<&FileAnchors>, old_fa: Option<&FileAnchors>) -> (Vec<DeclSummary>, usize) {
    let index = |fa: Option<&FileAnchors>| -> HashMap<NodeId, usize> {
        fa.map(|fa| fa.anchors.iter().enumerate().map(|(i, a)| (a.id, i)).collect()).unwrap_or_default()
    };
    let new_idx = index(new_fa);
    let old_idx = index(old_fa);
    let on_side = |side: Side, id: NodeId| -> Option<(Side, &FileAnchors, usize)> {
        match side {
            Side::New => new_fa.zip(new_idx.get(&id)).map(|(fa, &i)| (Side::New, fa, i)),
            Side::Old => old_fa.zip(old_idx.get(&id)).map(|(fa, &i)| (Side::Old, fa, i)),
        }
    };

    struct Acc {
        id: NodeId,
        side: Side,
        order: usize,
        kind: String,
        name: String,
        added: bool,
        deleted: bool,
        renamed: Option<String>,
        moved: bool,
        content: bool,
        format: bool,
        /// Enclosing declarations.
        ancestors: Vec<NodeId>,
    }
    let mut decls: Vec<Acc> = Vec::new();
    let mut other = 0;
    for e in edits {
        let Some((side, fa, i)) = on_side(Side::New, e.id()).or_else(|| on_side(Side::Old, e.id())) else {
            other += 1;
            continue;
        };
        let Some(d) = decl_of(fa, i) else {
            other += 1;
            continue;
        };
        // The edit is on the declaration itself (or the one a wrapper names).
        let on_decl = i == d || fa.anchors[i].parent == Some(d) && is_name_child(fa, d, i);
        let decl_id = fa.anchors[d].id;
        let slot = match decls.iter().position(|a| a.id == decl_id) {
            Some(s) => s,
            None => {
                // A declaration that still exists is described by its new side.
                let (side, fa, d) = match side {
                    Side::Old => on_side(Side::New, decl_id).unwrap_or((side, fa, d)),
                    Side::New => (side, fa, d),
                };
                let (kind, name) = display(fa, d);
                decls.push(Acc {
                    id: decl_id,
                    side,
                    order: d,
                    kind,
                    name,
                    added: false,
                    deleted: false,
                    renamed: None,
                    moved: false,
                    content: false,
                    format: false,
                    ancestors: enclosing_decls(fa, d).into_iter().map(|a| fa.anchors[a].id).collect(),
                });
                decls.len() - 1
            }
        };
        let acc = &mut decls[slot];
        match e {
            Edit::Insert { .. } if on_decl => acc.added = true,
            Edit::Delete { .. } if on_decl => acc.deleted = true,
            Edit::Rename { old, .. } if on_decl => acc.renamed = Some(old.clone()),
            Edit::Move { .. } if on_decl => acc.moved = true,
            Edit::Update { trivia_only: true, .. } => acc.format = true,
            _ => acc.content = true,
        }
    }

    // A declaration inside an added or deleted one is part of it.
    let whole: Vec<NodeId> = decls.iter().filter(|a| a.added || a.deleted).map(|a| a.id).collect();
    decls.retain(|a| !a.ancestors.iter().any(|p| whole.contains(p)));
    // Document order, deleted declarations (old side) last.
    decls.sort_by_key(|a| (a.side == Side::Old, a.order));

    let out = decls
        .into_iter()
        .map(|a| {
            let change = if a.added {
                DeclChange::Added
            } else if a.deleted {
                DeclChange::Deleted
            } else if let Some(old) = a.renamed {
                DeclChange::Renamed { old }
            } else if a.content {
                DeclChange::Modified
            } else if a.moved {
                DeclChange::Moved
            } else if a.format {
                DeclChange::Format
            } else {
                DeclChange::Modified
            };
            DeclSummary { kind: a.kind, name: a.name, change }
        })
        .collect();
    (out, other)
}

/// Nearest named anchor at or above `i`, widened to a wrapper that borrows
/// its name (`export function f` → the export statement).
fn decl_of(fa: &FileAnchors, i: usize) -> Option<usize> {
    let mut cur = Some(i);
    while let Some(c) = cur {
        if fa.anchors[c].name.is_some() {
            let mut d = c;
            while let Some(p) = fa.anchors[d].parent {
                if fa.anchors[p].borrowed_name && fa.anchors[p].name == fa.anchors[d].name {
                    d = p;
                } else {
                    break;
                }
            }
            return Some(d);
        }
        cur = fa.anchors[c].parent;
    }
    None
}

/// Whether `child` is the declaration a name-borrowing wrapper `d` names.
fn is_name_child(fa: &FileAnchors, d: usize, child: usize) -> bool {
    fa.anchors[d].borrowed_name && fa.anchors[child].name.is_some() && fa.anchors[child].name == fa.anchors[d].name
}

/// Declarations enclosing declaration `d`, innermost first.
fn enclosing_decls(fa: &FileAnchors, d: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut cur = fa.anchors[d].parent;
    while let Some(p) = cur {
        match decl_of(fa, p) {
            Some(e) => {
                out.push(e);
                cur = fa.anchors[e].parent;
            }
            None => break,
        }
    }
    out
}

/// Short kind and name of declaration `d`; a name-borrowing wrapper shows the
/// kind of the declaration it wraps.
fn display(fa: &FileAnchors, d: usize) -> (String, String) {
    let name = fa.anchors[d].name.clone().unwrap_or_default();
    let mut k = d;
    while fa.anchors[k].borrowed_name {
        match (k + 1..fa.anchors.len()).find(|&c| fa.anchors[c].parent == Some(k) && fa.anchors[c].name == fa.anchors[k].name) {
            Some(c) => k = c,
            None => break,
        }
    }
    (short_kind(&fa.anchors[k].kind), name)
}

/// Compact form of a grammar kind (`function_declaration` → `fn`).
pub fn short_kind(kind: &str) -> String {
    let s = match kind {
        "function_declaration" | "generator_function_declaration" | "function_item" | "function_signature_item"
        | "function_signature" => "fn",
        "method_definition" | "method_signature" | "abstract_method_signature" => "method",
        "class_declaration" | "abstract_class_declaration" | "class" => "class",
        "interface_declaration" => "interface",
        "type_alias_declaration" | "type_item" => "type",
        "enum_declaration" | "enum_item" => "enum",
        "struct_item" => "struct",
        "trait_item" => "trait",
        "impl_item" => "impl",
        "mod_item" | "module" | "internal_module" => "mod",
        "const_item" => "const",
        "static_item" => "static",
        "macro_definition" => "macro",
        "lexical_declaration" | "variable_declaration" | "variable_declarator" => "var",
        "public_field_definition" | "field_definition" | "field_declaration" | "property_signature" => "field",
        "enum_variant" => "variant",
        other => {
            let trimmed = ["_declaration", "_definition", "_item", "_statement", "_signature"]
                .iter()
                .find_map(|suf| other.strip_suffix(suf))
                .unwrap_or(other);
            return trimmed.to_string();
        }
    };
    s.to_string()
}
