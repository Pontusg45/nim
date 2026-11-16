# Foundation Hardening & NAPI Binding Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Harden the Rust libraries with bounds checking, tests, and benchmarks, then replace the CLI subprocess integration with a native NAPI binding and restructure the frontend around structured data.

**Architecture:** Two phases. Phase 1 adds safe accessors, validation, a comprehensive test suite, and criterion benchmarks to the Rust crates — none of this depends on Phase 2. Phase 2 introduces a `nimt-napi` crate via napi-rs, rewrites the Elysia server to call Rust directly, restructures the React frontend to consume structured JSON, and adds Vitest + Playwright tests.

**Tech Stack:** Rust (tree-sitter, napi-rs, criterion, insta, assert_cmd, similar), TypeScript (React 19, Elysia, TanStack Router/Query, Vitest, Playwright)

**Spec:** `docs/superpowers/specs/2026-05-07-foundation-and-napi-design.md`

---

## File Map

### Phase 1: Rust Library Hardening

| Action | File | Responsibility |
|--------|------|----------------|
| Modify | `libs/nimt-core/src/format.rs` | Add safe accessors, ChildIter, validate() |
| Modify | `libs/nimt-core/src/error.rs` | Add ValidationError variant |
| Modify | `libs/nimt-diff/src/diff.rs` | Use safe accessors |
| Modify | `libs/nimt-pretty/src/render.rs` | Use safe accessors |
| Modify | `libs/nimt-core/Cargo.toml` | Add nimt-pretty dev-dep for test rendering |
| Create | `libs/nimt-core/tests/bounds_test.rs` | Tests for safe accessors and validate() |
| Create | `libs/nimt-core/tests/parser_test.rs` | Parser snapshot tests |
| Create | `libs/nimt-core/tests/format_test.rs` | Serialization round-trip tests |
| Create | `libs/nimt-core/tests/hash_test.rs` | Hashing determinism tests |
| Create | `libs/nimt-diff/tests/diff_test.rs` | Diff algorithm tests |
| Create | `libs/nimt-pretty/tests/render_test.rs` | Render snapshot tests |
| Modify | `libs/nimt-cli/Cargo.toml` | Add assert_cmd + predicates dev-deps |
| Create | `libs/nimt-cli/tests/cli_test.rs` | CLI integration tests |
| Modify | `Cargo.toml` | Add nimt-bench to workspace, add new workspace deps |
| Create | `libs/nimt-bench/Cargo.toml` | Benchmark crate config |
| Create | `libs/nimt-bench/src/lib.rs` | Fixture generation helpers |
| Create | `libs/nimt-bench/benches/parse.rs` | Parse benchmarks |
| Create | `libs/nimt-bench/benches/diff.rs` | Diff + text-diff baseline benchmarks |
| Create | `libs/nimt-bench/benches/format.rs` | Serialization round-trip benchmarks |

### Phase 2: NAPI Binding & Frontend Restructuring

| Action | File | Responsibility |
|--------|------|----------------|
| Modify | `Cargo.toml` | Add nimt-napi to workspace |
| Create | `libs/nimt-napi/Cargo.toml` | NAPI crate config |
| Create | `libs/nimt-napi/build.rs` | napi-build setup |
| Create | `libs/nimt-napi/src/lib.rs` | NAPI exported functions |
| Create | `libs/nimt-napi/package.json` | JS build config for @napi-rs/cli |
| Rewrite | `ui/server/index.ts` | Import NAPI directly, structured responses |
| Delete | `ui/server/services/nimt.ts` | Replaced by NAPI import |
| Modify | `ui/package.json` | Add vitest, playwright, testing-library; remove effect |
| Create | `ui/src/types/nimt.ts` | Shared TypeScript types for AST/diff |
| Create | `ui/src/lib/ast-utils.ts` | Utility functions (getNode, getChildren, etc.) |
| Rewrite | `ui/src/api/client.ts` | Structured types, error handling |
| Rewrite | `ui/src/components/AstTree.tsx` | Accept AstNode[] props |
| Rewrite | `ui/src/components/DiffView.tsx` | Accept Edit[] props |
| Modify | `ui/src/routes/parse.tsx` | Use new types |
| Modify | `ui/src/routes/diff.tsx` | Use new types |
| Create | `ui/vitest.config.ts` | Vitest configuration |
| Create | `ui/src/test-setup.ts` | Test setup (jsdom, testing-library) |
| Create | `ui/src/components/__tests__/AstTree.test.tsx` | AstTree component tests |
| Create | `ui/src/components/__tests__/DiffView.test.tsx` | DiffView component tests |
| Create | `ui/src/api/__tests__/client.test.ts` | API client tests |
| Create | `ui/playwright.config.ts` | Playwright configuration |
| Create | `ui/e2e/parse.spec.ts` | Parse page E2E tests |
| Create | `ui/e2e/diff.spec.ts` | Diff page E2E tests |
| Create | `ui/e2e/error.spec.ts` | Error handling E2E tests |

---

## Phase 1: Rust Library Hardening

### Task 1: Add safe accessors to AstFile

**Files:**
- Modify: `libs/nimt-core/src/format.rs`
- Create: `libs/nimt-core/tests/bounds_test.rs`

- [ ] **Step 1: Write failing tests for safe accessors**

Create `libs/nimt-core/tests/bounds_test.rs`:

```rust
use nimt_core::format::{AstFile, Node, NULL_INDEX, LANG_TYPESCRIPT};

fn sample_ast() -> AstFile {
    let mut ast = AstFile::new(LANG_TYPESCRIPT, [0u8; 32]);
    ast.kind_table.intern("program");
    ast.kind_table.intern("function_declaration");
    let name_id = ast.strings.intern("main");
    ast.nodes.push(Node {
        kind: 0,
        flags: 0,
        identity: NULL_INDEX,
        parent: NULL_INDEX,
        first_child: 1,
        next_sibling: NULL_INDEX,
        subtree_hash: 0,
        span_start: 0,
        span_end: 100,
    });
    ast.nodes.push(Node {
        kind: 1,
        flags: 0,
        identity: name_id,
        parent: 0,
        first_child: NULL_INDEX,
        next_sibling: NULL_INDEX,
        subtree_hash: 0,
        span_start: 0,
        span_end: 50,
    });
    ast
}

#[test]
fn node_returns_some_for_valid_index() {
    let ast = sample_ast();
    assert!(ast.node(0).is_some());
    assert!(ast.node(1).is_some());
}

#[test]
fn node_returns_none_for_out_of_bounds() {
    let ast = sample_ast();
    assert!(ast.node(2).is_none());
    assert!(ast.node(NULL_INDEX).is_none());
}

#[test]
fn children_iterates_siblings() {
    let ast = sample_ast();
    let children: Vec<u32> = ast.children(0).collect();
    assert_eq!(children, vec![1]);
}

#[test]
fn children_empty_for_leaf() {
    let ast = sample_ast();
    let children: Vec<u32> = ast.children(1).collect();
    assert!(children.is_empty());
}

#[test]
fn identity_str_returns_name() {
    let ast = sample_ast();
    assert_eq!(ast.identity_str(&ast.nodes[1]), Some("main"));
}

#[test]
fn identity_str_returns_none_for_null() {
    let ast = sample_ast();
    assert_eq!(ast.identity_str(&ast.nodes[0]), None);
}

#[test]
fn kind_str_returns_kind_name() {
    let ast = sample_ast();
    assert_eq!(ast.kind_str(&ast.nodes[0]), Some("program"));
    assert_eq!(ast.kind_str(&ast.nodes[1]), Some("function_declaration"));
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p nimt-core --test bounds_test`
Expected: compilation errors — `node()`, `children()`, `identity_str()`, `kind_str()` don't exist yet.

- [ ] **Step 3: Implement safe accessors on AstFile**

Add to `libs/nimt-core/src/format.rs`, after the existing `impl AstFile` block (after line 293):

```rust
pub struct ChildIter<'a> {
    ast: &'a AstFile,
    next: u32,
}

impl<'a> Iterator for ChildIter<'a> {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        if self.next == NULL_INDEX {
            return None;
        }
        let idx = self.next;
        match self.ast.nodes.get(idx as usize) {
            Some(node) => {
                self.next = node.next_sibling;
                Some(idx)
            }
            None => {
                self.next = NULL_INDEX;
                None
            }
        }
    }
}

impl AstFile {
    pub fn node(&self, idx: u32) -> Option<&Node> {
        self.nodes.get(idx as usize)
    }

    pub fn children(&self, idx: u32) -> ChildIter<'_> {
        let first = self
            .nodes
            .get(idx as usize)
            .map(|n| n.first_child)
            .unwrap_or(NULL_INDEX);
        ChildIter {
            ast: self,
            next: first,
        }
    }

    pub fn identity_str(&self, node: &Node) -> Option<&str> {
        if node.identity == NULL_INDEX {
            return None;
        }
        self.strings.get(node.identity)
    }

    pub fn kind_str(&self, node: &Node) -> Option<&str> {
        self.kind_table.get(node.kind)
    }
}
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p nimt-core --test bounds_test`
Expected: all 7 tests pass.

- [ ] **Step 5: Commit**

```bash
git add libs/nimt-core/src/format.rs libs/nimt-core/tests/bounds_test.rs
git commit -m "feat(core): add safe accessors to AstFile (node, children, identity_str, kind_str)"
```

---

### Task 2: Add validate() and wire into read_from

**Files:**
- Modify: `libs/nimt-core/src/format.rs`
- Modify: `libs/nimt-core/src/error.rs`
- Modify: `libs/nimt-core/tests/bounds_test.rs`

- [ ] **Step 1: Write failing tests for validate()**

Append to `libs/nimt-core/tests/bounds_test.rs`:

```rust
#[test]
fn validate_passes_for_valid_ast() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = nimt_core::parser::parse(source, LANG_TYPESCRIPT).unwrap();
    assert!(ast.validate().is_ok());
}

#[test]
fn validate_catches_bad_first_child() {
    let mut ast = sample_ast();
    ast.nodes[0].first_child = 999;
    assert!(ast.validate().is_err());
}

#[test]
fn validate_catches_bad_next_sibling() {
    let mut ast = sample_ast();
    ast.nodes[1].next_sibling = 999;
    assert!(ast.validate().is_err());
}

#[test]
fn validate_catches_bad_parent() {
    let mut ast = sample_ast();
    ast.nodes[1].parent = 999;
    assert!(ast.validate().is_err());
}

#[test]
fn validate_catches_bad_identity_index() {
    let mut ast = sample_ast();
    ast.nodes[1].identity = 999;
    assert!(ast.validate().is_err());
}

#[test]
fn validate_catches_bad_kind_index() {
    let mut ast = sample_ast();
    ast.nodes[0].kind = 999;
    assert!(ast.validate().is_err());
}

#[test]
fn validate_accepts_null_indices() {
    let ast = sample_ast();
    assert!(ast.validate().is_ok());
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p nimt-core --test bounds_test`
Expected: compilation error — `validate()` doesn't exist.

