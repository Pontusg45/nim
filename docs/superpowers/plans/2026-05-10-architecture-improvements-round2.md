# Architecture Improvements Round 2 — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Eliminate the NULL_INDEX sentinel from the public API, make diff matching O(n) per level, extract a reusable load pipeline, add NAPI integration tests, and make parser identity extraction testable.

**Architecture:** Five independent improvements. Task 1 adds typed `Option<u32>` accessors to `Node`, hiding the sentinel behind methods. Task 2 replaces the O(n²) diff child-matching loop with a HashMap lookup. Task 3 extracts the CLI's `load_ast` into a library module. Task 4 adds TypeScript-level tests for the NAPI serialization contract. Task 5 extracts the identity extraction heuristic into a standalone testable function.

**Tech Stack:** Rust (nimt-core, nimt-diff, nimt-cli, nimt-napi), TypeScript (Vitest), tree-sitter, napi-rs

---

## Task 1: Typed Accessors for NULL_INDEX Sentinel Fields

The `NULL_INDEX` sentinel (`u32::MAX`) is used for four semantically different things and leaks into every consumer. This task adds `Option<u32>`-returning accessor methods to `Node`, then migrates all consumers to use them — concentrating the sentinel check in one place.

**Files:**
- Modify: `libs/nimt-core/src/format.rs` (add methods to `Node`, update `ChildIter`, `AstFile::children`, `AstFile::identity_str`, `AstFile::validate`)
- Modify: `libs/nimt-core/src/parser.rs` (update `compute_hashes`)
- Modify: `libs/nimt-napi/src/lib.rs` (update `ast_to_napi`)
- Modify: `libs/nimt-core/tests/bounds_test.rs` (add accessor tests)

- [ ] **Step 1: Write tests for the new accessor methods**

Add to `libs/nimt-core/tests/bounds_test.rs`:

```rust
#[test]
fn parent_idx_returns_none_for_root() {
    let ast = sample_ast();
    assert_eq!(ast.nodes[0].parent_idx(), None);
}

#[test]
fn parent_idx_returns_some_for_child() {
    let ast = sample_ast();
    assert_eq!(ast.nodes[1].parent_idx(), Some(0));
}

#[test]
fn first_child_idx_returns_none_for_leaf() {
    let ast = sample_ast();
    assert_eq!(ast.nodes[1].first_child_idx(), None);
}

#[test]
fn first_child_idx_returns_some_for_parent() {
    let ast = sample_ast();
    assert_eq!(ast.nodes[0].first_child_idx(), Some(1));
}

#[test]
fn next_sibling_idx_returns_none_when_last() {
    let ast = sample_ast();
    assert_eq!(ast.nodes[1].next_sibling_idx(), None);
}

#[test]
fn identity_idx_returns_none_for_no_identity() {
    let ast = sample_ast();
    assert_eq!(ast.nodes[0].identity_idx(), None);
}

#[test]
fn identity_idx_returns_some_when_present() {
    let ast = sample_ast();
    assert!(ast.nodes[1].identity_idx().is_some());
}
```

- [ ] **Step 2: Run tests to confirm they fail**

Run: `cargo test -p nimt-core --test bounds_test -- parent_idx 2>&1 | head -10`
Expected: Compilation error — `parent_idx` method does not exist.

- [ ] **Step 3: Add accessor methods to Node**

In `libs/nimt-core/src/format.rs`, add this `impl` block after the existing `Node` impl (after `read_from`):

```rust
impl Node {
    pub fn parent_idx(&self) -> Option<u32> {
        if self.parent == NULL_INDEX { None } else { Some(self.parent) }
    }

    pub fn first_child_idx(&self) -> Option<u32> {
        if self.first_child == NULL_INDEX { None } else { Some(self.first_child) }
    }

    pub fn next_sibling_idx(&self) -> Option<u32> {
        if self.next_sibling == NULL_INDEX { None } else { Some(self.next_sibling) }
    }

    pub fn identity_idx(&self) -> Option<u32> {
        if self.identity == NULL_INDEX { None } else { Some(self.identity) }
    }
}
```

- [ ] **Step 4: Run accessor tests to confirm they pass**

Run: `cargo test -p nimt-core --test bounds_test`
Expected: All tests pass including the 7 new ones.

