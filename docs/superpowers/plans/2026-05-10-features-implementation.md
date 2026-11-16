# Features Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add source-mapped diffs with span highlighting, AST search, native git integration via git2, and multi-file project diffs.

**Architecture:** Tasks 1-3 enrich the diff pipeline with source spans (Rust → NAPI → UI). Task 4-5 add an AST search module to nimt-core and a CLI subcommand. Tasks 6-7 add git2 integration in nimt-cli (not nimt-core, to avoid pulling libgit2 into NAPI). Task 8 adds multi-file project diffs using the git module.

**Tech Stack:** Rust (nimt-core, nimt-diff, nimt-cli), git2 (libgit2 bindings), TypeScript (React, Vitest), napi-rs

---

## Task 1: Add Spans to NodeRef

Add `span_start` and `span_end` fields to `NodeRef` so that every edit carries the byte range of the affected source region.

**Files:**
- Modify: `libs/nimt-diff/src/diff.rs`
- Modify: `libs/nimt-diff/tests/diff_test.rs`
- Possibly update: `libs/nimt-diff/tests/snapshots/`

- [ ] **Step 1: Write tests for span fields on NodeRef**

Add to `libs/nimt-diff/tests/diff_test.rs`:

```rust
#[test]
fn insert_edit_has_nonzero_span() {
    let old_source = "function foo() {}";
    let new_source = "function foo() {}\nfunction bar() {}";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    let insert = result.edits.iter().find(|e| matches!(e, Edit::Insert { node, .. } if node.identity.as_deref() == Some("bar"))).unwrap();
    if let Edit::Insert { node, .. } = insert {
        assert!(node.span_end > node.span_start, "insert span should be nonzero");
    }
}

#[test]
fn delete_edit_has_nonzero_span() {
    let old_source = "function foo() {}\nfunction bar() {}";
    let new_source = "function foo() {}";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    let delete = result.edits.iter().find(|e| matches!(e, Edit::Delete { node } if node.identity.as_deref() == Some("bar"))).unwrap();
    if let Edit::Delete { node } = delete {
        assert!(node.span_end > node.span_start, "delete span should be nonzero");
    }
}

#[test]
fn update_edit_has_spans_on_both_refs() {
    let old_source = "function greet() { return 'hello'; }";
    let new_source = "function greet() { return 'goodbye'; }";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    let update = result.edits.iter().find(|e| matches!(e, Edit::Update { node, .. } if node.identity.as_deref() == Some("greet"))).unwrap();
    if let Edit::Update { node, old: old_ref } = update {
        assert!(node.span_end > node.span_start);
        assert!(old_ref.span_end > old_ref.span_start);
    }
}
```

- [ ] **Step 2: Run tests to confirm they fail**

Run: `cargo test -p nimt-diff --test diff_test -- span 2>&1 | head -10`
Expected: Compilation error — `NodeRef` has no field `span_start`.

- [ ] **Step 3: Add span fields to NodeRef and update node_ref()**