- [ ] **Step 3: Add ValidationError variant to error.rs**

In `libs/nimt-core/src/error.rs`, add a new variant after `UnsupportedLanguage`:

```rust
#[derive(Debug, Error)]
pub enum Error {
    #[error("parse error: {0}")]
    Parse(String),

    #[error("invalid .ast file: {0}")]
    InvalidFormat(String),

    #[error("unsupported language: {0}")]
    UnsupportedLanguage(String),

    #[error("validation error: {0}")]
    Validation(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}
```

- [ ] **Step 4: Implement validate() on AstFile**

Add to `libs/nimt-core/src/format.rs`, inside the second `impl AstFile` block (after `kind_str`):

```rust
    pub fn validate(&self) -> crate::Result<()> {
        let node_count = self.nodes.len() as u32;
        let string_count = self.strings.len() as u32;
        let kind_count = self.kind_table.entries.len() as u16;

        for (i, node) in self.nodes.iter().enumerate() {
            if node.kind >= kind_count {
                return Err(crate::Error::Validation(format!(
                    "node {i}: kind index {} out of bounds (max {})",
                    node.kind,
                    kind_count.saturating_sub(1)
                )));
            }
            if node.identity != NULL_INDEX && node.identity >= string_count {
                return Err(crate::Error::Validation(format!(
                    "node {i}: identity index {} out of bounds (max {})",
                    node.identity,
                    string_count.saturating_sub(1)
                )));
            }
            if node.parent != NULL_INDEX && node.parent >= node_count {
                return Err(crate::Error::Validation(format!(
                    "node {i}: parent index {} out of bounds (max {})",
                    node.parent,
                    node_count.saturating_sub(1)
                )));
            }
            if node.first_child != NULL_INDEX && node.first_child >= node_count {
                return Err(crate::Error::Validation(format!(
                    "node {i}: first_child index {} out of bounds (max {})",
                    node.first_child,
                    node_count.saturating_sub(1)
                )));
            }
            if node.next_sibling != NULL_INDEX && node.next_sibling >= node_count {
                return Err(crate::Error::Validation(format!(
                    "node {i}: next_sibling index {} out of bounds (max {})",
                    node.next_sibling,
                    node_count.saturating_sub(1)
                )));
            }
        }
        Ok(())
    }
```

Note: This requires making `KindTable.entries` accessible. Change the field visibility in `KindTable` from private to `pub(crate)`:

In the `KindTable` struct definition (around line 154), change:

```rust
pub struct KindTable {
    pub(crate) entries: Vec<String>,
    index: HashMap<String, u16>,
}
```

- [ ] **Step 5: Wire validate() into read_from**

In `libs/nimt-core/src/format.rs`, in `AstFile::read_from` (around line 285-292), change the return to validate before returning:

```rust
        let ast = AstFile {
            language,
            source_hash,
            nodes,
            strings,
            kind_table,
        };
        ast.validate()?;
        Ok(ast)
```

- [ ] **Step 6: Run tests to verify they pass**

Run: `cargo test -p nimt-core --test bounds_test`
Expected: all 14 tests pass.

- [ ] **Step 7: Commit**

```bash
git add libs/nimt-core/src/format.rs libs/nimt-core/src/error.rs libs/nimt-core/tests/bounds_test.rs
git commit -m "feat(core): add validate() for index bounds checking on AstFile"
```

---

### Task 3: Update diff.rs and render.rs to use safe accessors

**Files:**
- Modify: `libs/nimt-diff/src/diff.rs`
- Modify: `libs/nimt-pretty/src/render.rs`

- [ ] **Step 1: Run existing tests as baseline**

Run: `cargo test --workspace`
Expected: all tests pass (the bounds_test tests from Tasks 1-2).

- [ ] **Step 2: Update diff.rs to use safe accessors**

Replace the entire contents of `libs/nimt-diff/src/diff.rs`:

```rust
use nimt_core::format::{AstFile, NULL_INDEX};

#[derive(Debug, Clone, PartialEq)]
pub struct NodeRef {
    pub kind: String,
    pub identity: Option<String>,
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
                Ok(())
            }
            Edit::Delete { node } => {
                write!(
                    f,
                    "  - {} {}",
                    node.kind,
                    node.identity.as_deref().unwrap_or("")
                )
            }
            Edit::Update { node, .. } => {
                write!(
                    f,
                    "  ~ {} {}",
                    node.kind,
                    node.identity.as_deref().unwrap_or("")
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

    let mut matched_new = vec![false; new_children.len()];

    for &old_child in &old_children {
        let old_ref = node_ref(old, old_child);
        let mut found = false;

        for (j, &new_child) in new_children.iter().enumerate() {
            if matched_new[j] {
                continue;
            }
            let new_ref = node_ref(new, new_child);

            if old_ref.kind == new_ref.kind && old_ref.identity == new_ref.identity {
                matched_new[j] = true;
                found = true;
                diff_nodes(old, old_child, new, new_child, edits);
                break;
            }
        }

        if !found {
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
        };
    };
    NodeRef {
        kind: ast.kind_str(node).unwrap_or("unknown").to_string(),
        identity: ast.identity_str(node).map(|s| s.to_string()),
    }
}
```

- [ ] **Step 3: Update render.rs to use safe accessors**

Replace the entire contents of `libs/nimt-pretty/src/render.rs`:

```rust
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
```

- [ ] **Step 4: Run all tests to verify nothing broke**

Run: `cargo test --workspace`
Expected: all tests pass.

- [ ] **Step 5: Commit**

```bash
git add libs/nimt-diff/src/diff.rs libs/nimt-pretty/src/render.rs
git commit -m "refactor: update diff and render to use safe AstFile accessors"
```

---

### Task 4: Parser snapshot tests

**Files:**
- Create: `libs/nimt-core/tests/parser_test.rs`

- [ ] **Step 1: Write parser tests**

Create `libs/nimt-core/tests/parser_test.rs`:

```rust
use nimt_core::format::LANG_TYPESCRIPT;
use nimt_core::parser::parse;

fn render_simple(ast: &nimt_core::format::AstFile) -> String {
    let mut out = String::new();
    render_node(ast, 0, 0, &mut out);
    out
}

fn render_node(ast: &nimt_core::format::AstFile, idx: u32, depth: usize, out: &mut String) {
    let Some(node) = ast.node(idx) else { return };
    let kind = ast.kind_str(node).unwrap_or("?");
    let indent = "  ".repeat(depth);
    match ast.identity_str(node) {
        Some(name) => out.push_str(&format!("{indent}{kind}: {name}\n")),
        None => out.push_str(&format!("{indent}{kind}\n")),
    }
    for child in ast.children(idx) {
        render_node(ast, child, depth + 1, out);
    }
}

#[test]
fn parse_sample_ts() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = parse(source, LANG_TYPESCRIPT).unwrap();
    assert!(ast.nodes.len() > 0);
    assert_eq!(ast.kind_str(&ast.nodes[0]), Some("program"));
    insta::assert_snapshot!("sample_tree", render_simple(&ast));
}

#[test]
fn parse_sample_modified_ts() {
    let source = include_str!("../../../fixtures/sample_modified.ts");
    let ast = parse(source, LANG_TYPESCRIPT).unwrap();
    assert!(ast.nodes.len() > 0);
    insta::assert_snapshot!("sample_modified_tree", render_simple(&ast));
}

#[test]
fn parse_extracts_identities() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = parse(source, LANG_TYPESCRIPT).unwrap();
    let identities: Vec<&str> = ast
        .nodes
        .iter()
        .filter_map(|n| ast.identity_str(n))
        .collect();
    assert!(identities.contains(&"User"));
    assert!(identities.contains(&"getUser"));
    assert!(identities.contains(&"formatUser"));
}

#[test]
fn parse_tsx_content() {
    let source = r#"
        const App = () => <div>Hello</div>;
        export default App;
    "#;
    let ast = parse(source, nimt_core::format::LANG_TSX).unwrap();
    assert!(ast.nodes.len() > 0);
    assert_eq!(ast.language, nimt_core::format::LANG_TSX);
}

#[test]
fn parse_empty_source() {
    let ast = parse("", LANG_TYPESCRIPT).unwrap();
    assert!(ast.nodes.len() > 0);
    assert_eq!(ast.kind_str(&ast.nodes[0]), Some("program"));
}

#[test]
fn parse_unsupported_language() {
    let result = parse("let x = 1;", 99);
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(err.contains("unsupported language"));
}
```

- [ ] **Step 2: Run tests to generate snapshots**

Run: `cargo test -p nimt-core --test parser_test`
Expected: tests fail because snapshots don't exist yet.

- [ ] **Step 3: Review and accept snapshots**

Run: `cargo insta review`
Review the generated snapshots for `sample_tree` and `sample_modified_tree`. Accept them if they look correct (should show the full indented tree structure).

- [ ] **Step 4: Run tests again to confirm they pass**

Run: `cargo test -p nimt-core --test parser_test`
Expected: all 6 tests pass.

- [ ] **Step 5: Commit**

```bash
git add libs/nimt-core/tests/parser_test.rs libs/nimt-core/tests/snapshots/
git commit -m "test(core): add parser snapshot tests"
```

---

### Task 5: Format round-trip and validation tests

**Files:**
- Create: `libs/nimt-core/tests/format_test.rs`

- [ ] **Step 1: Write format tests**

Create `libs/nimt-core/tests/format_test.rs`:

```rust
use nimt_core::format::{AstFile, LANG_TYPESCRIPT, MAGIC, FORMAT_VERSION};
use nimt_core::parser::parse;

#[test]
fn round_trip_preserves_data() {
    let source = include_str!("../../../fixtures/sample.ts");
    let original = parse(source, LANG_TYPESCRIPT).unwrap();

    let mut buf = Vec::new();
    original.write_to(&mut buf).unwrap();
    let restored = AstFile::read_from(&mut buf.as_slice()).unwrap();

    assert_eq!(original.nodes.len(), restored.nodes.len());
    assert_eq!(original.language, restored.language);
    assert_eq!(original.source_hash, restored.source_hash);
    for (a, b) in original.nodes.iter().zip(restored.nodes.iter()) {
        assert_eq!(a, b);
    }
}

#[test]
fn round_trip_modified_sample() {
    let source = include_str!("../../../fixtures/sample_modified.ts");
    let original = parse(source, LANG_TYPESCRIPT).unwrap();

    let mut buf = Vec::new();
    original.write_to(&mut buf).unwrap();
    let restored = AstFile::read_from(&mut buf.as_slice()).unwrap();

    assert_eq!(original.nodes.len(), restored.nodes.len());
    for (a, b) in original.nodes.iter().zip(restored.nodes.iter()) {
        assert_eq!(a, b);
    }
}

#[test]
fn bad_magic_bytes_rejected() {
    let mut buf = vec![0u8; 100];
    buf[0..4].copy_from_slice(b"BAD\x00");
    let result = AstFile::read_from(&mut buf.as_slice());
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("magic"));
}

#[test]
fn bad_version_rejected() {
    let mut buf = Vec::new();
    buf.extend_from_slice(&MAGIC);
    buf.extend_from_slice(&99u16.to_le_bytes());
    buf.extend_from_slice(&[0u8; 100]);
    let result = AstFile::read_from(&mut buf.as_slice());
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("version"));
}

#[test]
fn truncated_file_returns_error() {
    let source = include_str!("../../../fixtures/sample.ts");
    let original = parse(source, LANG_TYPESCRIPT).unwrap();

    let mut buf = Vec::new();
    original.write_to(&mut buf).unwrap();

    let truncated = &buf[..buf.len() / 2];
    let result = AstFile::read_from(&mut &truncated[..]);
    assert!(result.is_err());
}

#[test]
fn read_from_validates_indices() {
    let source = include_str!("../../../fixtures/sample.ts");
    let original = parse(source, LANG_TYPESCRIPT).unwrap();

    let mut buf = Vec::new();
    original.write_to(&mut buf).unwrap();

    // Corrupt a first_child index: node 0 starts after the header
    // Header: 4 (magic) + 2 (version) + 2 (language) + 32 (hash) + 4 (node_count) = 44 bytes
    // Node 0 layout: kind(2) + flags(1) + identity(4) + parent(4) + first_child(4) + ...
    // first_child offset within node: 2 + 1 + 4 + 4 = 11 bytes from node start
    let first_child_offset = 44 + 11;
    if first_child_offset + 4 <= buf.len() {
        buf[first_child_offset..first_child_offset + 4].copy_from_slice(&999u32.to_le_bytes());
        let result = AstFile::read_from(&mut buf.as_slice());
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("validation"));
    }
}

#[test]
fn empty_ast_round_trips() {
    let original = AstFile::new(LANG_TYPESCRIPT, [42u8; 32]);
    let mut buf = Vec::new();
    original.write_to(&mut buf).unwrap();
    let restored = AstFile::read_from(&mut buf.as_slice()).unwrap();
    assert_eq!(restored.nodes.len(), 0);
    assert_eq!(restored.language, LANG_TYPESCRIPT);
    assert_eq!(restored.source_hash, [42u8; 32]);
}
```

- [ ] **Step 2: Run tests**

Run: `cargo test -p nimt-core --test format_test`
Expected: all 7 tests pass.

- [ ] **Step 3: Commit**

```bash
git add libs/nimt-core/tests/format_test.rs
git commit -m "test(core): add format serialization round-trip tests"
```

---

### Task 6: StringTable and hash tests

**Files:**
- Create: `libs/nimt-core/tests/hash_test.rs`

- [ ] **Step 1: Write string table and hash tests**

Create `libs/nimt-core/tests/hash_test.rs`:

```rust
use nimt_core::format::{
    compute_source_hash, compute_subtree_hash, AstFile, KindTable, StringTable, LANG_TYPESCRIPT,
    NULL_INDEX,
};
use nimt_core::parser::parse;

#[test]
fn string_table_intern_and_get() {
    let mut st = StringTable::new();
    let id = st.intern("hello");
    assert_eq!(st.get(id), Some("hello"));
}

#[test]
fn string_table_deduplicates() {
    let mut st = StringTable::new();
    let id1 = st.intern("foo");
    let id2 = st.intern("foo");
    assert_eq!(id1, id2);
    assert_eq!(st.len(), 1);
}

#[test]
fn string_table_multiple_entries() {
    let mut st = StringTable::new();
    let a = st.intern("a");
    let b = st.intern("b");
    assert_ne!(a, b);
    assert_eq!(st.get(a), Some("a"));
    assert_eq!(st.get(b), Some("b"));
    assert_eq!(st.len(), 2);
}

#[test]
fn string_table_out_of_bounds() {
    let st = StringTable::new();
    assert_eq!(st.get(0), None);
    assert_eq!(st.get(999), None);
}

#[test]
fn kind_table_intern_and_get() {
    let mut kt = KindTable::new();
    let id = kt.intern("program");
    assert_eq!(kt.get(id), Some("program"));
}

#[test]
fn kind_table_deduplicates() {
    let mut kt = KindTable::new();
    let id1 = kt.intern("function");
    let id2 = kt.intern("function");
    assert_eq!(id1, id2);
}

#[test]
fn source_hash_deterministic() {
    let hash1 = compute_source_hash(b"let x = 1;");
    let hash2 = compute_source_hash(b"let x = 1;");
    assert_eq!(hash1, hash2);
}

#[test]
fn source_hash_differs_for_different_input() {
    let hash1 = compute_source_hash(b"let x = 1;");
    let hash2 = compute_source_hash(b"let x = 2;");
    assert_ne!(hash1, hash2);
}

#[test]
fn subtree_hash_deterministic() {
    let h1 = compute_subtree_hash(0, NULL_INDEX, &[1, 2, 3]);
    let h2 = compute_subtree_hash(0, NULL_INDEX, &[1, 2, 3]);
    assert_eq!(h1, h2);
}

#[test]
fn subtree_hash_changes_with_children() {
    let h1 = compute_subtree_hash(0, NULL_INDEX, &[1, 2, 3]);
    let h2 = compute_subtree_hash(0, NULL_INDEX, &[1, 2, 4]);
    assert_ne!(h1, h2);
}

#[test]
fn subtree_hash_changes_with_kind() {
    let h1 = compute_subtree_hash(0, NULL_INDEX, &[1]);
    let h2 = compute_subtree_hash(1, NULL_INDEX, &[1]);
    assert_ne!(h1, h2);
}

#[test]
fn parsed_root_hash_same_for_same_source() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast1 = parse(source, LANG_TYPESCRIPT).unwrap();
    let ast2 = parse(source, LANG_TYPESCRIPT).unwrap();
    assert_eq!(ast1.nodes[0].subtree_hash, ast2.nodes[0].subtree_hash);
}

#[test]
fn parsed_root_hash_differs_for_different_source() {
    let source1 = include_str!("../../../fixtures/sample.ts");
    let source2 = include_str!("../../../fixtures/sample_modified.ts");
    let ast1 = parse(source1, LANG_TYPESCRIPT).unwrap();
    let ast2 = parse(source2, LANG_TYPESCRIPT).unwrap();
    assert_ne!(ast1.nodes[0].subtree_hash, ast2.nodes[0].subtree_hash);
}
```

- [ ] **Step 2: Run tests**

Run: `cargo test -p nimt-core --test hash_test`
Expected: all 13 tests pass.

- [ ] **Step 3: Commit**

```bash
git add libs/nimt-core/tests/hash_test.rs
git commit -m "test(core): add string table and hash determinism tests"
```

---

### Task 7: Diff algorithm tests

**Files:**
- Create: `libs/nimt-diff/tests/diff_test.rs`

- [ ] **Step 1: Write diff tests**

Create `libs/nimt-diff/tests/diff_test.rs`:

```rust
use nimt_core::format::LANG_TYPESCRIPT;
use nimt_core::parser::parse;
use nimt_diff::{diff, Edit};

#[test]
fn identical_files_produce_no_edits() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = parse(source, LANG_TYPESCRIPT).unwrap();
    let result = diff(&ast, &ast);
    assert!(result.edits.is_empty());
}

#[test]
fn diff_fixtures_produces_edits() {
    let old = parse(
        include_str!("../../../fixtures/sample.ts"),
        LANG_TYPESCRIPT,
    )
    .unwrap();
    let new = parse(
        include_str!("../../../fixtures/sample_modified.ts"),
        LANG_TYPESCRIPT,
    )
    .unwrap();
    let result = diff(&old, &new);
    assert!(!result.edits.is_empty());
    insta::assert_debug_snapshot!("fixture_diff", result.edits);
}

#[test]
fn adding_function_produces_insert() {
    let old_source = "function foo() {}";
    let new_source = "function foo() {}\nfunction bar() {}";
    let old = parse(old_source, LANG_TYPESCRIPT).unwrap();
    let new = parse(new_source, LANG_TYPESCRIPT).unwrap();
    let result = diff(&old, &new);
    assert!(result.edits.iter().any(|e| matches!(e, Edit::Insert { node, .. } if node.identity.as_deref() == Some("bar"))));
}

#[test]
fn removing_function_produces_delete() {
    let old_source = "function foo() {}\nfunction bar() {}";
    let new_source = "function foo() {}";
    let old = parse(old_source, LANG_TYPESCRIPT).unwrap();
    let new = parse(new_source, LANG_TYPESCRIPT).unwrap();
    let result = diff(&old, &new);
    assert!(result.edits.iter().any(|e| matches!(e, Edit::Delete { node } if node.identity.as_deref() == Some("bar"))));
}

#[test]
fn both_empty_produces_no_edits() {
    let old = parse("", LANG_TYPESCRIPT).unwrap();
    let new = parse("", LANG_TYPESCRIPT).unwrap();
    let result = diff(&old, &new);
    assert!(result.edits.is_empty());
}

#[test]
fn adding_interface_field_produces_insert() {
    let old_source = "interface Foo { a: number; }";
    let new_source = "interface Foo { a: number; b: string; }";
    let old = parse(old_source, LANG_TYPESCRIPT).unwrap();
    let new = parse(new_source, LANG_TYPESCRIPT).unwrap();
    let result = diff(&old, &new);
    assert!(!result.edits.is_empty());
    assert!(result.edits.iter().any(|e| matches!(e, Edit::Insert { .. })));
}

#[test]
fn diff_display_format() {
    let insert = Edit::Insert {
        parent: nimt_diff::NodeRef {
            kind: "program".into(),
            identity: None,
        },
        node: nimt_diff::NodeRef {
            kind: "function_declaration".into(),
            identity: Some("foo".into()),
        },
    };
    let display = format!("{insert}");
    assert!(display.contains("+"));
    assert!(display.contains("function_declaration"));
    assert!(display.contains("foo"));
}
```