- [ ] **Step 5: Update ChildIter to use accessors**

In `libs/nimt-core/src/format.rs`, replace the `ChildIter` struct and its `Iterator` impl:

```rust
pub struct ChildIter<'a> {
    ast: &'a AstFile,
    next: Option<u32>,
}

impl<'a> Iterator for ChildIter<'a> {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        let idx = self.next?;
        self.next = self.ast.nodes.get(idx as usize).and_then(|n| n.next_sibling_idx());
        Some(idx)
    }
}
```

Update `AstFile::children` to use the accessor:

```rust
pub fn children(&self, idx: u32) -> ChildIter<'_> {
    let first = self.nodes.get(idx as usize).and_then(|n| n.first_child_idx());
    ChildIter {
        ast: self,
        next: first,
    }
}
```

- [ ] **Step 6: Update identity_str to use accessor**

In `libs/nimt-core/src/format.rs`, replace `identity_str`:

```rust
pub fn identity_str(&self, node: &Node) -> Option<&str> {
    node.identity_idx().and_then(|id| self.strings.get(id))
}
```

- [ ] **Step 7: Update validate to use accessors**

In `libs/nimt-core/src/format.rs`, replace the validate method body:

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
        if let Some(id) = node.identity_idx() {
            if id >= string_count {
                return Err(crate::Error::Validation(format!(
                    "node {i}: identity index {id} out of bounds (max {})",
                    string_count.saturating_sub(1)
                )));
            }
        }
        if let Some(p) = node.parent_idx() {
            if p >= node_count {
                return Err(crate::Error::Validation(format!(
                    "node {i}: parent index {p} out of bounds (max {})",
                    node_count.saturating_sub(1)
                )));
            }
        }
        if let Some(fc) = node.first_child_idx() {
            if fc >= node_count {
                return Err(crate::Error::Validation(format!(
                    "node {i}: first_child index {fc} out of bounds (max {})",
                    node_count.saturating_sub(1)
                )));
            }
        }
        if let Some(ns) = node.next_sibling_idx() {
            if ns >= node_count {
                return Err(crate::Error::Validation(format!(
                    "node {i}: next_sibling index {ns} out of bounds (max {})",
                    node_count.saturating_sub(1)
                )));
            }
        }
    }
    Ok(())
}
```

- [ ] **Step 8: Update parser compute_hashes to use accessors**

In `libs/nimt-core/src/parser.rs`, replace `compute_hashes`:

```rust
fn compute_hashes(ast: &mut AstFile) {
    for i in (0..ast.nodes.len()).rev() {
        let mut child_hashes = Vec::new();
        let mut child_idx = ast.nodes[i].first_child_idx();
        while let Some(idx) = child_idx {
            child_hashes.push(ast.nodes[idx as usize].subtree_hash);
            child_idx = ast.nodes[idx as usize].next_sibling_idx();
        }
        let node = &ast.nodes[i];
        let identity_bytes = node.identity_idx()
            .and_then(|id| ast.strings.get(id))
            .map(|s| s.as_bytes())
            .unwrap_or(b"");
        ast.nodes[i].subtree_hash =
            format::compute_subtree_hash(node.kind, identity_bytes, &child_hashes);
    }
}
```

- [ ] **Step 9: Update NAPI ast_to_napi to use accessor**

In `libs/nimt-napi/src/lib.rs`, in the `ast_to_napi` function, replace the parent_index mapping:

```rust
parent_index: node.parent_idx(),
```

This replaces: `parent_index: if node.parent == NULL_INDEX { None } else { Some(node.parent) }`

- [ ] **Step 10: Run the full test suite**

Run: `cargo test --workspace`
Expected: All tests pass.

- [ ] **Step 11: Commit**

```bash
git add libs/nimt-core/src/format.rs libs/nimt-core/src/parser.rs libs/nimt-napi/src/lib.rs libs/nimt-core/tests/bounds_test.rs
git commit -m "refactor: add typed Option<u32> accessors to Node, hide NULL_INDEX sentinel