In `libs/nimt-diff/src/diff.rs`, update `NodeRef`:

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct NodeRef {
    pub kind: String,
    pub identity: Option<String>,
    pub span_start: u32,
    pub span_end: u32,
}
```

Update `node_ref()`:

```rust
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
```

Update the `NodeRef` in the `diff()` function for the empty-old-tree case:

```rust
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
```

Update the `Display` impl to show byte spans:

```rust
impl std::fmt::Display for Edit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Edit::Insert { parent, node } => {
                write!(f, "  + {} {}", node.kind, node.identity.as_deref().unwrap_or(""))?;
                if let Some(name) = &parent.identity {
                    write!(f, " (in {name})")?;
                }
                write!(f, " [{}..{}]", node.span_start, node.span_end)
            }
            Edit::Delete { node } => {
                write!(f, "  - {} {} [{}..{}]", node.kind, node.identity.as_deref().unwrap_or(""), node.span_start, node.span_end)
            }
            Edit::Update { node, .. } => {
                write!(f, "  ~ {} {} [{}..{}]", node.kind, node.identity.as_deref().unwrap_or(""), node.span_start, node.span_end)
            }
        }
    }
}
```

Also update the `diff_display_format` test in diff_test.rs to construct `NodeRef` with spans:

```rust
#[test]
fn diff_display_format() {
    let insert = Edit::Insert {
        parent: nimt_diff::NodeRef {
            kind: "program".into(),
            identity: None,
            span_start: 0,
            span_end: 100,
        },
        node: nimt_diff::NodeRef {
            kind: "function_declaration".into(),
            identity: Some("foo".into()),
            span_start: 10,
            span_end: 50,
        },
    };
    let display = format!("{insert}");
    assert!(display.contains("+"));
    assert!(display.contains("function_declaration"));
    assert!(display.contains("foo"));
    assert!(display.contains("[10..50]"));
}
```

- [ ] **Step 4: Run tests and update snapshots**

Run: `cargo test -p nimt-diff --test diff_test`

The `diff_fixtures_produces_edits` snapshot will change because `NodeRef` now has span fields. Accept: `cargo insta test -p nimt-diff --review && cargo insta accept`

- [ ] **Step 5: Run full test suite**

Run: `cargo test --workspace`
Expected: All tests pass.

- [ ] **Step 6: Commit**

```bash
git add libs/nimt-diff/
git commit -m "feat(diff): add span_start/span_end to NodeRef for source-mapped diffs"
```

---

## Task 2: Source-Mapped Spans in NAPI and TS Types

Expose the new span fields through the NAPI layer and update the TypeScript type definitions.

**Files:**
- Modify: `libs/nimt-napi/src/lib.rs`
- Modify: `ui/src/types/nimt.ts`
- Modify: `ui/src/__tests__/napi-contract.test.ts`

- [ ] **Step 1: Add spans to NapiNodeRef and update edit_to_napi**

In `libs/nimt-napi/src/lib.rs`, update `NapiNodeRef`:

```rust
#[napi(object)]
pub struct NapiNodeRef {
    pub kind: String,
    pub identity: Option<String>,
    pub span_start: u32,
    pub span_end: u32,
}
```

Update `edit_to_napi` — every place that creates a `NapiNodeRef` needs the span fields. For example the Insert arm:

```rust
nimt_diff::Edit::Insert { parent, node } => NapiEdit {
    edit_type: "insert".to_string(),
    node: NapiNodeRef {
        kind: node.kind.clone(),
        identity: node.identity.clone(),
        span_start: node.span_start,
        span_end: node.span_end,
    },
    parent: Some(NapiNodeRef {
        kind: parent.kind.clone(),
        identity: parent.identity.clone(),
        span_start: parent.span_start,
        span_end: parent.span_end,
    }),
    old_node: None,
},
```

Apply the same pattern to the `Delete` and `Update` arms.

- [ ] **Step 2: Update TS types**

In `ui/src/types/nimt.ts`, update `NodeRef`:

```typescript
export interface NodeRef {
  kind: string
  identity: string | null
  spanStart: number
  spanEnd: number
}
```

- [ ] **Step 3: Add NAPI contract test for spans**

Add to `ui/src/__tests__/napi-contract.test.ts` in the "NAPI diff contract" describe block:

```typescript
it("edit node refs include span information", () => {
  const result = diff(
    "function foo() {}",
    "function foo() {}\nfunction bar() {}",
    "ts",
  )
  const insert = result.edits.find((e: any) => e.editType === "insert")
  expect(insert).toBeDefined()
  expect(insert!.node).toHaveProperty("spanStart")
  expect(insert!.node).toHaveProperty("spanEnd")
  expect(insert!.node.spanEnd).toBeGreaterThan(insert!.node.spanStart)
})
```

- [ ] **Step 4: Build NAPI and run tests**

Run: `cd libs/nimt-napi && napi build --release && cd ../../ui && bunx vitest run`
Expected: All tests pass including the new span test.

- [ ] **Step 5: Commit**

```bash
git add libs/nimt-napi/src/lib.rs ui/src/types/nimt.ts ui/src/__tests__/napi-contract.test.ts
git commit -m "feat(napi): expose span_start/span_end in edit node refs"
```

---

## Task 3: Source-Highlighted DiffView

Replace the text-only edit list with a source-highlighting diff view that shows the actual code with colored spans. Supports side-by-side and unified modes with a toggle.

**Files:**
- Create: `ui/src/components/SourceDiffView.tsx`
- Modify: `ui/src/routes/diff.tsx`
- Modify: `ui/src/styles.css`

- [ ] **Step 1: Create the SourceDiffView component**

Create `ui/src/components/SourceDiffView.tsx`:

```tsx
import { useState } from "react"
import type { Edit, DiffSummary } from "../types/nimt"

type ViewMode = "side-by-side" | "unified"

interface Span {
  start: number
  end: number
  type: "add" | "del" | "mod"
}