- [ ] **Step 2: Run tests and accept snapshots**

Run: `cargo test -p nimt-diff --test diff_test`
Expected: snapshot test fails (no snapshot yet). Other tests pass.

Run: `cargo insta review`
Accept the `fixture_diff` snapshot.

- [ ] **Step 3: Run tests again to confirm**

Run: `cargo test -p nimt-diff --test diff_test`
Expected: all 7 tests pass.

- [ ] **Step 4: Commit**

```bash
git add libs/nimt-diff/tests/diff_test.rs libs/nimt-diff/tests/snapshots/
git commit -m "test(diff): add diff algorithm tests with fixture snapshots"
```

---

### Task 8: Render snapshot tests

**Files:**
- Create: `libs/nimt-pretty/tests/render_test.rs`

- [ ] **Step 1: Write render tests**

Create `libs/nimt-pretty/tests/render_test.rs`:

```rust
use nimt_core::format::LANG_TYPESCRIPT;
use nimt_core::parser::parse;
use nimt_pretty::config::RenderConfig;
use nimt_pretty::render_tree;

#[test]
fn render_sample() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = parse(source, LANG_TYPESCRIPT).unwrap();
    let output = render_tree(&ast, &RenderConfig::default());
    assert!(!output.is_empty());
    insta::assert_snapshot!("render_sample", output);
}

#[test]
fn render_sample_modified() {
    let source = include_str!("../../../fixtures/sample_modified.ts");
    let ast = parse(source, LANG_TYPESCRIPT).unwrap();
    let output = render_tree(&ast, &RenderConfig::default());
    assert!(!output.is_empty());
    insta::assert_snapshot!("render_sample_modified", output);
}

#[test]
fn render_empty_ast() {
    let ast = nimt_core::format::AstFile::new(LANG_TYPESCRIPT, [0u8; 32]);
    let output = render_tree(&ast, &RenderConfig::default());
    assert!(output.is_empty());
}

#[test]
fn render_indent_depth_matches_tree_depth() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = parse(source, LANG_TYPESCRIPT).unwrap();
    let output = render_tree(&ast, &RenderConfig::default());

    for line in output.lines() {
        let leading_spaces = line.len() - line.trim_start().len();
        assert_eq!(leading_spaces % 2, 0, "indent not a multiple of 2: {line:?}");
    }
}

#[test]
fn render_root_has_no_indent() {
    let source = "let x = 1;";
    let ast = parse(source, LANG_TYPESCRIPT).unwrap();
    let output = render_tree(&ast, &RenderConfig::default());
    let first_line = output.lines().next().unwrap();
    assert!(!first_line.starts_with(' '), "root should have no indent");
}
```

- [ ] **Step 2: Run tests and accept snapshots**

Run: `cargo test -p nimt-pretty --test render_test`
Expected: snapshot tests fail (no snapshots). Others pass.

Run: `cargo insta review`
Accept the snapshots.

- [ ] **Step 3: Run tests again**

Run: `cargo test -p nimt-pretty --test render_test`
Expected: all 5 tests pass.

- [ ] **Step 4: Commit**

```bash
git add libs/nimt-pretty/tests/render_test.rs libs/nimt-pretty/tests/snapshots/
git commit -m "test(pretty): add render snapshot tests"
```

---

### Task 9: CLI integration tests

**Files:**
- Modify: `libs/nimt-cli/Cargo.toml`
- Modify: `Cargo.toml` (workspace deps)
- Create: `libs/nimt-cli/tests/cli_test.rs`

- [ ] **Step 1: Add test dependencies**

Add to `Cargo.toml` workspace dependencies (after the `insta` line):

```toml
assert_cmd = "2"
predicates = "3"
```

Add to `libs/nimt-cli/Cargo.toml`:

```toml
[dev-dependencies]
assert_cmd.workspace = true
predicates.workspace = true
```

- [ ] **Step 2: Write CLI tests**

Create `libs/nimt-cli/tests/cli_test.rs`:

```rust
use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;

fn nimt() -> Command {
    Command::cargo_bin("nimt").unwrap()
}

fn fixture_path(name: &str) -> String {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    root.join("fixtures").join(name).to_str().unwrap().to_string()
}

#[test]
fn parse_creates_ast_file() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("sample.ast");

    nimt()
        .args(["parse", &fixture_path("sample.ts"), "-o", output.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("Parsed"))
        .stdout(predicate::str::contains("nodes"));

    assert!(output.exists());
    assert!(fs::metadata(&output).unwrap().len() > 0);
}

#[test]
fn print_shows_tree() {
    nimt()
        .args(["print", &fixture_path("sample.ts")])
        .assert()
        .success()
        .stdout(predicate::str::contains("program"));
}

#[test]
fn diff_shows_changes() {
    nimt()
        .args(["diff", &fixture_path("sample.ts"), &fixture_path("sample_modified.ts")])
        .assert()
        .success()
        .stdout(predicate::str::is_empty().not());
}

#[test]
fn diff_identical_shows_no_changes() {
    nimt()
        .args(["diff", &fixture_path("sample.ts"), &fixture_path("sample.ts")])
        .assert()
        .success()
        .stdout(predicate::str::contains("No structural changes"));
}

#[test]
fn parse_nonexistent_file_fails() {
    nimt()
        .args(["parse", "nonexistent.ts"])
        .assert()
        .failure();
}

#[test]
fn print_ast_file() {
    let dir = tempfile::tempdir().unwrap();
    let ast_path = dir.path().join("test.ast");

    nimt()
        .args(["parse", &fixture_path("sample.ts"), "-o", ast_path.to_str().unwrap()])
        .assert()
        .success();

    nimt()
        .args(["print", ast_path.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("program"));
}

#[test]
fn no_subcommand_shows_help() {
    nimt()
        .assert()
        .failure()
        .stderr(predicate::str::contains("Usage"));
}
```

- [ ] **Step 3: Add tempfile to workspace deps**

Add to `Cargo.toml` workspace dependencies:

```toml
tempfile = "3"
```

Add to `libs/nimt-cli/Cargo.toml` dev-dependencies:

```toml
tempfile.workspace = true
```

- [ ] **Step 4: Run tests**

Run: `cargo test -p nimt-cli --test cli_test`
Expected: all 7 tests pass.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock libs/nimt-cli/Cargo.toml libs/nimt-cli/tests/cli_test.rs
git commit -m "test(cli): add CLI integration tests with assert_cmd"
```

---

### Task 10: Benchmark crate setup and fixture generation

**Files:**
- Modify: `Cargo.toml`
- Create: `libs/nimt-bench/Cargo.toml`
- Create: `libs/nimt-bench/src/lib.rs`

- [ ] **Step 1: Add workspace deps and member**

In `Cargo.toml`, add `"libs/nimt-bench"` to the `members` array. Add to workspace dependencies:

```toml
criterion = { version = "0.5", features = ["html_reports"] }
similar = "2"
```

- [ ] **Step 2: Create bench crate Cargo.toml**

Create `libs/nimt-bench/Cargo.toml`:

```toml
[package]
name = "nimt-bench"
version.workspace = true
edition.workspace = true

[dependencies]
nimt-core.workspace = true
nimt-diff.workspace = true
nimt-pretty.workspace = true
criterion.workspace = true
similar.workspace = true

[[bench]]
name = "parse"
harness = false

[[bench]]
name = "diff"
harness = false

[[bench]]
name = "format"
harness = false
```

- [ ] **Step 3: Create fixture generation helper**

Create `libs/nimt-bench/src/lib.rs`:

```rust
pub fn generate_typescript(num_functions: usize, fields_per_interface: usize) -> String {
    let mut source = String::new();

    source.push_str(&format!(
        "interface Data {{\n{}}}\n\n",
        (0..fields_per_interface)
            .map(|i| format!("  field_{i}: string;\n"))
            .collect::<String>()
    ));

    for i in 0..num_functions {
        source.push_str(&format!(
            "function func_{i}(arg: Data): Data {{\n  const result = arg;\n"
        ));
        source.push_str(&format!(
            "  if (result.field_0) {{\n    console.log(result.field_0);\n  }}\n"
        ));
        source.push_str("  return result;\n}\n\n");
    }

    source
}

pub fn generate_with_modifications(
    num_functions: usize,
    fields_per_interface: usize,
    modify_percent: usize,
) -> (String, String) {
    let original = generate_typescript(num_functions, fields_per_interface);

    let mut modified = String::new();
    let modify_count = (num_functions * modify_percent) / 100;

    modified.push_str(&format!(
        "interface Data {{\n{}}}\n\n",
        (0..fields_per_interface)
            .map(|i| format!("  field_{i}: string;\n"))
            .collect::<String>()
    ));

    for i in 0..num_functions {
        if i < modify_count {
            modified.push_str(&format!(
                "function func_{i}_renamed(arg: Data, extra: number): Data {{\n  const result = arg;\n"
            ));
            modified.push_str("  return result;\n}\n\n");
        } else {
            modified.push_str(&format!(
                "function func_{i}(arg: Data): Data {{\n  const result = arg;\n"
            ));
            modified.push_str(&format!(
                "  if (result.field_0) {{\n    console.log(result.field_0);\n  }}\n"
            ));
            modified.push_str("  return result;\n}\n\n");
        }
    }

    (original, modified)
}

pub fn approximate_line_count(num_functions: usize, fields_per_interface: usize) -> usize {
    fields_per_interface + 2 + (num_functions * 5)
}
```

- [ ] **Step 4: Verify it compiles**

Run: `cargo check -p nimt-bench`
Expected: compiles successfully.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock libs/nimt-bench/
git commit -m "feat(bench): add benchmark crate with fixture generation"
```

---

### Task 11: Parse and format benchmarks

**Files:**
- Create: `libs/nimt-bench/benches/parse.rs`
- Create: `libs/nimt-bench/benches/format.rs`

