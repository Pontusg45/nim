//! Scope resolution for rename (spec §7.3): tree-sitter locals queries
//! (`@local.scope`, `@local.definition`, `@local.pattern`) build scopes and
//! definitions; every identifier is resolved to the definition of the
//! innermost enclosing scope that declares its name. The grammars' own
//! `LOCALS_QUERY` is too thin (TS: parameters only; Rust: none), so the
//! queries here are the editor's own.

use nimt_core::Language;
use std::ops::Range;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, Parser, Query, QueryCursor};

const TS_LOCALS: &str = r#"
[(statement_block) (function_declaration) (generator_function_declaration)
 (function_expression) (generator_function) (arrow_function) (method_definition)
 (for_statement) (for_in_statement) (catch_clause)] @local.scope
(function_declaration name: (identifier) @local.definition)
(generator_function_declaration name: (identifier) @local.definition)
(function_expression name: (identifier) @local.definition)
(class_declaration name: (type_identifier) @local.definition)
(interface_declaration name: (type_identifier) @local.definition)
(type_alias_declaration name: (type_identifier) @local.definition)
(enum_declaration name: (identifier) @local.definition)
(variable_declarator name: (_) @local.pattern)
(required_parameter pattern: (_) @local.pattern)
(optional_parameter pattern: (_) @local.pattern)
(arrow_function parameter: (identifier) @local.definition)
(catch_clause parameter: (_) @local.pattern)
(for_in_statement left: (_) @local.pattern)
"#;

const JS_LOCALS: &str = r#"
[(statement_block) (function_declaration) (generator_function_declaration)
 (function_expression) (generator_function) (arrow_function) (method_definition)
 (for_statement) (for_in_statement) (catch_clause)] @local.scope
(function_declaration name: (identifier) @local.definition)
(generator_function_declaration name: (identifier) @local.definition)
(function_expression name: (identifier) @local.definition)
(class_declaration name: (identifier) @local.definition)
(variable_declarator name: (_) @local.pattern)
(formal_parameters (_) @local.pattern)
(arrow_function parameter: (identifier) @local.definition)
(catch_clause parameter: (_) @local.pattern)
(for_in_statement left: (_) @local.pattern)
"#;

const RUST_LOCALS: &str = r#"
[(block) (function_item) (closure_expression) (match_arm) (if_expression)
 (while_expression) (for_expression)] @local.scope
(function_item name: (identifier) @local.definition)
(const_item name: (identifier) @local.definition)
(static_item name: (identifier) @local.definition)
(struct_item name: (type_identifier) @local.definition)
(enum_item name: (type_identifier) @local.definition)
(trait_item name: (type_identifier) @local.definition)
(type_item name: (type_identifier) @local.definition)
(parameter pattern: (_) @local.pattern)
(closure_parameters (identifier) @local.definition)
(let_declaration pattern: (_) @local.pattern)
(let_condition pattern: (_) @local.pattern)
(for_expression pattern: (_) @local.pattern)
(match_arm pattern: (_) @local.pattern)
"#;

struct Scope {
    range: Range<usize>,
    /// The scope node's own `name` child: declared in the parent scope.
    name: Option<Range<usize>>,
}

struct Def {
    name: String,
    range: Range<usize>,
    scope: usize,
    /// References before this offset do not see the definition (`let x = x`).
    visible_from: usize,
}

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    /// `identifier` / `type_identifier`: resolved through scopes.
    Ref,
    /// Property, field and other names: never resolved.
    Prop,
}

fn collect_tokens(root: Node, text: &str) -> Vec<(Range<usize>, Kind)> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if n.child_count() == 0 {
            let k = n.kind();
            let in_lifetime = n.parent().is_some_and(|p| p.kind() == "lifetime");
            if n.is_named() && k.contains("identifier") && !in_lifetime && n.end_byte() <= text.len() {
                let kind = if k == "identifier" || k == "type_identifier" { Kind::Ref } else { Kind::Prop };
                out.push((n.start_byte()..n.end_byte(), kind));
            }
        } else {
            let mut c = n.walk();
            let kids: Vec<Node> = n.children(&mut c).collect();
            stack.extend(kids.into_iter().rev());
        }
    }
    out
}