function buildSpans(edits: Edit[], side: "old" | "new"): Span[] {
  const spans: Span[] = []
  for (const edit of edits) {
    if (edit.editType === "insert" && side === "new") {
      spans.push({ start: edit.node.spanStart, end: edit.node.spanEnd, type: "add" })
    } else if (edit.editType === "delete" && side === "old") {
      spans.push({ start: edit.node.spanStart, end: edit.node.spanEnd, type: "del" })
    } else if (edit.editType === "update") {
      if (side === "new") {
        spans.push({ start: edit.node.spanStart, end: edit.node.spanEnd, type: "mod" })
      } else if (side === "old" && edit.oldNode) {
        spans.push({ start: edit.oldNode.spanStart, end: edit.oldNode.spanEnd, type: "mod" })
      }
    }
  }
  return spans.sort((a, b) => a.start - b.start)
}

function HighlightedSource({ source, spans }: { source: string; spans: Span[] }) {
  const parts: { text: string; className?: string }[] = []
  let pos = 0
  for (const span of spans) {
    if (span.start > pos) {
      parts.push({ text: source.slice(pos, span.start) })
    }
    parts.push({
      text: source.slice(span.start, span.end),
      className: `highlight-${span.type}`,
    })
    pos = Math.max(pos, span.end)
  }
  if (pos < source.length) {
    parts.push({ text: source.slice(pos) })
  }

  return (
    <pre className="source-panel">
      <code>
        {parts.map((part, i) =>
          part.className ? (
            <mark key={i} className={part.className}>{part.text}</mark>
          ) : (
            <span key={i}>{part.text}</span>
          ),
        )}
      </code>
    </pre>
  )
}

function SideBySide({ oldSource, newSource, edits }: { oldSource: string; newSource: string; edits: Edit[] }) {
  const oldSpans = buildSpans(edits, "old")
  const newSpans = buildSpans(edits, "new")

  return (
    <div className="source-diff-panels">
      <div className="source-diff-panel">
        <h3>Old</h3>
        <HighlightedSource source={oldSource} spans={oldSpans} />
      </div>
      <div className="source-diff-panel">
        <h3>New</h3>
        <HighlightedSource source={newSource} spans={newSpans} />
      </div>
    </div>
  )
}

function Unified({ oldSource, newSource, edits }: { oldSource: string; newSource: string; edits: Edit[] }) {
  const newSpans = buildSpans(edits, "new")
  const oldDelSpans = buildSpans(edits, "old").filter((s) => s.type === "del")

  return (
    <div className="source-diff-unified">
      <HighlightedSource source={newSource} spans={newSpans} />
      {oldDelSpans.length > 0 && (
        <details className="deleted-source">
          <summary>{oldDelSpans.length} deletion(s) from old source</summary>
          <HighlightedSource source={oldSource} spans={oldDelSpans} />
        </details>
      )}
    </div>
  )
}

export function SourceDiffView({
  oldSource,
  newSource,
  edits,
  summary,
}: {
  oldSource: string
  newSource: string
  edits: Edit[]
  summary: DiffSummary
}) {
  const [mode, setMode] = useState<ViewMode>("side-by-side")

  if (edits.length === 0) {
    return (
      <div className="diff-view">
        <p className="no-changes">No structural changes</p>
      </div>
    )
  }

  return (
    <div className="source-diff-view">
      <div className="diff-toolbar">
        <div className="diff-summary">
          {summary.inserts > 0 && <span className="diff-add">+{summary.inserts}</span>}
          {summary.deletes > 0 && <span className="diff-del">-{summary.deletes}</span>}
          {summary.updates > 0 && <span className="diff-mod">~{summary.updates}</span>}
        </div>
        <div className="view-toggle">
          <button
            className={mode === "side-by-side" ? "active" : ""}
            onClick={() => setMode("side-by-side")}
          >
            Side by Side
          </button>
          <button
            className={mode === "unified" ? "active" : ""}
            onClick={() => setMode("unified")}
          >
            Unified
          </button>
        </div>
      </div>
      {mode === "side-by-side" ? (
        <SideBySide oldSource={oldSource} newSource={newSource} edits={edits} />
      ) : (
        <Unified oldSource={oldSource} newSource={newSource} edits={edits} />
      )}
    </div>
  )
}
```

- [ ] **Step 2: Update DiffPage to use SourceDiffView**

In `ui/src/routes/diff.tsx`, replace `DiffView` with `SourceDiffView`, passing the source strings:

```tsx
import { useState } from "react"
import { useDiff } from "../api/client"
import { SourceDiffView } from "../components/SourceDiffView"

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
          <SourceDiffView
            oldSource={oldSource}
            newSource={newSource}
            edits={diff.data.edits}
            summary={diff.data.summary}
          />
        )}
      </div>
    </div>
  )
}
```

- [ ] **Step 3: Add CSS for source diff views**

Append to `ui/src/styles.css`:

```css
.source-diff-view {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 6px;
  overflow: hidden;
}