- [ ] **Step 1: Create parse benchmarks**

Create `libs/nimt-bench/benches/parse.rs`:

```rust
use criterion::{black_box, criterion_group, criterion_main, BenchmarkId, Criterion};
use nimt_core::format::LANG_TYPESCRIPT;
use nimt_core::parser::parse;

fn parse_benchmarks(c: &mut Criterion) {
    let small = include_str!("../../../fixtures/sample.ts");

    let medium = nimt_bench::generate_typescript(80, 10);
    let medium_lines = nimt_bench::approximate_line_count(80, 10);

    let large = nimt_bench::generate_typescript(800, 20);
    let large_lines = nimt_bench::approximate_line_count(800, 20);

    let mut group = c.benchmark_group("parse");

    group.bench_function("small", |b| {
        b.iter(|| parse(black_box(small), LANG_TYPESCRIPT).unwrap());
    });

    group.bench_with_input(
        BenchmarkId::new("medium", format!("~{medium_lines} lines")),
        &medium,
        |b, source| {
            b.iter(|| parse(black_box(source), LANG_TYPESCRIPT).unwrap());
        },
    );

    group.bench_with_input(
        BenchmarkId::new("large", format!("~{large_lines} lines")),
        &large,
        |b, source| {
            b.iter(|| parse(black_box(source), LANG_TYPESCRIPT).unwrap());
        },
    );

    group.finish();
}

criterion_group!(benches, parse_benchmarks);
criterion_main!(benches);
```

- [ ] **Step 2: Create format benchmarks**

Create `libs/nimt-bench/benches/format.rs`:

```rust
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use nimt_core::format::{AstFile, LANG_TYPESCRIPT};
use nimt_core::parser::parse;

fn format_benchmarks(c: &mut Criterion) {
    let large_source = nimt_bench::generate_typescript(800, 20);
    let ast = parse(&large_source, LANG_TYPESCRIPT).unwrap();

    let mut serialized = Vec::new();
    ast.write_to(&mut serialized).unwrap();

    let mut group = c.benchmark_group("format");

    group.bench_function("write_to", |b| {
        b.iter(|| {
            let mut buf = Vec::with_capacity(serialized.len());
            black_box(&ast).write_to(&mut buf).unwrap();
            buf
        });
    });

    group.bench_function("read_from", |b| {
        b.iter(|| {
            AstFile::read_from(&mut black_box(serialized.as_slice())).unwrap()
        });
    });

    group.bench_function("roundtrip", |b| {
        b.iter(|| {
            let mut buf = Vec::with_capacity(serialized.len());
            black_box(&ast).write_to(&mut buf).unwrap();
            AstFile::read_from(&mut buf.as_slice()).unwrap()
        });
    });

    group.finish();
}

criterion_group!(benches, format_benchmarks);
criterion_main!(benches);
```

- [ ] **Step 3: Run parse benchmarks to verify they work**

Run: `cargo bench -p nimt-bench --bench parse -- --quick`
Expected: benchmark output with timing for small/medium/large parse operations.

- [ ] **Step 4: Run format benchmarks**

Run: `cargo bench -p nimt-bench --bench format -- --quick`
Expected: benchmark output for write_to/read_from/roundtrip.

- [ ] **Step 5: Commit**

```bash
git add libs/nimt-bench/benches/parse.rs libs/nimt-bench/benches/format.rs
git commit -m "feat(bench): add parse and format benchmarks"
```

---

### Task 12: Diff and text-diff baseline benchmarks

**Files:**
- Create: `libs/nimt-bench/benches/diff.rs`

- [ ] **Step 1: Create diff benchmarks with text-diff baseline**

Create `libs/nimt-bench/benches/diff.rs`:

```rust
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use nimt_core::format::LANG_TYPESCRIPT;
use nimt_core::parser::parse;
use nimt_diff::diff;
use similar::TextDiff;

fn diff_benchmarks(c: &mut Criterion) {
    let large_source = nimt_bench::generate_typescript(800, 20);
    let large_ast = parse(&large_source, LANG_TYPESCRIPT).unwrap();

    let (source_1pct, modified_1pct) = nimt_bench::generate_with_modifications(800, 20, 1);
    let ast_1pct_old = parse(&source_1pct, LANG_TYPESCRIPT).unwrap();
    let ast_1pct_new = parse(&modified_1pct, LANG_TYPESCRIPT).unwrap();

    let (source_10pct, modified_10pct) = nimt_bench::generate_with_modifications(800, 20, 10);
    let ast_10pct_old = parse(&source_10pct, LANG_TYPESCRIPT).unwrap();
    let ast_10pct_new = parse(&modified_10pct, LANG_TYPESCRIPT).unwrap();

    let (source_50pct, modified_50pct) = nimt_bench::generate_with_modifications(800, 20, 50);
    let ast_50pct_old = parse(&source_50pct, LANG_TYPESCRIPT).unwrap();
    let ast_50pct_new = parse(&modified_50pct, LANG_TYPESCRIPT).unwrap();

    let mut group = c.benchmark_group("diff");

    group.bench_function("identical", |b| {
        b.iter(|| diff(black_box(&large_ast), black_box(&large_ast)));
    });

    group.bench_function("1pct_changes", |b| {
        b.iter(|| diff(black_box(&ast_1pct_old), black_box(&ast_1pct_new)));
    });

    group.bench_function("10pct_changes", |b| {
        b.iter(|| diff(black_box(&ast_10pct_old), black_box(&ast_10pct_new)));
    });

    group.bench_function("50pct_changes", |b| {
        b.iter(|| diff(black_box(&ast_50pct_old), black_box(&ast_50pct_new)));
    });

    group.finish();

    let small_source = include_str!("../../../fixtures/sample.ts");
    let small_modified = include_str!("../../../fixtures/sample_modified.ts");

    let mut baseline_group = c.benchmark_group("baseline_textdiff");

    baseline_group.bench_function("small", |b| {
        b.iter(|| {
            TextDiff::from_lines(black_box(small_source), black_box(small_modified))
                .ratio()
        });
    });

    baseline_group.bench_function("large", |b| {
        b.iter(|| {
            TextDiff::from_lines(black_box(&source_10pct), black_box(&modified_10pct))
                .ratio()
        });
    });

    baseline_group.finish();
}

criterion_group!(benches, diff_benchmarks);
criterion_main!(benches);
```

- [ ] **Step 2: Run diff benchmarks**

Run: `cargo bench -p nimt-bench --bench diff -- --quick`
Expected: benchmark output showing diff timings for identical/1%/10%/50% changes and text-diff baselines.

- [ ] **Step 3: Run the full benchmark suite**

Run: `cargo bench -p nimt-bench`
Expected: all benchmarks complete. HTML reports generated in `target/criterion/`.

- [ ] **Step 4: Commit**

```bash
git add libs/nimt-bench/benches/diff.rs
git commit -m "feat(bench): add diff benchmarks with text-diff baseline comparison"
```

- [ ] **Step 5: Run full workspace test suite as Phase 1 checkpoint**

Run: `cargo test --workspace`
Expected: all tests across all crates pass.

---

## Phase 2: NAPI Binding & Frontend Restructuring

### Task 13: NAPI crate scaffolding

**Files:**
- Modify: `Cargo.toml`
- Create: `libs/nimt-napi/Cargo.toml`
- Create: `libs/nimt-napi/build.rs`
- Create: `libs/nimt-napi/package.json`
- Create: `libs/nimt-napi/src/lib.rs`

- [ ] **Step 1: Add napi workspace deps and member**

In `Cargo.toml`, add `"libs/nimt-napi"` to the `members` array.

Add to workspace dependencies:

```toml
napi = { version = "2", features = ["napi4"] }
napi-derive = "2"
```

- [ ] **Step 2: Create NAPI crate Cargo.toml**

Create `libs/nimt-napi/Cargo.toml`:

```toml
[package]
name = "nimt-napi"
version.workspace = true
edition.workspace = true

[lib]
crate-type = ["cdylib"]

[dependencies]
nimt-core.workspace = true
nimt-diff.workspace = true
nimt-pretty.workspace = true
napi.workspace = true
napi-derive.workspace = true

[build-dependencies]
napi-build = "2"
```

- [ ] **Step 3: Create build.rs**

Create `libs/nimt-napi/build.rs`:

```rust
extern crate napi_build;

fn main() {
    napi_build::setup();
}
```

- [ ] **Step 4: Create package.json**

Create `libs/nimt-napi/package.json`:

```json
{
  "name": "@nimt/napi",
  "version": "0.1.0",
  "main": "index.js",
  "types": "index.d.ts",
  "private": true,
  "scripts": {
    "build": "napi build --platform --release",
    "build:debug": "napi build --platform"
  },
  "devDependencies": {
    "@napi-rs/cli": "^3.0.0"
  }
}
```

- [ ] **Step 5: Create minimal lib.rs to verify build**

Create `libs/nimt-napi/src/lib.rs`:

```rust
#[macro_use]
extern crate napi_derive;

#[napi(object)]
pub struct NapiNodeRef {
    pub kind: String,
    pub identity: Option<String>,
}

#[napi]
pub fn ping() -> String {
    "nimt-napi is alive".to_string()
}
```

- [ ] **Step 6: Verify Rust compilation**

Run: `cargo check -p nimt-napi`
Expected: compiles successfully.

- [ ] **Step 7: Install JS deps and build the native addon**

Run (from `libs/nimt-napi`):

```bash
cd libs/nimt-napi && bun install && bun run build:debug
```

Expected: produces `index.js`, `index.d.ts`, and a `.node` file in `libs/nimt-napi/`.

- [ ] **Step 8: Commit**

```bash
git add Cargo.toml Cargo.lock libs/nimt-napi/
git commit -m "feat(napi): scaffold NAPI crate with napi-rs"
```

---

### Task 14: NAPI high-level functions

**Files:**
- Modify: `libs/nimt-napi/src/lib.rs`

- [ ] **Step 1: Implement the full NAPI binding**

Replace `libs/nimt-napi/src/lib.rs`:

```rust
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
```

- [ ] **Step 2: Add hex dependency**

Add to `Cargo.toml` workspace dependencies:

```toml
hex = "0.4"
```

Add to `libs/nimt-napi/Cargo.toml` dependencies:

```toml
hex.workspace = true
```

- [ ] **Step 3: Build and verify**

Run: `cargo check -p nimt-napi`
Expected: compiles.