/// Identifiers a pattern introduces (not defaults, types or keys).
fn pattern_idents(n: Node, out: &mut Vec<Range<usize>>) {
    match n.kind() {
        "identifier" => out.push(n.start_byte()..n.end_byte()),
        "assignment_pattern" => {
            if let Some(l) = n.child_by_field_name("left") {
                pattern_idents(l, out);
            }
        }
        "pair_pattern" => {
            if let Some(v) = n.child_by_field_name("value") {
                pattern_idents(v, out);
            }
        }
        "scoped_identifier" | "type_annotation" => {}
        "tuple_struct_pattern" | "struct_pattern" => {
            let mut c = n.walk();
            for (i, k) in n.children(&mut c).enumerate() {
                let is_type = n.field_name_for_child(i as u32) == Some("type");
                if !is_type {
                    pattern_idents(k, out);
                }
            }
        }
        _ => {
            let mut c = n.walk();
            for k in n.children(&mut c) {
                pattern_idents(k, out);
            }
        }
    }
}

/// Offset from which a definition made inside `n` is visible.
fn visible_from(n: Node, def_start: usize) -> usize {
    let mut cur = n.parent();
    while let Some(p) = cur {
        match p.kind() {
            "let_declaration" | "let_condition" => return p.end_byte(),
            "for_expression" => {
                if let Some(v) = p.child_by_field_name("value") {
                    if v.start_byte() > def_start {
                        return v.end_byte();
                    }
                }
                return 0;
            }
            "block" | "function_item" | "closure_expression" | "match_arm" | "statement_block" => return 0,
            _ => cur = p.parent(),
        }
    }
    0
}

/// Scopes, definitions and identifier tokens of a file.
fn analyze(text: &str, lang: Language) -> Option<Analysis> {
    let ts_lang: tree_sitter::Language = (lang.spec().ts_language)();
    let mut parser = Parser::new();
    parser.set_language(&ts_lang).ok()?;
    let tree = parser.parse(text, None)?;
    let root = tree.root_node();
    let src = match lang {
        Language::TypeScript | Language::Tsx => TS_LOCALS,
        Language::JavaScript => JS_LOCALS,
        Language::Rust => RUST_LOCALS,
    };
    let query = Query::new(&ts_lang, src).ok()?;
    let names = query.capture_names();

    let mut scopes = vec![Scope { range: 0..text.len(), name: None }];
    let mut def_nodes: Vec<(Range<usize>, usize)> = Vec::new(); // range, visible_from
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, root, text.as_bytes());
    while let Some(m) = matches.next() {
        for c in m.captures {
            let n = c.node;
            match names[c.index as usize] {
                "local.scope" => scopes.push(Scope {
                    range: n.start_byte()..n.end_byte(),
                    name: n.child_by_field_name("name").map(|x| x.start_byte()..x.end_byte()),
                }),
                "local.definition" => def_nodes.push((n.start_byte()..n.end_byte(), visible_from(n, n.start_byte()))),
                "local.pattern" => {
                    let mut ids = Vec::new();
                    pattern_idents(n, &mut ids);
                    for r in ids {
                        def_nodes.push((r.clone(), visible_from(n, r.start)));
                    }
                }
                _ => {}
            }
        }
    }
    // Innermost first.
    let mut order: Vec<usize> = (0..scopes.len()).collect();
    order.sort_by_key(|&i| scopes[i].range.len());

    def_nodes.sort_by_key(|(r, _)| (r.start, r.end));
    def_nodes.dedup_by(|a, b| a.0 == b.0);
    let defs: Vec<Def> = def_nodes
        .into_iter()
        .filter(|(r, _)| r.end <= text.len())
        .map(|(r, vf)| {
            let scope = order
                .iter()
                .copied()
                .find(|&i| {
                    let s = &scopes[i];
                    s.range.start <= r.start && r.end <= s.range.end && s.name.as_ref() != Some(&r)
                })
                .unwrap_or(0);
            Def { name: text[r.clone()].to_string(), range: r, scope, visible_from: vf }
        })
        .collect();

    let tokens = collect_tokens(root, text);
    Some(Analysis { scopes, order, defs, tokens })
}

impl Analysis {
    /// The definition a reference at `r` named `name` resolves to.
    fn resolve(&self, r: &Range<usize>, name: &str) -> Option<usize> {
        self.order.iter().find_map(|&si| {
            if !(self.scopes[si].range.start <= r.start && r.end <= self.scopes[si].range.end) {
                return None;
            }
            self.defs
                .iter()
                .enumerate()
                .filter(|(_, d)| d.scope == si && d.name == name && d.visible_from <= r.start)
                .max_by_key(|(_, d)| d.range.start)
                .map(|(i, _)| i)
        })
    }