parent_idx(), first_child_idx(), next_sibling_idx(), and identity_idx()
return Option<u32> instead of raw u32 with sentinel. All consumers
migrated to use the accessors."
```

---

## Task 2: HashMap-Based Diff Child Matching

The current diff algorithm matches children with a nested loop — for each old child, scan all new children for a `(kind, identity)` match. This is O(n²) per tree level. This task builds a HashMap of new children keyed by `(kind, identity)` for O(1) lookup.

**Files:**
- Modify: `libs/nimt-diff/src/diff.rs`
- Modify: `libs/nimt-diff/tests/diff_test.rs`
- Possibly update: `libs/nimt-diff/tests/snapshots/`

- [ ] **Step 1: Write test for many-children performance scenario**

Add to `libs/nimt-diff/tests/diff_test.rs`:

```rust
#[test]
fn diff_many_functions_detects_insert_at_end() {
    let mut old_funcs: Vec<String> = (0..50)
        .map(|i| format!("function f{i}() {{}}"))
        .collect();
    let old_source = old_funcs.join("\n");

    let mut new_funcs = old_funcs.clone();
    new_funcs.push("function f50() {}".to_string());
    let new_source = new_funcs.join("\n");

    let old = parse(&old_source, Language::TypeScript).unwrap();
    let new = parse(&new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);

    assert!(result.edits.iter().any(|e| matches!(
        e,
        Edit::Insert { node, .. } if node.identity.as_deref() == Some("f50")
    )));
    let delete_count = result.edits.iter().filter(|e| matches!(e, Edit::Delete { .. })).count();
    assert_eq!(delete_count, 0, "no functions should be deleted");
}

#[test]
fn diff_many_functions_detects_delete_in_middle() {
    let old_funcs: Vec<String> = (0..50)
        .map(|i| format!("function f{i}() {{}}"))
        .collect();
    let old_source = old_funcs.join("\n");

    let new_funcs: Vec<String> = (0..50)
        .filter(|i| *i != 25)
        .map(|i| format!("function f{i}() {{}}"))
        .collect();
    let new_source = new_funcs.join("\n");

    let old = parse(&old_source, Language::TypeScript).unwrap();
    let new = parse(&new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);

    assert!(result.edits.iter().any(|e| matches!(
        e,
        Edit::Delete { node } if node.identity.as_deref() == Some("f25")
    )));
    let insert_count = result.edits.iter().filter(|e| matches!(e, Edit::Insert { .. })).count();
    assert_eq!(insert_count, 0, "no functions should be inserted");
}