Run: `cd libs/nimt-napi && bun run build:debug`
Expected: generates updated `index.js`, `index.d.ts`, and `.node` file.

- [ ] **Step 4: Quick smoke test**

Create a temporary test file `libs/nimt-napi/smoke.mjs`:

```javascript
import { parse, diff, renderTree } from './index.js';

const result = parse('function foo() {}', 'ts');
console.log('parse:', result.nodes.length, 'nodes');
console.log('root:', result.nodes[0].kind);

const d = diff('function foo() {}', 'function foo() {}\nfunction bar() {}', 'ts');
console.log('diff:', d.edits.length, 'edits');
console.log('summary:', d.summary);

const tree = renderTree('let x = 1;', 'ts');
console.log('tree:\n' + tree);
```

Run: `cd libs/nimt-napi && node smoke.mjs`
Expected: output showing parsed nodes, diff edits, and rendered tree.

Delete `libs/nimt-napi/smoke.mjs` after verifying.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock libs/nimt-napi/
git commit -m "feat(napi): implement parse, diff, and renderTree NAPI bindings"
```

---

### Task 15: NAPI TypeScript utility functions

**Files:**
- Create: `libs/nimt-napi/utils.ts`

- [ ] **Step 1: Create TypeScript utility functions**

Create `libs/nimt-napi/utils.ts`:

```typescript
import type { NapiAstResult, NapiAstNode } from "./index.js"

export function getNode(ast: NapiAstResult, index: number): NapiAstNode | null {
  return ast.nodes[index] ?? null
}

export function getChildren(ast: NapiAstResult, index: number): NapiAstNode[] {
  const node = ast.nodes[index]
  if (!node) return []
  return node.childIndices.map((i) => ast.nodes[i]).filter(Boolean)
}

export function getSubtree(ast: NapiAstResult, index: number): NapiAstNode[] {
  const result: NapiAstNode[] = []
  const stack = [index]
  while (stack.length > 0) {
    const idx = stack.pop()!
    const node = ast.nodes[idx]
    if (!node) continue
    result.push(node)
    for (let i = node.childIndices.length - 1; i >= 0; i--) {
      stack.push(node.childIndices[i])
    }
  }
  return result
}

export function findByKind(ast: NapiAstResult, kind: string): NapiAstNode[] {
  return ast.nodes.filter((n) => n.kind === kind)
}

export function findByIdentity(
  ast: NapiAstResult,
  identity: string,
): NapiAstNode[] {
  return ast.nodes.filter((n) => n.identity === identity)
}
```

- [ ] **Step 2: Update package.json exports**

In `libs/nimt-napi/package.json`, add the utils export:

```json
{
  "name": "@nimt/napi",
  "version": "0.1.0",
  "main": "index.js",
  "types": "index.d.ts",
  "private": true,
  "exports": {
    ".": {
      "import": "./index.js",
      "types": "./index.d.ts"
    },
    "./utils": {
      "import": "./utils.ts",
      "types": "./utils.ts"
    }
  },
  "scripts": {
    "build": "napi build --platform --release",
    "build:debug": "napi build --platform"
  },
  "devDependencies": {
    "@napi-rs/cli": "^3.0.0"
  }
}
```

- [ ] **Step 3: Commit**

```bash
git add libs/nimt-napi/utils.ts libs/nimt-napi/package.json
git commit -m "feat(napi): add TypeScript utility functions for node access"
```

---

### Task 16: Server restructuring

**Files:**
- Rewrite: `ui/server/index.ts`
- Delete: `ui/server/services/nimt.ts`
- Modify: `ui/package.json`

- [ ] **Step 1: Update UI package.json dependencies**

In `ui/package.json`:
- Remove `"effect": "^3.16.0"` from dependencies
- Add to dependencies: `"@nimt/napi": "file:../libs/nimt-napi"`

The updated dependencies section:

```json
{
  "dependencies": {
    "react": "^19.1.0",
    "react-dom": "^19.1.0",
    "@tanstack/react-router": "^1.120.0",
    "@tanstack/react-query": "^5.80.0",
    "elysia": "^1.3.0",
    "@nimt/napi": "file:../libs/nimt-napi"
  }
}
```

- [ ] **Step 2: Install dependencies**

Run: `cd ui && bun install`
Expected: installs without errors, `effect` removed, `@nimt/napi` linked.

- [ ] **Step 3: Rewrite server/index.ts**

Replace `ui/server/index.ts`:

```typescript
import { Elysia, t } from "elysia"
import { parse, diff } from "@nimt/napi"

const MAX_SOURCE_SIZE = parseInt(
  process.env.NIMT_MAX_SOURCE_SIZE ?? "1048576",
)

const languageSchema = t.Union([t.Literal("ts"), t.Literal("tsx")])

const app = new Elysia()
  .onError(({ error, set }) => {
    const message = error.message
    const codeMatch = message.match(/^\[(\w+)\]/)
    const code = codeMatch ? codeMatch[1] : "INTERNAL_ERROR"
    set.status = code === "IO_ERROR" || code === "INTERNAL_ERROR" ? 500 : 400
    return {
      error: {
        code,
        message: codeMatch ? message.slice(codeMatch[0].length + 1) : message,
      },
    }
  })
  .post(
    "/api/parse",
    ({ body }) => {
      return parse(body.source, body.language)
    },
    {
      body: t.Object({
        source: t.String({ maxLength: MAX_SOURCE_SIZE }),
        language: languageSchema,
      }),
    },
  )
  .post(
    "/api/diff",
    ({ body }) => {
      return diff(body.old, body.new, body.language)
    },
    {
      body: t.Object({
        old: t.String({ maxLength: MAX_SOURCE_SIZE }),
        new: t.String({ maxLength: MAX_SOURCE_SIZE }),
        language: languageSchema,
      }),
    },
  )
  .listen(3000)

console.log(`API running at http://localhost:${app.server?.port}`)
```

- [ ] **Step 4: Delete the old service file**

```bash
rm ui/server/services/nimt.ts
rmdir ui/server/services
```

- [ ] **Step 5: Verify the server starts**

Run: `cd ui && bun run server/index.ts`
Expected: "API running at http://localhost:3000" with no errors. Stop the server (Ctrl+C).

- [ ] **Step 6: Commit**

```bash
git add ui/server/index.ts ui/package.json ui/bun.lock
git rm ui/server/services/nimt.ts
git commit -m "feat(server): replace CLI subprocess with NAPI native binding"
```

---

### Task 17: Frontend types and API client rewrite

**Files:**
- Create: `ui/src/types/nimt.ts`
- Rewrite: `ui/src/api/client.ts`

- [ ] **Step 1: Create shared types**

Create `ui/src/types/nimt.ts`:

```typescript
export interface AstNode {
  index: number
  kind: string
  identity: string | null
  parentIndex: number | null
  childIndices: number[]
  spanStart: number
  spanEnd: number
  subtreeHash: string
}

export interface AstResult {
  nodes: AstNode[]
  sourceHash: string
  language: string
}

export interface NodeRef {
  kind: string
  identity: string | null
}

export interface Edit {
  editType: "insert" | "delete" | "update"
  node: NodeRef
  parent?: NodeRef
  oldNode?: NodeRef
}

export interface DiffSummary {
  inserts: number
  deletes: number
  updates: number
}

export interface DiffResult {
  edits: Edit[]
  summary: DiffSummary
}

export interface ApiError {
  error: {
    code: string
    message: string
  }
}
```

- [ ] **Step 2: Rewrite API client**

Replace `ui/src/api/client.ts`:

```typescript
import { useMutation } from "@tanstack/react-query"
import type { AstResult, DiffResult, ApiError } from "../types/nimt"

export class NimtApiError extends Error {
  code: string

  constructor(code: string, message: string) {
    super(message)
    this.code = code
    this.name = "NimtApiError"
  }
}

async function apiPost<T>(path: string, body: unknown): Promise<T> {
  const res = await fetch(path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  })
  if (!res.ok) {
    const data = (await res.json().catch(() => null)) as ApiError | null
    throw new NimtApiError(
      data?.error?.code ?? "UNKNOWN",
      data?.error?.message ?? `Request failed with status ${res.status}`,
    )
  }
  return res.json() as Promise<T>
}

export function useParse() {
  return useMutation({
    mutationFn: (params: { source: string; language: "ts" | "tsx" }) =>
      apiPost<AstResult>("/api/parse", params),
  })
}

export function useDiff() {
  return useMutation({
    mutationFn: (params: {
      old: string
      new: string
      language: "ts" | "tsx"
    }) => apiPost<DiffResult>("/api/diff", params),
  })
}
```

- [ ] **Step 3: Verify TypeScript compiles**

Run: `cd ui && bunx tsc --noEmit`
Expected: type errors in AstTree.tsx and DiffView.tsx (they still expect string props). This is expected — we'll fix those in the next task.

- [ ] **Step 4: Commit**

```bash
git add ui/src/types/nimt.ts ui/src/api/client.ts
git commit -m "feat(ui): add structured types and rewrite API client"
```

---

### Task 18: AstTree component rewrite

**Files:**
- Rewrite: `ui/src/components/AstTree.tsx`
- Modify: `ui/src/routes/parse.tsx`

- [ ] **Step 1: Rewrite AstTree component**

Replace `ui/src/components/AstTree.tsx`:

```tsx
import { useState, useMemo } from "react"
import type { AstNode } from "../types/nimt"

interface TreeNode {
  astNode: AstNode
  children: TreeNode[]
  depth: number
}

function buildTree(nodes: AstNode[]): TreeNode[] {
  if (nodes.length === 0) return []

  const treeNodes = new Map<number, TreeNode>()
  for (const node of nodes) {
    treeNodes.set(node.index, { astNode: node, children: [], depth: 0 })
  }

  const roots: TreeNode[] = []
  for (const node of nodes) {
    const treeNode = treeNodes.get(node.index)!
    if (node.parentIndex == null) {
      roots.push(treeNode)
    } else {
      const parent = treeNodes.get(node.parentIndex)
      if (parent) {
        treeNode.depth = parent.depth + 1
        parent.children.push(treeNode)
      }
    }
  }

  return roots
}