    /// What a Ref token is bound to: Some(def index) or None (unresolved).
    fn binding(&self, text: &str, r: &Range<usize>) -> Option<usize> {
        self.defs.iter().position(|d| d.range == *r).or_else(|| self.resolve(r, &text[r.clone()]))
    }
}

struct Analysis {
    scopes: Vec<Scope>,
    order: Vec<usize>,
    defs: Vec<Def>,
    tokens: Vec<(Range<usize>, Kind)>,
}

/// Ranges of the identifier at `offset` and everything that denotes the
/// same thing: its definition and the references resolving to it. A name no
/// scope declares is renamed by text (references that resolve nowhere, and
/// property names when the cursor is on one). `None`: no identifier there.
pub fn rename_sites(text: &str, lang: Language, offset: usize) -> Option<Vec<Range<usize>>> {
    let an = analyze(text, lang)?;
    let (cursor_tok, cursor_kind) = an.tokens.iter().find(|(r, _)| r.start <= offset && offset <= r.end).cloned()?;
    let name = &text[cursor_tok.clone()];
    let target = (cursor_kind == Kind::Ref).then(|| an.binding(text, &cursor_tok)).flatten();
    let mut out: Vec<Range<usize>> = match target {
        Some(d) => an.tokens
            .iter()
            .filter(|(r, k)| *k == Kind::Ref && &text[r.clone()] == name && an.binding(text, r) == Some(d))
            .map(|(r, _)| r.clone())
            .collect(),
        // A global: text-based among whatever no local declaration claims.
        None => an.tokens
            .iter()
            .filter(|(r, k)| {
                &text[r.clone()] == name
                    && match k {
                        Kind::Prop => true,
                        Kind::Ref => match an.binding(text, r) {
                            None => true,
                            // Top-level declarations are globals too.
                            Some(d) => an.defs[d].scope == 0,
                        },
                    }
                    && (cursor_kind == Kind::Prop || *k == Kind::Ref)
            })
            .map(|(r, _)| r.clone())
            .collect(),
    };
    out.sort_by_key(|r| r.start);
    out.dedup();
    Some(out)
}

/// A local variable seen from a selection.
#[derive(Debug, Clone, PartialEq)]
pub struct Var {
    pub name: String,
    /// The defining identifier.
    pub def: Range<usize>,
    /// The selection assigns to it.
    pub assigned: bool,
    /// The definition lies inside the selection.
    pub declared_inside: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Captured {
    /// Locals defined outside the selection and referenced in it (not
    /// module-level declarations), in order of first reference.
    pub free: Vec<Var>,
    /// Locals the selection assigns or declares that are used after it.
    pub live_out: Vec<Var>,
}

/// Identifier ranges that are assigned to (`x = …`, `x += …`, `x++`).
fn assigned_idents(root: Node) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        let lhs = match n.kind() {
            "assignment_expression" | "augmented_assignment_expression" | "compound_assignment_expr" => n.child_by_field_name("left"),
            "update_expression" => n.child_by_field_name("argument"),
            _ => None,
        };
        if let Some(l) = lhs.filter(|l| l.kind() == "identifier") {
            out.push(l.start_byte()..l.end_byte());
        }
        let mut c = n.walk();
        stack.extend(n.children(&mut c));
    }
    out
}