#[test]
fn diff_unnamed_nodes_match_positionally() {
    let old_source = "function foo(a: number, b: string) {}";
    let new_source = "function foo(a: number, b: string, c: boolean) {}";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    assert!(result.edits.iter().any(|e| matches!(e, Edit::Insert { .. })));
    let delete_count = result.edits.iter().filter(|e| matches!(e, Edit::Delete { .. })).count();
    assert_eq!(delete_count, 0, "existing params should not be deleted");
}
```

- [ ] **Step 2: Run tests to confirm they pass with current implementation**

Run: `cargo test -p nimt-diff --test diff_test -- diff_many`
Expected: Tests should pass (current O(n²) algorithm produces correct results, just slowly).

- [ ] **Step 3: Replace the matching loop with HashMap lookup**

In `libs/nimt-diff/src/diff.rs`, add `use std::collections::HashMap;` at the top, then replace the `diff_nodes` function:

```rust
fn diff_nodes(old: &AstFile, old_idx: u32, new: &AstFile, new_idx: u32, edits: &mut Vec<Edit>) {
    let (Some(old_node), Some(new_node)) = (old.node(old_idx), new.node(new_idx)) else {
        return;
    };

    if old_node.subtree_hash == new_node.subtree_hash {
        return;
    }

    let old_children: Vec<u32> = old.children(old_idx).collect();
    let new_children: Vec<u32> = new.children(new_idx).collect();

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
```

- [ ] **Step 4: Run all diff tests**

Run: `cargo test -p nimt-diff --test diff_test`
Expected: All tests pass. The snapshot test may need updating if edit ordering changed — review with `cargo insta review`.

- [ ] **Step 5: Update snapshot if needed**

If the `diff_fixtures_produces_edits` snapshot test fails due to different edit ordering:

Run: `cargo insta test -p nimt-diff --review`
Accept: `cargo insta accept`

The edit ordering may differ slightly (HashMap iteration vs linear scan), but the set of edits should be equivalent.

- [ ] **Step 6: Run the full test suite**

Run: `cargo test --workspace`
Expected: All tests pass.

- [ ] **Step 7: Commit**

```bash
git add libs/nimt-diff/src/diff.rs libs/nimt-diff/tests/diff_test.rs libs/nimt-diff/tests/snapshots/
git commit -m "perf: use HashMap for O(n) diff child matching instead of O(n²) linear scan

Builds a (kind, identity) -> Vec<index> lookup for new children before
the matching loop. Lookup is now O(1) per old child instead of O(n)."
```

---

## Task 3: Extract Load Pipeline into nimt-core

The CLI's `load_ast` function handles format detection (`.ts` vs `.ast`), file I/O, and parsing/deserialization. This logic is useful for any consumer but is trapped in the CLI binary. NAPI reimplements the "source → AST" part independently. This task extracts a `load` module into nimt-core.

**Files:**
- Create: `libs/nimt-core/src/load.rs`
- Modify: `libs/nimt-core/src/lib.rs`
- Modify: `libs/nimt-cli/src/main.rs`
- Create: `libs/nimt-core/tests/load_test.rs`

- [ ] **Step 1: Write tests for the load module**

Create `libs/nimt-core/tests/load_test.rs`:

```rust
use nimt_core::Language;
use nimt_core::load::{load_ast, SourceFormat};

#[test]
fn load_from_source_string() {
    let source = "function hello() {}";
    let mut reader = source.as_bytes();
    let ast = load_ast(&mut reader, SourceFormat::Source(Language::TypeScript)).unwrap();
    assert!(!ast.nodes.is_empty());
}

#[test]
fn load_from_ast_binary() {
    let source = include_str!("../../../fixtures/sample.ts");
    let original = nimt_core::parser::parse(source, Language::TypeScript).unwrap();

    let mut buf = Vec::new();
    original.write_to(&mut buf).unwrap();

    let mut reader = buf.as_slice();
    let restored = load_ast(&mut reader, SourceFormat::AstBinary).unwrap();
    assert_eq!(original.nodes.len(), restored.nodes.len());
}

#[test]
fn load_source_empty() {
    let source = "";
    let mut reader = source.as_bytes();
    let ast = load_ast(&mut reader, SourceFormat::Source(Language::TypeScript)).unwrap();
    assert!(!ast.nodes.is_empty());
}

#[test]
fn load_ast_binary_invalid() {
    let garbage = b"not a valid ast file";
    let mut reader = garbage.as_slice();
    let result = load_ast(&mut reader, SourceFormat::AstBinary);
    assert!(result.is_err());
}
```

- [ ] **Step 2: Run tests to confirm they fail**

Run: `cargo test -p nimt-core --test load_test 2>&1 | head -10`
Expected: Compilation error — `nimt_core::load` does not exist.

- [ ] **Step 3: Implement the load module**

Create `libs/nimt-core/src/load.rs`:

```rust
use std::io::Read;

use crate::format::AstFile;
use crate::{Language, parser};

pub enum SourceFormat {
    Source(Language),
    AstBinary,
}

pub fn load_ast<R: Read>(reader: &mut R, format: SourceFormat) -> crate::Result<AstFile> {
    match format {
        SourceFormat::AstBinary => AstFile::read_from(reader),
        SourceFormat::Source(lang) => {
            let mut source = String::new();
            reader.read_to_string(&mut source)?;
            parser::parse(&source, lang)
        }
    }
}
```

Update `libs/nimt-core/src/lib.rs`:

```rust
pub mod error;
pub mod format;
pub mod language;
pub mod load;
pub mod parser;
pub mod render;

pub use error::Error;
pub use language::Language;
pub type Result<T> = std::result::Result<T, Error>;
```

- [ ] **Step 4: Run load tests to confirm they pass**

Run: `cargo test -p nimt-core --test load_test`
Expected: All 4 tests pass.

- [ ] **Step 5: Update CLI to use the load module**

In `libs/nimt-cli/src/main.rs`, replace the `load_ast` function:

```rust
fn load_ast(path: &std::path::Path) -> Result<nimt_core::format::AstFile> {
    let format = if path.extension().is_some_and(|e| e == "ast") {
        nimt_core::load::SourceFormat::AstBinary
    } else {
        nimt_core::load::SourceFormat::Source(nimt_core::Language::from_extension(path))
    };
    let mut file =
        fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    nimt_core::load::load_ast(&mut file, format)
        .with_context(|| format!("loading {}", path.display()))
}
```

Note: also change the parameter type from `&PathBuf` to `&std::path::Path` (fixes a Clippy lint from the round-1 review).

- [ ] **Step 6: Run the full test suite**

Run: `cargo test --workspace`
Expected: All tests pass including CLI integration tests.

- [ ] **Step 7: Commit**

```bash
git add libs/nimt-core/src/load.rs libs/nimt-core/src/lib.rs libs/nimt-core/tests/load_test.rs libs/nimt-cli/src/main.rs
git commit -m "refactor: extract load_ast pipeline into nimt-core::load module

Any consumer (CLI, NAPI, future language server) can now use
load_ast(reader, format) to load an AstFile from any Read source."
```

---

## Task 4: NAPI Integration Tests

The NAPI layer has zero direct tests — serialization regressions are only caught if the UI happens to break. This task adds TypeScript tests that import `@nimt/napi` directly and verify the output structure matches the contract defined in `ui/src/types/nimt.ts`.

**Files:**
- Create: `ui/src/__tests__/napi-contract.test.ts`

- [ ] **Step 1: Verify the NAPI module is importable in tests**

Run: `cd ui && node -e "const n = require('@nimt/napi'); console.log(Object.keys(n))"`
Expected: `['parse', 'diff', 'renderTree']` or similar. If this fails, the NAPI module needs to be built first with `cd libs/nimt-napi && napi build --release`.

- [ ] **Step 2: Write NAPI contract tests**

Create `ui/src/__tests__/napi-contract.test.ts`:

```typescript
import { describe, it, expect } from "vitest"
import { parse, diff, renderTree } from "@nimt/napi"

describe("NAPI parse contract", () => {
  it("returns nodes array with expected shape", () => {
    const result = parse("function hello() {}", "ts")
    expect(result).toHaveProperty("nodes")
    expect(result).toHaveProperty("sourceHash")
    expect(result).toHaveProperty("language", "ts")
    expect(Array.isArray(result.nodes)).toBe(true)
    expect(result.nodes.length).toBeGreaterThan(0)
  })

  it("each node has required fields", () => {
    const result = parse("function hello() {}", "ts")
    const node = result.nodes[0]
    expect(node).toHaveProperty("index")
    expect(node).toHaveProperty("kind")
    expect(node).toHaveProperty("spanStart")
    expect(node).toHaveProperty("spanEnd")
    expect(node).toHaveProperty("subtreeHash")
    expect(typeof node.index).toBe("number")
    expect(typeof node.kind).toBe("string")
  })

  it("root node has no parent", () => {
    const result = parse("function hello() {}", "ts")
    expect(result.nodes[0].parentIndex).toBeNull()
  })

  it("child nodes reference valid parent", () => {
    const result = parse("function hello() {}", "ts")
    const children = result.nodes.filter((n: any) => n.parentIndex !== null)
    for (const child of children) {
      expect(child.parentIndex).toBeGreaterThanOrEqual(0)
      expect(child.parentIndex).toBeLessThan(result.nodes.length)
    }
  })

  it("extracts function identity", () => {
    const result = parse("function greet() {}", "ts")
    const greetNode = result.nodes.find((n: any) => n.identity === "greet")
    expect(greetNode).toBeDefined()
    expect(greetNode!.kind).toBe("function_declaration")
  })

  it("rejects unsupported language", () => {
    expect(() => parse("x = 1", "python" as any)).toThrow()
  })

  it("handles TSX content", () => {
    const result = parse("const App = () => <div>Hello</div>", "tsx")
    expect(result.language).toBe("tsx")
    expect(result.nodes.length).toBeGreaterThan(0)
  })
})

describe("NAPI diff contract", () => {
  it("returns edits and summary", () => {
    const result = diff(
      "function foo() {}",
      "function foo() {}\nfunction bar() {}",
      "ts",
    )
    expect(result).toHaveProperty("edits")
    expect(result).toHaveProperty("summary")
    expect(Array.isArray(result.edits)).toBe(true)
  })

  it("each edit has required fields", () => {
    const result = diff(
      "function foo() {}",
      "function bar() {}",
      "ts",
    )
    expect(result.edits.length).toBeGreaterThan(0)
    const edit = result.edits[0]
    expect(edit).toHaveProperty("editType")
    expect(edit).toHaveProperty("node")
    expect(edit.node).toHaveProperty("kind")
    expect(["insert", "delete", "update"]).toContain(edit.editType)
  })

  it("summary counts match edit counts", () => {
    const result = diff(
      "function foo() {}",
      "function foo() {}\nfunction bar() {}",
      "ts",
    )
    const inserts = result.edits.filter((e: any) => e.editType === "insert").length
    const deletes = result.edits.filter((e: any) => e.editType === "delete").length
    const updates = result.edits.filter((e: any) => e.editType === "update").length
    expect(result.summary.inserts).toBe(inserts)
    expect(result.summary.deletes).toBe(deletes)
    expect(result.summary.updates).toBe(updates)
  })

  it("identical source produces no edits", () => {
    const source = "function foo() {}"
    const result = diff(source, source, "ts")
    expect(result.edits).toHaveLength(0)
    expect(result.summary.inserts).toBe(0)
    expect(result.summary.deletes).toBe(0)
    expect(result.summary.updates).toBe(0)
  })

  it("modified function produces update edit", () => {
    const result = diff(
      "function greet() { return 'hello'; }",
      "function greet() { return 'goodbye'; }",
      "ts",
    )
    const updates = result.edits.filter((e: any) => e.editType === "update")
    expect(updates.length).toBeGreaterThan(0)
  })
})

describe("NAPI renderTree contract", () => {
  it("returns a string with tree structure", () => {
    const result = renderTree("function hello() {}", "ts")
    expect(typeof result).toBe("string")
    expect(result).toContain("program")
    expect(result).toContain("function_declaration")
    expect(result).toContain("hello")
  })

  it("empty source returns program node", () => {
    const result = renderTree("", "ts")
    expect(result).toContain("program")
  })
})
```

- [ ] **Step 3: Run the tests**

Run: `cd ui && bunx vitest run src/__tests__/napi-contract.test.ts`
Expected: All tests pass. If any fail, it reveals a serialization contract issue that needs fixing.

- [ ] **Step 4: Run the full UI test suite**

Run: `cd ui && bunx vitest run`
Expected: All tests pass including the new contract tests.

- [ ] **Step 5: Commit**

```bash
git add ui/src/__tests__/napi-contract.test.ts
git commit -m "test: add NAPI integration tests verifying parse/diff/renderTree contracts

Tests the serialization boundary between Rust and JS: node shape,
parent references, identity extraction, edit types, summary counts."
```

---

## Task 5: Extract Parser Identity Extraction into Testable Function

Identity extraction in the parser uses a two-step heuristic (try `"name"` field, fall back to leaf text) that's embedded inline in `build_node`. This makes it impossible to test the heuristic in isolation or to understand what identity a given node kind will get. Extracting it into a named function makes it testable and documents the strategy.

**Files:**
- Modify: `libs/nimt-core/src/parser.rs`
- Create: `libs/nimt-core/tests/identity_test.rs`

- [ ] **Step 1: Write tests for identity extraction**

Create `libs/nimt-core/tests/identity_test.rs`:

```rust
use nimt_core::Language;
use nimt_core::parser::parse;

#[test]
fn function_gets_name_identity() {
    let ast = parse("function hello() {}", Language::TypeScript).unwrap();
    let func = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("function_declaration")
    }).unwrap();
    assert_eq!(ast.identity_str(func), Some("hello"));
}