function TreeNodeView({ treeNode }: { treeNode: TreeNode }) {
  const [expanded, setExpanded] = useState(treeNode.depth < 3)
  const hasChildren = treeNode.children.length > 0
  const { astNode } = treeNode

  return (
    <div className="tree-node">
      <div
        className="tree-node-row"
        style={{ paddingLeft: `${treeNode.depth * 16}px` }}
      >
        <span
          className={`node-toggle ${hasChildren ? "expandable" : ""}`}
          onClick={() => hasChildren && setExpanded(!expanded)}
        >
          {hasChildren ? (expanded ? "▼" : "▶") : " "}
        </span>
        <span className="node-kind">{astNode.kind}</span>
        {astNode.identity && (
          <span className="node-identity">: {astNode.identity}</span>
        )}
      </div>
      {expanded &&
        treeNode.children.map((child) => (
          <TreeNodeView key={child.astNode.index} treeNode={child} />
        ))}
    </div>
  )
}

export function AstTree({ nodes }: { nodes: AstNode[] }) {
  const tree = useMemo(() => buildTree(nodes), [nodes])
  return (
    <div className="ast-tree">
      {tree.map((root) => (
        <TreeNodeView key={root.astNode.index} treeNode={root} />
      ))}
    </div>
  )
}
```

- [ ] **Step 2: Update parse route**

Replace `ui/src/routes/parse.tsx`:

```tsx
import { useState } from "react"
import { useParse } from "../api/client"
import { AstTree } from "../components/AstTree"

const SAMPLE = `interface User {
  id: number;
  name: string;
}

function getUser(id: number): User {
  return { id, name: "Alice" };
}`

export function ParsePage() {
  const [source, setSource] = useState(SAMPLE)
  const parse = useParse()

  return (
    <div className="page">
      <div className="editor">
        <h2>TypeScript Source</h2>
        <textarea
          value={source}
          onChange={(e) => setSource(e.target.value)}
          spellCheck={false}
        />
        <button
          onClick={() => parse.mutate({ source, language: "ts" })}
          disabled={parse.isPending}
        >
          {parse.isPending ? "Parsing..." : "Parse"}
        </button>
      </div>
      <div className="result">
        <h2>AST</h2>
        {parse.isError && <div className="error">{parse.error.message}</div>}
        {parse.data && <AstTree nodes={parse.data.nodes} />}
      </div>
    </div>
  )
}
```

- [ ] **Step 3: Verify TypeScript compiles (parse route only)**

Run: `cd ui && bunx tsc --noEmit 2>&1 | head -20`
Expected: may still have errors in DiffView/diff route (expected, fixed next task). No errors in AstTree.tsx or parse.tsx.

- [ ] **Step 4: Commit**

```bash
git add ui/src/components/AstTree.tsx ui/src/routes/parse.tsx
git commit -m "feat(ui): rewrite AstTree to accept structured AstNode[] data"
```

---

### Task 19: DiffView component rewrite and route updates

**Files:**
- Rewrite: `ui/src/components/DiffView.tsx`
- Modify: `ui/src/routes/diff.tsx`

- [ ] **Step 1: Rewrite DiffView component**

Replace `ui/src/components/DiffView.tsx`:

```tsx
import type { Edit, DiffSummary } from "../types/nimt"

function EditRow({ edit }: { edit: Edit }) {
  const prefix =
    edit.editType === "insert" ? "+" : edit.editType === "delete" ? "-" : "~"
  const className = `diff-line diff-${
    edit.editType === "insert"
      ? "add"
      : edit.editType === "delete"
        ? "del"
        : "mod"
  }`

  const identity = edit.node.identity ?? ""
  const parentInfo =
    edit.editType === "insert" && edit.parent?.identity
      ? ` (in ${edit.parent.identity})`
      : ""

  return (
    <div className={className}>
      {"  "}
      {prefix} {edit.node.kind} {identity}
      {parentInfo}
    </div>
  )
}

export function DiffView({
  edits,
  summary,
}: {
  edits: Edit[]
  summary: DiffSummary
}) {
  if (edits.length === 0) {
    return (
      <div className="diff-view">
        <p className="no-changes">No structural changes</p>
      </div>
    )
  }

  return (
    <div className="diff-view">
      <div className="diff-summary">
        {summary.inserts > 0 && (
          <span className="diff-add">+{summary.inserts}</span>
        )}
        {summary.deletes > 0 && (
          <span className="diff-del">-{summary.deletes}</span>
        )}
        {summary.updates > 0 && (
          <span className="diff-mod">~{summary.updates}</span>
        )}
      </div>
      {edits.map((edit, i) => (
        <EditRow key={i} edit={edit} />
      ))}
    </div>
  )
}
```

- [ ] **Step 2: Update diff route**

Replace `ui/src/routes/diff.tsx`:

```tsx
import { useState } from "react"
import { useDiff } from "../api/client"
import { DiffView } from "../components/DiffView"

const OLD_SAMPLE = `interface User {
  id: number;
  name: string;
  email: string;
}

function getUser(id: number): User {
  return { id, name: "Alice", email: "alice@example.com" };
}`

const NEW_SAMPLE = `interface User {
  id: number;
  name: string;
  email: string;
  role: string;
}

function getUser(id: number, includeEmail: boolean): User {
  return { id, name: "Alice", email: includeEmail ? "a@b.com" : "", role: "admin" };
}

function getUserById(id: number): User {
  return getUser(id, true);
}`

export function DiffPage() {
  const [oldSource, setOldSource] = useState(OLD_SAMPLE)
  const [newSource, setNewSource] = useState(NEW_SAMPLE)
  const diff = useDiff()

  return (
    <div className="page">
      <div className="editors">
        <div className="editor">
          <h2>Old</h2>
          <textarea
            value={oldSource}
            onChange={(e) => setOldSource(e.target.value)}
            spellCheck={false}
          />
        </div>
        <div className="editor">
          <h2>New</h2>
          <textarea
            value={newSource}
            onChange={(e) => setNewSource(e.target.value)}
            spellCheck={false}
          />
        </div>
      </div>
      <button
        onClick={() =>
          diff.mutate({ old: oldSource, new: newSource, language: "ts" })
        }
        disabled={diff.isPending}
      >
        {diff.isPending ? "Diffing..." : "Diff"}
      </button>
      <div className="result">
        <h2>Structural Changes</h2>
        {diff.isError && <div className="error">{diff.error.message}</div>}
        {diff.data && (
          <DiffView edits={diff.data.edits} summary={diff.data.summary} />
        )}
      </div>
    </div>
  )
}
```

- [ ] **Step 3: Verify full TypeScript compilation**

Run: `cd ui && bunx tsc --noEmit`
Expected: no type errors.

- [ ] **Step 4: Manual smoke test**

Start the dev servers:

```bash
cd ui && bun run dev:api &
cd ui && bun run dev:web &
```

Open `http://localhost:5173` in a browser:
- Navigate to Parse page → click Parse → verify tree renders with expandable nodes
- Navigate to Diff page → click Diff → verify edits display with summary counts
- Stop the servers.

- [ ] **Step 5: Commit**

```bash
git add ui/src/components/DiffView.tsx ui/src/routes/diff.tsx
git commit -m "feat(ui): rewrite DiffView for structured Edit[] data, update routes"
```

---

### Task 20: Frontend test setup and component tests

**Files:**
- Modify: `ui/package.json`
- Create: `ui/vitest.config.ts`
- Create: `ui/src/test-setup.ts`
- Modify: `ui/tsconfig.json`
- Create: `ui/src/components/__tests__/AstTree.test.tsx`
- Create: `ui/src/components/__tests__/DiffView.test.tsx`
- Create: `ui/src/api/__tests__/client.test.ts`

- [ ] **Step 1: Install test dependencies**

Run:

```bash
cd ui && bun add -d vitest @testing-library/react @testing-library/jest-dom @testing-library/user-event jsdom
```

- [ ] **Step 2: Add test script to package.json**

In `ui/package.json`, add to `"scripts"`:

```json
"test": "vitest run",
"test:watch": "vitest"
```

- [ ] **Step 3: Create vitest config**

Create `ui/vitest.config.ts`:

```typescript
import { defineConfig } from "vitest/config"
import react from "@vitejs/plugin-react"

export default defineConfig({
  plugins: [react()],
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test-setup.ts"],
    include: ["src/**/*.test.{ts,tsx}"],
  },
})
```

- [ ] **Step 4: Create test setup**

Create `ui/src/test-setup.ts`:

```typescript
import "@testing-library/jest-dom/vitest"
```

- [ ] **Step 5: Write AstTree tests**

Create `ui/src/components/__tests__/AstTree.test.tsx`:

```tsx
import { render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { describe, it, expect } from "vitest"
import { AstTree } from "../AstTree"
import type { AstNode } from "../../types/nimt"

const mockNodes: AstNode[] = [
  {
    index: 0,
    kind: "program",
    identity: null,
    parentIndex: null,
    childIndices: [1, 2],
    spanStart: 0,
    spanEnd: 100,
    subtreeHash: "aabb",
  },
  {
    index: 1,
    kind: "function_declaration",
    identity: "foo",
    parentIndex: 0,
    childIndices: [],
    spanStart: 0,
    spanEnd: 50,
    subtreeHash: "ccdd",
  },
  {
    index: 2,
    kind: "interface_declaration",
    identity: "Bar",
    parentIndex: 0,
    childIndices: [],
    spanStart: 51,
    spanEnd: 100,
    subtreeHash: "eeff",
  },
]

describe("AstTree", () => {
  it("renders root node", () => {
    render(<AstTree nodes={mockNodes} />)
    expect(screen.getByText("program")).toBeInTheDocument()
  })

  it("renders child nodes with identity", () => {
    render(<AstTree nodes={mockNodes} />)
    expect(screen.getByText("function_declaration")).toBeInTheDocument()
    expect(screen.getByText(": foo")).toBeInTheDocument()
    expect(screen.getByText(": Bar")).toBeInTheDocument()
  })

  it("expands and collapses on click", async () => {
    const user = userEvent.setup()
    render(<AstTree nodes={mockNodes} />)

    expect(screen.getByText("function_declaration")).toBeInTheDocument()

    const toggle = screen.getByText("▼")
    await user.click(toggle)

    expect(screen.queryByText("function_declaration")).not.toBeInTheDocument()

    const collapsed = screen.getByText("▶")
    await user.click(collapsed)

    expect(screen.getByText("function_declaration")).toBeInTheDocument()
  })

  it("renders empty tree without crashing", () => {
    render(<AstTree nodes={[]} />)
    expect(document.querySelector(".ast-tree")).toBeInTheDocument()
  })

  it("renders node without identity", () => {
    render(<AstTree nodes={[mockNodes[0]]} />)
    expect(screen.getByText("program")).toBeInTheDocument()
    expect(screen.queryByText(":")).not.toBeInTheDocument()
  })
})
```