.diff-toolbar {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 8px 12px;
  border-bottom: 1px solid var(--border);
}

.view-toggle {
  display: flex;
  gap: 4px;
}

.view-toggle button {
  padding: 4px 12px;
  font-size: 12px;
  background: transparent;
  color: var(--text-dim);
  border: 1px solid var(--border);
  border-radius: 4px;
}

.view-toggle button.active {
  background: var(--accent);
  color: #000;
  border-color: var(--accent);
}

.source-diff-panels {
  display: grid;
  grid-template-columns: 1fr 1fr;
}

.source-diff-panel {
  padding: 12px;
  border-right: 1px solid var(--border);
}

.source-diff-panel:last-child {
  border-right: none;
}

.source-diff-panel h3 {
  font-size: 11px;
  text-transform: uppercase;
  color: var(--text-dim);
  margin-bottom: 8px;
}

.source-panel {
  font-family: "JetBrains Mono", "Fira Code", monospace;
  font-size: 13px;
  line-height: 1.6;
  white-space: pre-wrap;
  word-break: break-all;
  margin: 0;
}

.source-diff-unified {
  padding: 12px;
}

.highlight-add {
  background: rgba(102, 187, 106, 0.2);
  border-radius: 2px;
}

.highlight-del {
  background: rgba(239, 83, 80, 0.2);
  text-decoration: line-through;
  border-radius: 2px;
}

.highlight-mod {
  background: rgba(255, 167, 38, 0.2);
  border-radius: 2px;
}

.deleted-source {
  margin-top: 12px;
  padding-top: 12px;
  border-top: 1px solid var(--border);
}

.deleted-source summary {
  color: var(--text-dim);
  cursor: pointer;
  font-size: 12px;
}
```

- [ ] **Step 4: Run UI tests**

Run: `cd ui && bunx vitest run`
Expected: All tests pass. The existing `DiffView.test.tsx` tests the old component which is still present but no longer used by the route.

- [ ] **Step 5: Commit**

```bash
git add ui/src/components/SourceDiffView.tsx ui/src/routes/diff.tsx ui/src/styles.css
git commit -m "feat(ui): add source-highlighted diff view with side-by-side and unified modes"
```

---

## Task 4: AST Search Module

Add a search module to nimt-core that finds nodes matching kind and/or identity filters.

**Files:**
- Create: `libs/nimt-core/src/search.rs`
- Modify: `libs/nimt-core/src/lib.rs`
- Create: `libs/nimt-core/tests/search_test.rs`

- [ ] **Step 1: Write search tests**

Create `libs/nimt-core/tests/search_test.rs`:

```rust
use nimt_core::Language;
use nimt_core::parser::parse;
use nimt_core::search::{search, SearchQuery};

#[test]
fn search_by_kind_finds_functions() {
    let ast = parse("function foo() {}\nfunction bar() {}", Language::TypeScript).unwrap();
    let matches = search(&ast, &SearchQuery { kind: Some("function_declaration".into()), identity: None });
    assert_eq!(matches.len(), 2);
    let names: Vec<_> = matches.iter().filter_map(|m| m.identity.as_deref()).collect();
    assert!(names.contains(&"foo"));
    assert!(names.contains(&"bar"));
}

#[test]
fn search_by_identity_finds_matching() {
    let ast = parse("function getUser() {}\nfunction getRole() {}", Language::TypeScript).unwrap();
    let matches = search(&ast, &SearchQuery { kind: None, identity: Some("User".into()) });
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].identity.as_deref(), Some("getUser"));
}

#[test]
fn search_with_both_filters_uses_and() {
    let ast = parse("interface User {}\nfunction User() {}", Language::TypeScript).unwrap();
    let matches = search(&ast, &SearchQuery {
        kind: Some("interface_declaration".into()),
        identity: Some("User".into()),
    });
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].kind, "interface_declaration");
}

#[test]
fn search_no_filters_returns_all_nodes() {
    let ast = parse("let x = 1;", Language::TypeScript).unwrap();
    let matches = search(&ast, &SearchQuery { kind: None, identity: None });
    assert_eq!(matches.len(), ast.nodes.len());
}

