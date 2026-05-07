#[macro_use]
extern crate napi_derive;

use napi::bindgen_prelude::*;
use nimt_core::format::{self, AstFile, NULL_INDEX};

#[napi(object)]
pub struct NapiAstNode {
    pub index: u32,
    pub kind: String,
    pub identity: Option<String>,
    pub parent_index: Option<u32>,
    pub child_indices: Vec<u32>,
    pub span_start: u32,
    pub span_end: u32,
    pub subtree_hash: String,
}

#[napi(object)]
pub struct NapiAstResult {
    pub nodes: Vec<NapiAstNode>,
    pub source_hash: String,
    pub language: String,
}

#[napi(object)]
pub struct NapiNodeRef {
    pub kind: String,
    pub identity: Option<String>,
}

#[napi(object)]
pub struct NapiEdit {
    pub edit_type: String,
    pub node: NapiNodeRef,
    pub parent: Option<NapiNodeRef>,
    pub old_node: Option<NapiNodeRef>,
}

#[napi(object)]
pub struct NapiDiffSummary {
    pub inserts: u32,
    pub deletes: u32,
    pub updates: u32,
}

#[napi(object)]
pub struct NapiDiffResult {
    pub edits: Vec<NapiEdit>,
    pub summary: NapiDiffSummary,
}

fn lang_from_str(language: &str) -> Result<u16> {
    match language {
        "ts" => Ok(format::LANG_TYPESCRIPT),
        "tsx" => Ok(format::LANG_TSX),
        _ => Err(Error::new(
            Status::InvalidArg,
            format!("unsupported language: {language}"),
        )),
    }
}

fn to_napi_error(e: nimt_core::Error) -> Error {
    let code = match &e {
        nimt_core::Error::Parse(_) => "PARSE_ERROR",
        nimt_core::Error::InvalidFormat(_) => "INVALID_FORMAT",
        nimt_core::Error::UnsupportedLanguage(_) => "UNSUPPORTED_LANGUAGE",
        nimt_core::Error::Validation(_) => "VALIDATION_ERROR",
        nimt_core::Error::Io(_) => "IO_ERROR",
    };
    Error::new(Status::GenericFailure, format!("[{code}] {e}"))
}

fn ast_to_napi(ast: &AstFile, lang_str: &str) -> NapiAstResult {
    let nodes = ast
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            let child_indices: Vec<u32> = ast.children(i as u32).collect();
            NapiAstNode {
                index: i as u32,
                kind: ast.kind_str(node).unwrap_or("unknown").to_string(),
                identity: ast.identity_str(node).map(|s| s.to_string()),
                parent_index: if node.parent == NULL_INDEX {
                    None
                } else {
                    Some(node.parent)
                },
                child_indices,
                span_start: node.span_start,
                span_end: node.span_end,
                subtree_hash: format!("{:016x}", node.subtree_hash),
            }
        })
        .collect();

    NapiAstResult {
        nodes,
        source_hash: hex::encode(ast.source_hash),
        language: lang_str.to_string(),
    }
}

fn edit_to_napi(edit: &nimt_diff::Edit) -> NapiEdit {
    match edit {
        nimt_diff::Edit::Insert { parent, node } => NapiEdit {
            edit_type: "insert".to_string(),
            node: NapiNodeRef {
                kind: node.kind.clone(),
                identity: node.identity.clone(),
            },
            parent: Some(NapiNodeRef {
                kind: parent.kind.clone(),
                identity: parent.identity.clone(),
            }),
            old_node: None,
        },
        nimt_diff::Edit::Delete { node } => NapiEdit {
            edit_type: "delete".to_string(),
            node: NapiNodeRef {
                kind: node.kind.clone(),
                identity: node.identity.clone(),
            },
            parent: None,
            old_node: None,
        },
        nimt_diff::Edit::Update { node, old } => NapiEdit {
            edit_type: "update".to_string(),
            node: NapiNodeRef {
                kind: node.kind.clone(),
                identity: node.identity.clone(),
            },
            parent: None,
            old_node: Some(NapiNodeRef {
                kind: old.kind.clone(),
                identity: old.identity.clone(),
            }),
        },
    }
}

#[napi]
pub fn parse(source: String, language: String) -> Result<NapiAstResult> {
    let lang = lang_from_str(&language)?;
    let ast = nimt_core::parser::parse(&source, lang).map_err(to_napi_error)?;
    Ok(ast_to_napi(&ast, &language))
}

#[napi]
pub fn diff(old_source: String, new_source: String, language: String) -> Result<NapiDiffResult> {
    let lang = lang_from_str(&language)?;
    let old_ast = nimt_core::parser::parse(&old_source, lang).map_err(to_napi_error)?;
    let new_ast = nimt_core::parser::parse(&new_source, lang).map_err(to_napi_error)?;
    let result = nimt_diff::diff(&old_ast, &new_ast);

    let mut inserts = 0u32;
    let mut deletes = 0u32;
    let mut updates = 0u32;
    for edit in &result.edits {
        match edit {
            nimt_diff::Edit::Insert { .. } => inserts += 1,
            nimt_diff::Edit::Delete { .. } => deletes += 1,
            nimt_diff::Edit::Update { .. } => updates += 1,
        }
    }

    Ok(NapiDiffResult {
        edits: result.edits.iter().map(edit_to_napi).collect(),
        summary: NapiDiffSummary {
            inserts,
            deletes,
            updates,
        },
    })
}

#[napi]
pub fn render_tree(source: String, language: String) -> Result<String> {
    let lang = lang_from_str(&language)?;
    let ast = nimt_core::parser::parse(&source, lang).map_err(to_napi_error)?;
    let config = nimt_pretty::config::RenderConfig::default();
    Ok(nimt_pretty::render_tree(&ast, &config))
}