#[test]
fn interface_gets_name_identity() {
    let ast = parse("interface User { name: string; }", Language::TypeScript).unwrap();
    let iface = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("interface_declaration")
    }).unwrap();
    assert_eq!(ast.identity_str(iface), Some("User"));
}

#[test]
fn variable_declaration_gets_name_identity() {
    let ast = parse("const x = 42;", Language::TypeScript).unwrap();
    let var_decl = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("variable_declarator")
    }).unwrap();
    assert_eq!(ast.identity_str(var_decl), Some("x"));
}

#[test]
fn leaf_node_gets_text_identity() {
    let ast = parse("const x = 42;", Language::TypeScript).unwrap();
    let num_node = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("number") && ast.identity_str(n) == Some("42")
    });
    assert!(num_node.is_some(), "leaf number node should have text as identity");
}

#[test]
fn structural_node_without_name_gets_no_identity() {
    let ast = parse("function hello() { return 1; }", Language::TypeScript).unwrap();
    let block = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("statement_block")
    }).unwrap();
    assert_eq!(ast.identity_str(block), None);
}

#[test]
fn class_gets_name_identity() {
    let ast = parse("class Dog {}", Language::TypeScript).unwrap();
    let class = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("class_declaration")
    }).unwrap();
    assert_eq!(ast.identity_str(class), Some("Dog"));
}