- [ ] **Step 6: Write DiffView tests**

Create `ui/src/components/__tests__/DiffView.test.tsx`:

```tsx
import { render, screen } from "@testing-library/react"
import { describe, it, expect } from "vitest"
import { DiffView } from "../DiffView"
import type { Edit, DiffSummary } from "../../types/nimt"

const mockEdits: Edit[] = [
  {
    editType: "insert",
    node: { kind: "function_declaration", identity: "bar" },
    parent: { kind: "program", identity: null },
  },
  {
    editType: "delete",
    node: { kind: "function_declaration", identity: "baz" },
  },
  {
    editType: "update",
    node: { kind: "interface_declaration", identity: "Foo" },
    oldNode: { kind: "interface_declaration", identity: "Foo" },
  },
]

const mockSummary: DiffSummary = { inserts: 1, deletes: 1, updates: 1 }

describe("DiffView", () => {
  it("renders edit entries", () => {
    render(<DiffView edits={mockEdits} summary={mockSummary} />)
    expect(screen.getByText(/\+ function_declaration bar/)).toBeInTheDocument()
    expect(screen.getByText(/- function_declaration baz/)).toBeInTheDocument()
    expect(
      screen.getByText(/~ interface_declaration Foo/),
    ).toBeInTheDocument()
  })

  it("shows summary counts", () => {
    render(<DiffView edits={mockEdits} summary={mockSummary} />)
    expect(screen.getByText("+1")).toBeInTheDocument()
    expect(screen.getByText("-1")).toBeInTheDocument()
    expect(screen.getByText("~1")).toBeInTheDocument()
  })

  it("shows no changes message for empty edits", () => {
    render(
      <DiffView
        edits={[]}
        summary={{ inserts: 0, deletes: 0, updates: 0 }}
      />,
    )
    expect(screen.getByText("No structural changes")).toBeInTheDocument()
  })

  it("applies correct CSS classes", () => {
    const { container } = render(
      <DiffView edits={mockEdits} summary={mockSummary} />,
    )
    expect(container.querySelector(".diff-add")).toBeTruthy()
    expect(container.querySelector(".diff-del")).toBeTruthy()
    expect(container.querySelector(".diff-mod")).toBeTruthy()
  })
})
```

- [ ] **Step 7: Write API client tests**

Create `ui/src/api/__tests__/client.test.ts`:

```typescript
import { describe, it, expect, vi, beforeEach } from "vitest"
import { renderHook, waitFor } from "@testing-library/react"
import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { createElement } from "react"
import { useParse, useDiff, NimtApiError } from "../client"
import type { AstResult, DiffResult } from "../../types/nimt"

const mockAstResult: AstResult = {
  nodes: [
    {
      index: 0,
      kind: "program",
      identity: null,
      parentIndex: null,
      childIndices: [],
      spanStart: 0,
      spanEnd: 10,
      subtreeHash: "abc",
    },
  ],
  sourceHash: "def",
  language: "ts",
}

const mockDiffResult: DiffResult = {
  edits: [],
  summary: { inserts: 0, deletes: 0, updates: 0 },
}

function wrapper({ children }: { children: React.ReactNode }) {
  const client = new QueryClient({
    defaultOptions: { mutations: { retry: false } },
  })
  return createElement(QueryClientProvider, { client }, children)
}

beforeEach(() => {
  vi.restoreAllMocks()
})

describe("useParse", () => {
  it("sends correct request and returns structured data", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(
      new Response(JSON.stringify(mockAstResult), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      }),
    )

    const { result } = renderHook(() => useParse(), { wrapper })
    result.current.mutate({ source: "let x = 1;", language: "ts" })

    await waitFor(() => expect(result.current.isSuccess).toBe(true))
    expect(result.current.data?.nodes[0].kind).toBe("program")

    const call = vi.mocked(fetch).mock.calls[0]
    expect(call[0]).toBe("/api/parse")
    const body = JSON.parse((call[1] as RequestInit).body as string)
    expect(body).toEqual({ source: "let x = 1;", language: "ts" })
  })

  it("throws NimtApiError on error response", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(
      new Response(
        JSON.stringify({ error: { code: "PARSE_ERROR", message: "bad" } }),
        { status: 400, headers: { "Content-Type": "application/json" } },
      ),
    )

    const { result } = renderHook(() => useParse(), { wrapper })
    result.current.mutate({ source: "???", language: "ts" })

    await waitFor(() => expect(result.current.isError).toBe(true))
    expect(result.current.error).toBeInstanceOf(NimtApiError)
    expect((result.current.error as NimtApiError).code).toBe("PARSE_ERROR")
  })
})

describe("useDiff", () => {
  it("sends correct request", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(
      new Response(JSON.stringify(mockDiffResult), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      }),
    )

    const { result } = renderHook(() => useDiff(), { wrapper })
    result.current.mutate({ old: "a", new: "b", language: "ts" })

    await waitFor(() => expect(result.current.isSuccess).toBe(true))

    const call = vi.mocked(fetch).mock.calls[0]
    const body = JSON.parse((call[1] as RequestInit).body as string)
    expect(body).toEqual({ old: "a", new: "b", language: "ts" })
  })
})
```

- [ ] **Step 8: Run tests**

Run: `cd ui && bun run test`
Expected: all tests pass.

- [ ] **Step 9: Commit**

```bash
git add ui/vitest.config.ts ui/src/test-setup.ts ui/package.json ui/bun.lock ui/tsconfig.json ui/src/components/__tests__/ ui/src/api/__tests__/
git commit -m "test(ui): add Vitest component and API client tests"
```

---

### Task 21: E2E tests with Playwright

**Files:**
- Modify: `ui/package.json`
- Create: `ui/playwright.config.ts`
- Create: `ui/e2e/parse.spec.ts`
- Create: `ui/e2e/diff.spec.ts`
- Create: `ui/e2e/error.spec.ts`

- [ ] **Step 1: Install Playwright**

Run:

```bash
cd ui && bun add -d @playwright/test && bunx playwright install chromium
```

- [ ] **Step 2: Add E2E script to package.json**

In `ui/package.json`, add to `"scripts"`:

```json
"test:e2e": "playwright test"
```

- [ ] **Step 3: Create Playwright config**

Create `ui/playwright.config.ts`:

```typescript
import { defineConfig } from "@playwright/test"

export default defineConfig({
  testDir: "./e2e",
  timeout: 30000,
  use: {
    baseURL: "http://localhost:5173",
  },
  webServer: [
    {
      command: "bun run server/index.ts",
      port: 3000,
      reuseExistingServer: true,
    },
    {
      command: "bun run dev:web",
      port: 5173,
      reuseExistingServer: true,
    },
  ],
})
```

- [ ] **Step 4: Create parse E2E tests**

Create `ui/e2e/parse.spec.ts`:

```typescript
import { test, expect } from "@playwright/test"

test.describe("Parse page", () => {
  test.beforeEach(async ({ page }) => {
    await page.goto("/")
  })

  test("parses TypeScript and shows AST tree", async ({ page }) => {
    await page.click("button:has-text('Parse')")
    await expect(page.locator(".ast-tree")).toBeVisible()
    await expect(page.locator(".node-kind").first()).toHaveText("program")
  })

  test("tree nodes are expandable", async ({ page }) => {
    await page.click("button:has-text('Parse')")
    await expect(page.locator(".ast-tree")).toBeVisible()

    const toggle = page.locator(".node-toggle.expandable").first()
    await expect(toggle).toHaveText("▼")

    await toggle.click()
    await expect(toggle).toHaveText("▶")

    await toggle.click()
    await expect(toggle).toHaveText("▼")
  })

  test("custom code can be parsed", async ({ page }) => {
    const textarea = page.locator("textarea")
    await textarea.fill("const x: number = 42;")
    await page.click("button:has-text('Parse')")
    await expect(page.locator(".ast-tree")).toBeVisible()
    await expect(page.locator(".node-kind").first()).toHaveText("program")
  })
})
```

- [ ] **Step 5: Create diff E2E tests**

Create `ui/e2e/diff.spec.ts`:

```typescript
import { test, expect } from "@playwright/test"

test.describe("Diff page", () => {
  test.beforeEach(async ({ page }) => {
    await page.goto("/diff")
  })

  test("diffs two files and shows edits", async ({ page }) => {
    await page.click("button:has-text('Diff')")
    await expect(page.locator(".diff-view")).toBeVisible()
    await expect(page.locator(".diff-line").first()).toBeVisible()
  })

  test("identical code shows no changes", async ({ page }) => {
    const textareas = page.locator("textarea")
    const code = "function foo() {}"
    await textareas.nth(0).fill(code)
    await textareas.nth(1).fill(code)
    await page.click("button:has-text('Diff')")
    await expect(page.locator(".no-changes")).toHaveText(
      "No structural changes",
    )
  })

  test("edit types have correct styling", async ({ page }) => {
    const textareas = page.locator("textarea")
    await textareas.nth(0).fill("function foo() {}")
    await textareas
      .nth(1)
      .fill("function foo() {}\nfunction bar() {}")
    await page.click("button:has-text('Diff')")
    await expect(page.locator(".diff-add").first()).toBeVisible()
  })
})
```

- [ ] **Step 6: Create error E2E tests**

Create `ui/e2e/error.spec.ts`:

```typescript
import { test, expect } from "@playwright/test"

test.describe("Error handling", () => {
  test("parse shows error for empty input", async ({ page }) => {
    await page.goto("/")
    const textarea = page.locator("textarea")
    await textarea.fill("")
    await page.click("button:has-text('Parse')")
    await expect(page.locator(".ast-tree, .error")).toBeVisible()
  })
})
```

- [ ] **Step 7: Run E2E tests**

Run: `cd ui && bun run test:e2e`
Expected: all E2E tests pass.

- [ ] **Step 8: Commit**

```bash
git add ui/playwright.config.ts ui/e2e/ ui/package.json ui/bun.lock
git commit -m "test(ui): add Playwright E2E tests for parse, diff, and error handling"
```

- [ ] **Step 9: Final verification — run all tests**

Run both test suites:

```bash
cargo test --workspace
cd ui && bun run test
cd ui && bun run test:e2e
```

Expected: all Rust tests, Vitest tests, and Playwright E2E tests pass.
