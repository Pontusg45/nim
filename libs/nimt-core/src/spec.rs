//! Per-language anchor rules (spec §5).

use std::path::Path;

use crate::Language;

/// Static description of a language: grammar, file extensions and which
/// node kinds are anchors.
pub struct LanguageSpec {
    pub id: u16,
    pub name: &'static str,
    pub ts_language: fn() -> tree_sitter::Language,
    pub extensions: &'static [&'static str],
    /// Declaration kinds: always anchors, wherever they appear.
    pub decl_anchor_kinds: &'static [&'static str],
    /// Every non-extra named child of these kinds is a statement anchor.
    pub stmt_container_kinds: &'static [&'static str],
    /// Default field holding a node's name.
    pub name_field: &'static str,
    /// `(kind, field)` pairs whose name lives in another field.
    pub name_field_overrides: &'static [(&'static str, &'static str)],
    /// Nameless wrappers that take the name of their first named child
    /// (`export function f`, `const x = …`).
    pub name_via_child_kinds: &'static [&'static str],
    /// Extras that attach to the following declaration when directly above it.
    pub doc_comment_kinds: &'static [&'static str],
    /// Code nodes that attach the same way (Rust `#[...]` attributes); they
    /// stop being anchors of their own.
    pub attached_prefix_kinds: &'static [&'static str],
}

impl LanguageSpec {
    pub fn is_decl(&self, kind: &str) -> bool {
        self.decl_anchor_kinds.contains(&kind)
    }
    pub fn is_container(&self, kind: &str) -> bool {
        self.stmt_container_kinds.contains(&kind)
    }
    pub fn names_via_child(&self, kind: &str) -> bool {
        self.name_via_child_kinds.contains(&kind)
    }
    pub fn name_field_for(&self, kind: &str) -> &'static str {
        self.name_field_overrides
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, f)| *f)
            .unwrap_or(self.name_field)
    }
}

const TS_DECLS: &[&str] = &[
    "function_declaration",
    "generator_function_declaration",
    "function_signature",
    "class_declaration",
    "abstract_class_declaration",
    "method_definition",
    "method_signature",
    "abstract_method_signature",
    "public_field_definition",
    "property_signature",
    "interface_declaration",
    "type_alias_declaration",
    "enum_declaration",
    "module",
    "internal_module",
    "import_statement",
    "export_statement",
    "lexical_declaration",
    "variable_declaration",
    "pair",
];

const TS_CONTAINERS: &[&str] = &[
    "program",
    "statement_block",
    "class_body",
    "interface_body",
    "switch_case",
    "switch_default",
];

const TS_NAME_OVERRIDES: &[(&str, &str)] = &[("pair", "key")];
const TS_NAME_VIA_CHILD: &[&str] = &["export_statement", "lexical_declaration", "variable_declaration"];

fn ts_language() -> tree_sitter::Language {
    tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
}

fn tsx_language() -> tree_sitter::Language {
    tree_sitter_typescript::LANGUAGE_TSX.into()
}

pub static TYPESCRIPT: LanguageSpec = LanguageSpec {
    id: 1,
    name: "ts",
    ts_language,
    extensions: &["ts", "mts", "cts"],
    decl_anchor_kinds: TS_DECLS,
    stmt_container_kinds: TS_CONTAINERS,
    name_field: "name",
    name_field_overrides: TS_NAME_OVERRIDES,
    name_via_child_kinds: TS_NAME_VIA_CHILD,
    doc_comment_kinds: &["comment"],
    attached_prefix_kinds: &[],
};

pub static TSX: LanguageSpec = LanguageSpec {
    id: 2,
    name: "tsx",
    ts_language: tsx_language,
    extensions: &["tsx"],
    decl_anchor_kinds: TS_DECLS,
    stmt_container_kinds: TS_CONTAINERS,
    name_field: "name",
    name_field_overrides: TS_NAME_OVERRIDES,
    name_via_child_kinds: TS_NAME_VIA_CHILD,
    doc_comment_kinds: &["comment"],
    attached_prefix_kinds: &[],
};

const JS_DECLS: &[&str] = &[
    "function_declaration",
    "generator_function_declaration",
    "class_declaration",
    "method_definition",
    "field_definition",
    "lexical_declaration",
    "variable_declaration",
    "import_statement",
    "export_statement",
    "pair",
];

const JS_CONTAINERS: &[&str] = &["program", "statement_block", "class_body", "switch_case", "switch_default"];

fn js_language() -> tree_sitter::Language {
    tree_sitter_javascript::LANGUAGE.into()
}

pub static JAVASCRIPT: LanguageSpec = LanguageSpec {
    id: 4,
    name: "js",
    ts_language: js_language,
    extensions: &["js", "jsx", "mjs", "cjs"],
    decl_anchor_kinds: JS_DECLS,
    stmt_container_kinds: JS_CONTAINERS,
    name_field: "name",
    name_field_overrides: TS_NAME_OVERRIDES,
    name_via_child_kinds: TS_NAME_VIA_CHILD,
    doc_comment_kinds: &["comment"],
    attached_prefix_kinds: &[],
};

const RUST_DECLS: &[&str] = &[
    "function_item",
    "function_signature_item",
    "impl_item",
    "struct_item",
    "enum_item",
    "union_item",
    "trait_item",
    "mod_item",
    "use_declaration",
    "extern_crate_declaration",
    "const_item",
    "static_item",
    "type_item",
    "associated_type",
    "macro_definition",
    "field_declaration",
    "enum_variant",
];

const RUST_CONTAINERS: &[&str] = &["source_file", "block", "declaration_list"];

/// `impl Foo` / `impl Trait for Foo` are named by their type.
const RUST_NAME_OVERRIDES: &[(&str, &str)] = &[("impl_item", "type"), ("use_declaration", "argument")];

fn rust_language() -> tree_sitter::Language {
    tree_sitter_rust::LANGUAGE.into()
}

pub static RUST: LanguageSpec = LanguageSpec {
    id: 3,
    name: "rs",
    ts_language: rust_language,
    extensions: &["rs"],
    decl_anchor_kinds: RUST_DECLS,
    stmt_container_kinds: RUST_CONTAINERS,
    name_field: "name",
    name_field_overrides: RUST_NAME_OVERRIDES,
    name_via_child_kinds: &[],
    doc_comment_kinds: &["line_comment", "block_comment"],
    attached_prefix_kinds: &["attribute_item"],
};

/// All registered languages.
pub static REGISTRY: &[&LanguageSpec] = &[&TYPESCRIPT, &TSX, &RUST, &JAVASCRIPT];

/// The grammar's numeric id for a node kind (stable for a grammar version),
/// or `None` when the grammar does not know it.
pub fn kind_id(lang: &tree_sitter::Language, kind: &str, named: bool) -> Option<u16> {
    let id = lang.id_for_node_kind(kind, named);
    (id != 0 || kind == "end").then_some(id)
}

pub fn by_id(id: u16) -> Option<&'static LanguageSpec> {
    REGISTRY.iter().copied().find(|s| s.id == id)
}

pub fn detect(path: &Path) -> Option<&'static LanguageSpec> {
    let ext = path.extension()?.to_str()?;
    REGISTRY.iter().copied().find(|s| s.extensions.contains(&ext))
}

impl Language {
    pub fn spec(self) -> &'static LanguageSpec {
        match self {
            Language::TypeScript => &TYPESCRIPT,
            Language::Tsx => &TSX,
            Language::Rust => &RUST,
            Language::JavaScript => &JAVASCRIPT,
        }
    }
}