#[test]
fn arrow_function_in_const_gets_variable_name() {
    let ast = parse("const greet = () => {};", Language::TypeScript).unwrap();
    let var_decl = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("variable_declarator")
    }).unwrap();
    assert_eq!(ast.identity_str(var_decl), Some("greet"));
}

#[test]
fn type_alias_gets_name_identity() {
    let ast = parse("type ID = string;", Language::TypeScript).unwrap();
    let alias = ast.nodes.iter().find(|n| {
        ast.kind_str(n) == Some("type_alias_declaration")
    }).unwrap();
    assert_eq!(ast.identity_str(alias), Some("ID"));
}
```

- [ ] **Step 2: Run tests to confirm they pass**

Run: `cargo test -p nimt-core --test identity_test`
Expected: All tests pass (the current heuristic handles these cases). If any fail, they reveal a gap in identity extraction that should be fixed.

- [ ] **Step 3: Extract the identity extraction into a named function**

In `libs/nimt-core/src/parser.rs`, extract the inline identity logic from `build_node` into a separate function:

```rust
fn extract_identity(
    strings: &mut crate::format::StringTable,
    ts_node: &tree_sitter::Node,
    source: &[u8],
) -> u32 {
    if let Some(name_node) = ts_node.child_by_field_name("name") {
        let name = name_node.utf8_text(source).unwrap_or_default();
        return strings.intern(name);
    }
    if ts_node.named_child_count() == 0 {
        let text = ts_node.utf8_text(source).unwrap_or_default();
        return strings.intern(text);
    }
    NULL_INDEX
}
```

Update `build_node` to call it:

```rust
fn build_node(ast: &mut AstFile, ts_node: &tree_sitter::Node, parent: u32, source: &[u8]) -> u32 {
    let kind_id = ast.kind_table.intern(ts_node.kind());
    let identity = extract_identity(&mut ast.strings, ts_node, source);

    let node_idx = ast.nodes.len() as u32;
    ast.nodes.push(Node {
        kind: kind_id,
        flags: 0,
        identity,
        parent,
        first_child: NULL_INDEX,
        next_sibling: NULL_INDEX,
        subtree_hash: 0,
        span_start: ts_node.start_byte() as u32,
        span_end: ts_node.end_byte() as u32,
    });

    let mut prev_child = NULL_INDEX;
    let child_count = ts_node.named_child_count();

    for i in 0..child_count {
        if let Some(child) = ts_node.named_child(i) {
            let child_idx = build_node(ast, &child, node_idx, source);
            if prev_child == NULL_INDEX {
                ast.nodes[node_idx as usize].first_child = child_idx;
            } else {
                ast.nodes[prev_child as usize].next_sibling = child_idx;
            }
            prev_child = child_idx;
        }
    }

    node_idx
}
```

- [ ] **Step 4: Run the full test suite**

Run: `cargo test --workspace`
Expected: All tests pass — behavior-preserving refactor.

- [ ] **Step 5: Commit**

```bash
git add libs/nimt-core/src/parser.rs libs/nimt-core/tests/identity_test.rs
git commit -m "refactor: extract identity extraction into named function with tests

extract_identity() documents the two-step heuristic (name field, then
leaf text). 8 integration tests verify identity extraction for
functions, interfaces, classes, variables, type aliases, and leaf nodes."
```