#[test]
fn search_no_matches_returns_empty() {
    let ast = parse("let x = 1;", Language::TypeScript).unwrap();
    let matches = search(&ast, &SearchQuery { kind: Some("class_declaration".into()), identity: None });
    assert!(matches.is_empty());
}

#[test]
fn search_matches_include_span_and_depth() {
    let ast = parse("function hello() {}", Language::TypeScript).unwrap();
    let matches = search(&ast, &SearchQuery { kind: Some("function_declaration".into()), identity: None });
    assert_eq!(matches.len(), 1);
    assert!(matches[0].span_end > matches[0].span_start);
    assert!(matches[0].depth > 0);
}

#[test]
fn search_identity_is_substring_match() {
    let ast = parse("function getUserById() {}", Language::TypeScript).unwrap();
    let matches = search(&ast, &SearchQuery { kind: None, identity: Some("User".into()) });
    assert!(matches.iter().any(|m| m.identity.as_deref() == Some("getUserById")));
}
```

- [ ] **Step 2: Run tests to confirm they fail**

Run: `cargo test -p nimt-core --test search_test 2>&1 | head -10`
Expected: Compilation error — `nimt_core::search` does not exist.

- [ ] **Step 3: Implement the search module**

Create `libs/nimt-core/src/search.rs`:

```rust
use crate::format::AstFile;

pub struct SearchQuery {
    pub kind: Option<String>,
    pub identity: Option<String>,
}

pub struct SearchMatch {
    pub kind: String,
    pub identity: Option<String>,
    pub span_start: u32,
    pub span_end: u32,
    pub depth: usize,
}

pub fn search(ast: &AstFile, query: &SearchQuery) -> Vec<SearchMatch> {
    if ast.nodes.is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    search_node(ast, 0, 0, query, &mut matches);
    matches
}