/// Which locals cross the boundary of the selection `sel` (see [`Captured`]).
pub fn captures(text: &str, lang: Language, sel: Range<usize>) -> Option<Captured> {
    let an = analyze(text, lang)?;
    let ts_lang: tree_sitter::Language = (lang.spec().ts_language)();
    let mut parser = Parser::new();
    parser.set_language(&ts_lang).ok()?;
    let tree = parser.parse(text, None)?;
    let assigned = assigned_idents(tree.root_node());
    let inside = |r: &Range<usize>| sel.start <= r.start && r.end <= sel.end;

    let mut out = Captured::default();
    let var_of = |d: usize, was_assigned: bool| {
        let def = &an.defs[d];
        Var { name: def.name.clone(), def: def.range.clone(), assigned: was_assigned, declared_inside: inside(&def.range) }
    };
    // Bound references, in source order.
    let mut bound: Vec<(Range<usize>, usize)> = Vec::new();
    for (r, k) in &an.tokens {
        if *k == Kind::Ref {
            if let Some(d) = an.binding(text, r) {
                bound.push((r.clone(), d));
            }
        }
    }
    for (r, d) in bound.iter().filter(|(r, _)| inside(r)) {
        let def = &an.defs[*d];
        if inside(&def.range) || def.scope == 0 {
            continue;
        }
        let is_assigned = assigned.contains(r);
        match out.free.iter_mut().find(|v| v.def == def.range) {
            Some(v) => v.assigned |= is_assigned,
            None => out.free.push(var_of(*d, is_assigned)),
        }
    }
    let mut seen = Vec::new();
    for (r, d) in bound.iter().filter(|(r, _)| r.start >= sel.end) {
        let def = &an.defs[*d];
        if def.scope == 0 || seen.contains(d) {
            continue;
        }
        let was_assigned = bound.iter().any(|(r2, d2)| d2 == d && inside(r2) && assigned.contains(r2));
        if inside(&def.range) || was_assigned {
            seen.push(*d);
            let _ = r;
            out.live_out.push(var_of(*d, was_assigned));
        }
    }
    // Loop-carried: inside a loop, an outer variable the selection assigns is
    // read again by the next iteration, so it counts as used after.
    let loop_body = loop_body_around(tree.root_node(), &sel);
    if let Some(body) = loop_body {
        for (r, d) in bound.iter().filter(|(r, _)| inside(r) && assigned.contains(r)) {
            let def = &an.defs[*d];
            let outside_body = !(body.start <= def.range.start && def.range.end <= body.end);
            if def.scope == 0 || inside(&def.range) || !outside_body || out.live_out.iter().any(|v| v.def == def.range) {
                continue;
            }
            let _ = r;
            out.live_out.push(var_of(*d, true));
        }
    }
    Some(out)
}

const LOOPS: &[&str] = &[
    "for_statement", "for_in_statement", "while_statement", "do_statement", "for_expression", "while_expression",
    "loop_expression",
];
const FNS: &[&str] = &[
    "function_declaration", "generator_function_declaration", "function_expression", "generator_function",
    "arrow_function", "method_definition", "function_item", "closure_expression",
];

/// Body range of the innermost loop (within the same function) around `sel`.
fn loop_body_around(root: Node, sel: &Range<usize>) -> Option<Range<usize>> {
    let mut n = root.descendant_for_byte_range(sel.start, sel.end.max(sel.start))?;
    loop {
        if FNS.contains(&n.kind()) {
            return None;
        }
        if LOOPS.contains(&n.kind()) {
            let b = n.child_by_field_name("body").unwrap_or(n);
            if b.start_byte() <= sel.start && sel.end <= b.end_byte() {
                return Some(b.start_byte()..b.end_byte());
            }
        }
        n = n.parent()?;
    }
}

/// A name referenced inside a selection that is not local to it.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtRef {
    pub name: String,
    /// Resolves to a module-level declaration outside the selection (vs. an
    /// import, a global or something unresolved).
    pub top_level: bool,
}

/// Non-local identifiers referenced inside `sel`: module-level declarations
/// outside it and names nothing in the file declares (imports, globals).
/// Locals of the selection and enclosing locals are excluded. Unique, in
/// order of first use. `None`: the file does not analyse.
pub fn external_refs(text: &str, lang: Language, sel: Range<usize>) -> Option<Vec<ExtRef>> {
    let an = analyze(text, lang)?;
    let mut out: Vec<ExtRef> = Vec::new();
    for (r, k) in &an.tokens {
        if *k != Kind::Ref || r.start < sel.start || r.end > sel.end {
            continue;
        }
        // Rust: the tail of `a::b` is not a standalone reference.
        if lang == Language::Rust && text[..r.start].ends_with("::") {
            continue;
        }
        let name = &text[r.clone()];
        let top_level = match an.binding(text, r) {
            Some(d) => {
                let def = &an.defs[d];
                if sel.start <= def.range.start && def.range.end <= sel.end {
                    continue;
                }
                if def.scope != 0 {
                    continue;
                }
                true
            }
            None => false,
        };
        if !out.iter().any(|e| e.name == name && e.top_level == top_level) {
            out.push(ExtRef { name: name.to_string(), top_level });
        }
    }
    Some(out)
}