fn search_node(
    ast: &AstFile,
    idx: u32,
    depth: usize,
    query: &SearchQuery,
    matches: &mut Vec<SearchMatch>,
) {
    let Some(node) = ast.node(idx) else { return };
    let kind = ast.kind_str(node).unwrap_or("unknown");
    let identity = ast.identity_str(node);

    let kind_match = query.kind.as_ref().map_or(true, |k| k == kind);
    let identity_match = query
        .identity
        .as_ref()
        .map_or(true, |q| identity.map_or(false, |id| id.contains(q.as_str())));

    if kind_match && identity_match {
        matches.push(SearchMatch {
            kind: kind.to_string(),
            identity: identity.map(|s| s.to_string()),
            span_start: node.span_start,
            span_end: node.span_end,
            depth,
        });
    }

    for child_idx in ast.children(idx) {
        search_node(ast, child_idx, depth + 1, query, matches);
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
pub mod search;

pub use error::Error;
pub use language::Language;
pub type Result<T> = std::result::Result<T, Error>;
```

- [ ] **Step 4: Run search tests**

Run: `cargo test -p nimt-core --test search_test`
Expected: All 7 tests pass.

- [ ] **Step 5: Run full test suite**

Run: `cargo test --workspace`
Expected: All tests pass.

- [ ] **Step 6: Commit**

```bash
git add libs/nimt-core/src/search.rs libs/nimt-core/src/lib.rs libs/nimt-core/tests/search_test.rs
git commit -m "feat(core): add AST search module with kind and identity filters"
```

---

## Task 5: Search CLI Subcommand

Add `nimt search` to the CLI with `--kind` and `--identity` filters.

**Files:**
- Modify: `libs/nimt-cli/src/main.rs`
- Modify: `libs/nimt-cli/tests/cli_test.rs`

- [ ] **Step 1: Add the search subcommand to clap**

In `libs/nimt-cli/src/main.rs`, add to the `cli()` function after the `print` subcommand:

```rust
.subcommand(
    Command::new("search")
        .about("Search AST for matching nodes")
        .arg(Arg::new("input").required(true).help("File to search (.ts or .ast)"))
        .arg(Arg::new("kind").short('k').long("kind").help("Filter by node kind"))
        .arg(Arg::new("identity").short('i').long("identity").help("Filter by identity (substring match)")),
)
```

Add the match arm in `main()`:

```rust
Some(("search", sub)) => cmd_search(sub),
```

Add the handler:

```rust
fn cmd_search(matches: &ArgMatches) -> Result<()> {
    let input = PathBuf::from(matches.get_one::<String>("input").unwrap());
    let ast = load_ast(&input)?;

    let query = nimt_core::search::SearchQuery {
        kind: matches.get_one::<String>("kind").cloned(),
        identity: matches.get_one::<String>("identity").cloned(),
    };

    let results = nimt_core::search::search(&ast, &query);

    if results.is_empty() {
        println!("No matches");
    } else {
        for m in &results {
            let id = m.identity.as_deref().unwrap_or("");
            println!("{}: {} [{}..{}]", m.kind, id, m.span_start, m.span_end);
        }
        println!("\n{} match(es)", results.len());
    }

    Ok(())
}
```

- [ ] **Step 2: Add CLI integration tests**

Add to `libs/nimt-cli/tests/cli_test.rs`:

```rust
#[test]
fn search_by_kind() {
    nimt()
        .args(["search", "--kind", "function_declaration", &fixture_path("sample.ts")])
        .assert()
        .success()
        .stdout(predicate::str::contains("function_declaration"))
        .stdout(predicate::str::contains("match"));
}

#[test]
fn search_by_identity() {
    nimt()
        .args(["search", "--identity", "User", &fixture_path("sample.ts")])
        .assert()
        .success()
        .stdout(predicate::str::contains("User"));
}

#[test]
fn search_no_matches() {
    nimt()
        .args(["search", "--kind", "class_declaration", &fixture_path("sample.ts")])
        .assert()
        .success()
        .stdout(predicate::str::contains("No matches"));
}
```

Note: check how `fixture_path` is defined in the existing test file. It likely returns the path to `fixtures/sample.ts`. If not defined, use the full path: `"../../fixtures/sample.ts"` or whatever pattern the existing tests use.

- [ ] **Step 3: Run CLI tests**

Run: `cargo test -p nimt-cli --test cli_test`
Expected: All tests pass including the 3 new search tests.

- [ ] **Step 4: Commit**

```bash
git add libs/nimt-cli/src/main.rs libs/nimt-cli/tests/cli_test.rs
git commit -m "feat(cli): add search subcommand with --kind and --identity filters"
```

---

## Task 6: Git Module

Add native git integration using `git2` to resolve file contents at git revisions.

**Files:**
- Modify: `Cargo.toml` (add git2 workspace dep)
- Modify: `libs/nimt-cli/Cargo.toml` (add git2 dep)
- Create: `libs/nimt-cli/src/git.rs`

- [ ] **Step 1: Add git2 dependency**

In root `Cargo.toml`, add to `[workspace.dependencies]`:

```toml
git2 = "0.19"
```

In `libs/nimt-cli/Cargo.toml`, add to `[dependencies]`:

```toml
git2.workspace = true
```

- [ ] **Step 2: Create the git module**

Create `libs/nimt-cli/src/git.rs`:

```rust
use std::path::Path;

use anyhow::{Context, Result, bail};
use git2::Repository;

pub fn discover_repo() -> Result<Repository> {
    Repository::discover(".").context("not a git repository (or any parent)")
}

pub fn resolve_file(repo: &Repository, rev: &str, path: &Path) -> Result<String> {
    let obj = repo
        .revparse_single(rev)
        .with_context(|| format!("revision '{rev}' not found"))?;
    let commit = obj
        .peel_to_commit()
        .with_context(|| format!("'{rev}' is not a commit"))?;
    let tree = commit.tree().context("cannot read tree")?;
    let entry = tree
        .get_path(path)
        .with_context(|| format!("'{}' not found at '{rev}'", path.display()))?;
    let blob = entry
        .to_object(repo)
        .context("cannot read object")?
        .into_blob()
        .map_err(|_| anyhow::anyhow!("'{}' is not a file", path.display()))?;
    let content = std::str::from_utf8(blob.content())
        .with_context(|| format!("'{}' is not valid UTF-8", path.display()))?;
    Ok(content.to_string())
}

pub fn changed_files(repo: &Repository, old_rev: &str, new_rev: &str) -> Result<Vec<std::path::PathBuf>> {
    let old_obj = repo.revparse_single(old_rev)
        .with_context(|| format!("revision '{old_rev}' not found"))?;
    let new_obj = repo.revparse_single(new_rev)
        .with_context(|| format!("revision '{new_rev}' not found"))?;

    let old_tree = old_obj.peel_to_commit()?.tree()?;
    let new_tree = new_obj.peel_to_commit()?.tree()?;

    let diff = repo.diff_tree_to_tree(Some(&old_tree), Some(&new_tree), None)?;

    let mut paths = Vec::new();
    for delta in diff.deltas() {
        if let Some(path) = delta.new_file().path() {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if ext == "ts" || ext == "tsx" {
                paths.push(path.to_path_buf());
            }
        }
    }

    Ok(paths)
}

pub fn parse_ref_path(arg: &str) -> Option<(&str, &str)> {
    if let Some(colon_pos) = arg.find(':') {
        let rev = &arg[..colon_pos];
        let path = &arg[colon_pos + 1..];
        if !rev.is_empty() && !path.is_empty() && !Path::new(arg).exists() {
            return Some((rev, path));
        }
    }
    None
}
```

- [ ] **Step 3: Run cargo check**

Run: `cargo check -p nimt-cli`
Expected: Compiles successfully.

- [ ] **Step 4: Commit**

```bash
git add Cargo.toml libs/nimt-cli/Cargo.toml libs/nimt-cli/src/git.rs
git commit -m "feat(cli): add git module with file resolution and change detection via git2"
```

---

## Task 7: Git-Aware CLI Diff

Enhance the `nimt diff` command to accept `ref:path` arguments for comparing files across git revisions.

**Files:**
- Modify: `libs/nimt-cli/src/main.rs`
- Modify: `libs/nimt-cli/tests/cli_test.rs`

- [ ] **Step 1: Update cmd_diff to handle ref:path syntax**

In `libs/nimt-cli/src/main.rs`, add `mod git;` at the top, then replace `cmd_diff`:

```rust
fn cmd_diff(matches: &ArgMatches) -> Result<()> {
    let old_arg = matches.get_one::<String>("old").unwrap();
    let new_arg = matches.get_one::<String>("new").unwrap();

    let (old_ast, new_ast) = if let (Some((old_rev, old_path)), Some((new_rev, new_path))) =
        (git::parse_ref_path(old_arg), git::parse_ref_path(new_arg))
    {
        let repo = git::discover_repo()?;
        let old_source = git::resolve_file(&repo, old_rev, std::path::Path::new(old_path))?;
        let new_source = git::resolve_file(&repo, new_rev, std::path::Path::new(new_path))?;
        let lang = nimt_core::Language::from_extension(std::path::Path::new(old_path));
        let old = nimt_core::parser::parse(&old_source, lang)
            .with_context(|| format!("parsing {old_rev}:{old_path}"))?;
        let new = nimt_core::parser::parse(&new_source, lang)
            .with_context(|| format!("parsing {new_rev}:{new_path}"))?;
        (old, new)
    } else {
        let old_path = PathBuf::from(old_arg);
        let new_path = PathBuf::from(new_arg);
        (load_ast(&old_path)?, load_ast(&new_path)?)
    };

    let result = nimt_diff::diff(&old_ast, &new_ast);

    if result.edits.is_empty() {
        println!("No structural changes");
    } else {
        for edit in &result.edits {
            println!("{edit}");
        }
    }

    Ok(())
}
```

- [ ] **Step 2: Add CLI tests for git diff (if in a git repo)**

Add to `libs/nimt-cli/tests/cli_test.rs`:

```rust
#[test]
fn diff_with_invalid_ref_shows_error() {
    nimt()
        .args(["diff", "nonexistent_ref:src/foo.ts", "HEAD:src/foo.ts"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not found"));
}
```

- [ ] **Step 3: Run tests**

Run: `cargo test -p nimt-cli --test cli_test`
Expected: All tests pass.

- [ ] **Step 4: Commit**

```bash
git add libs/nimt-cli/src/main.rs libs/nimt-cli/tests/cli_test.rs
git commit -m "feat(cli): support ref:path syntax in nimt diff for git-aware diffs"
```

---

## Task 8: Multi-File Project Diff

Add `nimt diff ref1..ref2` to diff all changed TypeScript files between two git revisions.

**Files:**
- Modify: `libs/nimt-cli/src/main.rs`
- Modify: `libs/nimt-cli/tests/cli_test.rs`

- [ ] **Step 1: Detect ref1..ref2 syntax and implement project diff**

In `libs/nimt-cli/src/main.rs`, update `cmd_diff` to also handle the `ref1..ref2` format. Replace the function:

```rust
fn cmd_diff(matches: &ArgMatches) -> Result<()> {
    let old_arg = matches.get_one::<String>("old").unwrap();
    let new_arg_opt = matches.get_one::<String>("new");

    if let Some(dots_pos) = old_arg.find("..") {
        let old_rev = &old_arg[..dots_pos];
        let new_rev = &old_arg[dots_pos + 2..];
        if !old_rev.is_empty() && !new_rev.is_empty() {
            return cmd_diff_refs(old_rev, new_rev);
        }
    }

    let new_arg = new_arg_opt.with_context(|| "missing <new> argument")?;

    if let (Some((old_rev, old_path)), Some((new_rev, new_path))) =
        (git::parse_ref_path(old_arg), git::parse_ref_path(new_arg))
    {
        let repo = git::discover_repo()?;
        let old_source = git::resolve_file(&repo, old_rev, std::path::Path::new(old_path))?;
        let new_source = git::resolve_file(&repo, new_rev, std::path::Path::new(new_path))?;
        let lang = nimt_core::Language::from_extension(std::path::Path::new(old_path));
        let old_ast = nimt_core::parser::parse(&old_source, lang)
            .with_context(|| format!("parsing {old_rev}:{old_path}"))?;
        let new_ast = nimt_core::parser::parse(&new_source, lang)
            .with_context(|| format!("parsing {new_rev}:{new_path}"))?;
        diff_and_print(&old_ast, &new_ast);
    } else {
        let old_path = PathBuf::from(old_arg);
        let new_path = PathBuf::from(new_arg);
        let old_ast = load_ast(&old_path)?;
        let new_ast = load_ast(&new_path)?;
        diff_and_print(&old_ast, &new_ast);
    }

    Ok(())
}

fn diff_and_print(old_ast: &nimt_core::format::AstFile, new_ast: &nimt_core::format::AstFile) {
    let result = nimt_diff::diff(old_ast, new_ast);
    if result.edits.is_empty() {
        println!("No structural changes");
    } else {
        for edit in &result.edits {
            println!("{edit}");
        }
    }
}

fn cmd_diff_refs(old_rev: &str, new_rev: &str) -> Result<()> {
    let repo = git::discover_repo()?;
    let changed = git::changed_files(&repo, old_rev, new_rev)?;

    if changed.is_empty() {
        println!("No TypeScript files changed between {old_rev} and {new_rev}");
        return Ok(());
    }

    let mut total_edits = 0;
    let mut files_with_changes = 0;

    for path in &changed {
        let old_source = git::resolve_file(&repo, old_rev, path).unwrap_or_default();
        let new_source = git::resolve_file(&repo, new_rev, path).unwrap_or_default();

        let lang = nimt_core::Language::from_extension(path);

        let old_ast = if old_source.is_empty() {
            nimt_core::format::AstFile::new(lang.id(), [0u8; 32])
        } else {
            nimt_core::parser::parse(&old_source, lang)
                .with_context(|| format!("parsing {old_rev}:{}", path.display()))?
        };

        let new_ast = if new_source.is_empty() {
            nimt_core::format::AstFile::new(lang.id(), [0u8; 32])
        } else {
            nimt_core::parser::parse(&new_source, lang)
                .with_context(|| format!("parsing {new_rev}:{}", path.display()))?
        };

        let result = nimt_diff::diff(&old_ast, &new_ast);

        if !result.edits.is_empty() {
            files_with_changes += 1;
            println!("{}:", path.display());
            for edit in &result.edits {
                println!("{edit}");
            }
            total_edits += result.edits.len();
            println!();
        }
    }

    println!(
        "{files_with_changes} file(s) changed, {total_edits} edit(s)"
    );

    Ok(())
}
```

Also update the clap definition for `diff` to make `new` optional (since `ref1..ref2` is a single argument):

```rust
.subcommand(
    Command::new("diff")
        .about("Structural diff between two files or git revisions")
        .arg(Arg::new("old").required(true).help("Old file, ref:path, or ref1..ref2"))
        .arg(Arg::new("new").help("New file or ref:path")),
)
```

- [ ] **Step 2: Add CLI test for multi-file diff**

Add to `libs/nimt-cli/tests/cli_test.rs`:

```rust
#[test]
fn diff_ref_range_with_invalid_ref_shows_error() {
    nimt()
        .args(["diff", "nonexistent..alsononexistent"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not found"));
}
```

- [ ] **Step 3: Run tests**

Run: `cargo test -p nimt-cli --test cli_test`
Expected: All tests pass.

- [ ] **Step 4: Run full workspace tests**

Run: `cargo test --workspace`
Expected: All tests pass.

- [ ] **Step 5: Commit**

```bash
git add libs/nimt-cli/src/main.rs libs/nimt-cli/tests/cli_test.rs
git commit -m "feat(cli): add multi-file project diff with ref1..ref2 syntax

Diffs all changed .ts/.tsx files between two git revisions, grouped
by file path with a summary of total edits."
```
