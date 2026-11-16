# Architecture Improvements Round 3 — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deduplicate the intern table implementations, unify CLI diff control flow, deepen the search module, and clean up dead/duplicated UI code.

**Architecture:** Task 1 replaces `StringTable` and `KindTable` with a generic `InternTable<ID>` parameterized by ID type. Task 2 extracts a `DiffInput` enum to unify the three diff modes in the CLI. Task 3 adds depth filtering and result limiting to the search module. Task 4 extracts shared UI components and deletes the dead `DiffView`.

**Tech Stack:** Rust (nimt-core, nimt-cli), TypeScript (React, Vitest)

---

## Task 1: Generic InternTable

`StringTable` and `KindTable` share 95% of their logic — both intern strings, maintain a Vec+HashMap, and expose `intern()`/`get()`/`len()`. The only difference is the ID type (`u32` vs `u16`) and the I/O wire format. This task unifies them into `InternTable<ID>`.

**Files:**
- Modify: `libs/nimt-core/src/format.rs`
- Create: `libs/nimt-core/tests/intern_table_test.rs`

- [ ] **Step 1: Write tests for InternTable**

Create `libs/nimt-core/tests/intern_table_test.rs`:

```rust
use nimt_core::format::{StringTable, KindTable};

#[test]
fn string_table_intern_and_get() {
    let mut t = StringTable::new();
    let id = t.intern("hello");
    assert_eq!(t.get(id), Some("hello"));
}

#[test]
fn string_table_deduplicates() {
    let mut t = StringTable::new();
    let a = t.intern("x");
    let b = t.intern("x");
    assert_eq!(a, b);
    assert_eq!(t.len(), 1);
}

#[test]
fn kind_table_intern_and_get() {
    let mut t = KindTable::new();
    let id = t.intern("program");
    assert_eq!(t.get(id), Some("program"));
}

#[test]
fn kind_table_deduplicates() {
    let mut t = KindTable::new();
    let a = t.intern("fn");
    let b = t.intern("fn");
    assert_eq!(a, b);
    assert_eq!(t.len(), 1);
}

#[test]
fn string_table_multiple_entries() {
    let mut t = StringTable::new();
    let a = t.intern("a");
    let b = t.intern("b");
    assert_ne!(a, b);
    assert_eq!(t.len(), 2);
}

#[test]
fn kind_table_out_of_bounds_returns_none() {
    let t = KindTable::new();
    assert_eq!(t.get(0), None);
    assert_eq!(t.get(999), None);
}

#[test]
fn string_table_is_empty_when_new() {
    let t = StringTable::new();
    assert!(t.is_empty());
}
```

- [ ] **Step 2: Run tests to confirm they pass**

Run: `cargo test -p nimt-core --test intern_table_test`
Expected: All tests pass (using the current StringTable/KindTable implementations).

- [ ] **Step 3: Implement the generic InternTable**

In `libs/nimt-core/src/format.rs`, replace both table implementations with a generic one. Add the `InternId` trait and `InternTable<ID>` struct:

```rust
pub trait InternId: Copy + Eq + std::hash::Hash + std::fmt::Debug {
    fn from_index(n: usize) -> Self;
    fn to_index(self) -> usize;
}

impl InternId for u32 {
    fn from_index(n: usize) -> Self { n as u32 }
    fn to_index(self) -> usize { self as usize }
}

impl InternId for u16 {
    fn from_index(n: usize) -> Self { n as u16 }
    fn to_index(self) -> usize { self as usize }
}

#[derive(Debug, Clone)]
pub struct InternTable<ID: InternId> {
    entries: Vec<String>,
    index: HashMap<String, ID>,
}

impl<ID: InternId> Default for InternTable<ID> {
    fn default() -> Self {
        Self { entries: Vec::new(), index: HashMap::new() }
    }
}

impl<ID: InternId> InternTable<ID> {
    pub fn new() -> Self { Self::default() }

    pub fn intern(&mut self, s: &str) -> ID {
        if let Some(&id) = self.index.get(s) {
            return id;
        }
        let id = ID::from_index(self.entries.len());
        self.index.insert(s.to_string(), id);
        self.entries.push(s.to_string());
        id
    }

    pub fn get(&self, id: ID) -> Option<&str> {
        self.entries.get(id.to_index()).map(|s| s.as_str())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
```

Add type aliases so callers don't change:

```rust
pub type StringTable = InternTable<u32>;
pub type KindTable = InternTable<u16>;
```

Keep the I/O methods as inherent impls on the concrete types since the wire format differs:

```rust
impl InternTable<u32> {
    pub fn write_to<W: Write>(&self, w: &mut W) -> std::io::Result<()> {
        w.write_all(&(self.entries.len() as u32).to_le_bytes())?;
        for s in &self.entries {
            let bytes = s.as_bytes();
            w.write_all(&(bytes.len() as u32).to_le_bytes())?;
            w.write_all(bytes)?;
        }
        Ok(())
    }

    pub fn read_from<R: Read>(r: &mut R) -> std::io::Result<Self> {
        let mut buf4 = [0u8; 4];
        r.read_exact(&mut buf4)?;
        let count = u32::from_le_bytes(buf4) as usize;
        let mut table = Self::new();
        for _ in 0..count {
            r.read_exact(&mut buf4)?;
            let len = u32::from_le_bytes(buf4) as usize;
            let mut buf = vec![0u8; len];
            r.read_exact(&mut buf)?;
            let s = String::from_utf8(buf)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            table.intern(&s);
        }
        Ok(table)
    }
}

impl InternTable<u16> {
    pub fn write_to<W: Write>(&self, w: &mut W) -> std::io::Result<()> {
        w.write_all(&(self.entries.len() as u16).to_le_bytes())?;
        for s in &self.entries {
            let bytes = s.as_bytes();
            w.write_all(&(bytes.len() as u16).to_le_bytes())?;
            w.write_all(bytes)?;
        }
        Ok(())
    }

    pub fn read_from<R: Read>(r: &mut R) -> std::io::Result<Self> {
        let mut buf2 = [0u8; 2];
        r.read_exact(&mut buf2)?;
        let count = u16::from_le_bytes(buf2) as usize;
        let mut table = Self::new();
        for _ in 0..count {
            r.read_exact(&mut buf2)?;
            let len = u16::from_le_bytes(buf2) as usize;
            let mut buf = vec![0u8; len];
            r.read_exact(&mut buf)?;
            let s = String::from_utf8(buf)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            table.intern(&s);
        }
        Ok(table)
    }
}
```

Update `AstFile::validate` to use `self.kind_table.len() as u16` instead of `self.kind_table.entries.len() as u16`.

Delete the old standalone `StringTable` and `KindTable` structs and their impl blocks.

- [ ] **Step 4: Run full test suite**

Run: `cargo test --workspace`
Expected: All tests pass — `StringTable` and `KindTable` are type aliases so callers don't change.

- [ ] **Step 5: Commit**

```bash
git add libs/nimt-core/src/format.rs libs/nimt-core/tests/intern_table_test.rs
git commit -m "refactor: unify StringTable and KindTable into generic InternTable<ID>"
```

---

## Task 2: Unify CLI Diff Control Flow

`cmd_diff` handles file-based diffs, `ref:path` git diffs, and delegates `ref1..ref2` to `cmd_diff_refs`. Both functions re-implement the "parse sources → diff → print" pipeline. This task extracts a `DiffInput` enum and a single execution function.

**Files:**
- Modify: `libs/nimt-cli/src/main.rs`

- [ ] **Step 1: Define DiffInput enum and resolve function**

In `libs/nimt-cli/src/main.rs`, add above `cmd_diff`:

```rust
enum DiffInput {
    Files { old: PathBuf, new: PathBuf },
    GitPair { old_rev: String, old_path: String, new_rev: String, new_path: String },
    GitRange { old_rev: String, new_rev: String },
}

fn resolve_diff_input(matches: &ArgMatches) -> Result<DiffInput> {
    let old_arg = matches.get_one::<String>("old").unwrap();
    let new_arg_opt = matches.get_one::<String>("new");

    if let Some(dots_pos) = old_arg.find("..") {
        let old_rev = &old_arg[..dots_pos];
        let new_rev = &old_arg[dots_pos + 2..];
        if !old_rev.is_empty() && !new_rev.is_empty() {
            return Ok(DiffInput::GitRange {
                old_rev: old_rev.to_string(),
                new_rev: new_rev.to_string(),
            });
        }
    }

    let new_arg = new_arg_opt.with_context(|| "missing <new> argument")?;

    if let (Some((old_rev, old_path)), Some((new_rev, new_path))) =
        (git::parse_ref_path(old_arg), git::parse_ref_path(new_arg))
    {
        return Ok(DiffInput::GitPair {
            old_rev: old_rev.to_string(),
            old_path: old_path.to_string(),
            new_rev: new_rev.to_string(),
            new_path: new_path.to_string(),
        });
    }

    Ok(DiffInput::Files {
        old: PathBuf::from(old_arg),
        new: PathBuf::from(new_arg),
    })
}
```

- [ ] **Step 2: Implement execute_diff**

```rust
fn execute_diff(input: DiffInput) -> Result<()> {
    match input {
        DiffInput::Files { old, new } => {
            let old_ast = load_ast(&old)?;
            let new_ast = load_ast(&new)?;
            diff_and_print(&old_ast, &new_ast);
        }
        DiffInput::GitPair { old_rev, old_path, new_rev, new_path } => {
            let repo = git::discover_repo()?;
            let old_source = git::resolve_file(&repo, &old_rev, std::path::Path::new(&old_path))?;
            let new_source = git::resolve_file(&repo, &new_rev, std::path::Path::new(&new_path))?;
            let lang = nimt_core::Language::from_extension(std::path::Path::new(&old_path));
            let old_ast = nimt_core::parser::parse(&old_source, lang)
                .with_context(|| format!("parsing {old_rev}:{old_path}"))?;
            let new_ast = nimt_core::parser::parse(&new_source, lang)
                .with_context(|| format!("parsing {new_rev}:{new_path}"))?;
            diff_and_print(&old_ast, &new_ast);
        }
        DiffInput::GitRange { old_rev, new_rev } => {
            execute_diff_range(&old_rev, &new_rev)?;
        }
    }
    Ok(())
}

fn execute_diff_range(old_rev: &str, new_rev: &str) -> Result<()> {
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

    println!("{files_with_changes} file(s) changed, {total_edits} edit(s)");
    Ok(())
}
```

- [ ] **Step 3: Replace cmd_diff and delete cmd_diff_refs**

Replace the entire `cmd_diff` function with:

```rust
fn cmd_diff(matches: &ArgMatches) -> Result<()> {
    let input = resolve_diff_input(matches)?;
    execute_diff(input)
}
```

Delete the old `cmd_diff_refs` function.

- [ ] **Step 4: Run full test suite**

Run: `cargo test --workspace`
Expected: All tests pass — behavior is identical, just restructured.

- [ ] **Step 5: Commit**

```bash
git add libs/nimt-cli/src/main.rs
git commit -m "refactor(cli): unify diff control flow with DiffInput enum

cmd_diff now parses args into DiffInput and dispatches to execute_diff,
eliminating the duplicated diff pipeline in cmd_diff_refs."
```

---

## Task 3: Deepen Search Module

The search module barely earns its keep — it's a thin filter loop. This task adds `max_depth` and `max_results` to `SearchQuery`, exposes depth in the CLI, and makes the module deeper.

**Files:**
- Modify: `libs/nimt-core/src/search.rs`
- Modify: `libs/nimt-core/tests/search_test.rs`
- Modify: `libs/nimt-cli/src/main.rs`

- [ ] **Step 1: Write tests for new search features**

Add to `libs/nimt-core/tests/search_test.rs`:

```rust
#[test]
fn search_with_max_depth_limits_results() {
    let ast = parse("function foo() { return 1; }", Language::TypeScript).unwrap();
    let shallow = search(&ast, &SearchQuery {
        kind: None,
        identity: None,
        max_depth: Some(1),
        max_results: None,
    });
    let deep = search(&ast, &SearchQuery {
        kind: None,
        identity: None,
        max_depth: None,
        max_results: None,
    });
    assert!(shallow.len() < deep.len(), "max_depth should limit results");
    assert!(shallow.iter().all(|m| m.depth <= 1));
}

#[test]
fn search_with_max_results_limits_count() {
    let source = "function a() {}\nfunction b() {}\nfunction c() {}";
    let ast = parse(source, Language::TypeScript).unwrap();
    let results = search(&ast, &SearchQuery {
        kind: Some("function_declaration".into()),
        identity: None,
        max_depth: None,
        max_results: Some(2),
    });
    assert_eq!(results.len(), 2);
}

#[test]
fn search_max_results_zero_returns_empty() {
    let ast = parse("function foo() {}", Language::TypeScript).unwrap();
    let results = search(&ast, &SearchQuery {
        kind: None,
        identity: None,
        max_depth: None,
        max_results: Some(0),
    });
    assert!(results.is_empty());
}
```

- [ ] **Step 2: Run tests to confirm they fail**

Run: `cargo test -p nimt-core --test search_test -- max_ 2>&1 | head -10`
Expected: Compilation error — `SearchQuery` doesn't have `max_depth` or `max_results` fields.

- [ ] **Step 3: Add new fields to SearchQuery and implement**

Update `libs/nimt-core/src/search.rs`:

```rust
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

    if ast.nodes.is_empty() {
        return matches;
    }

    let max_results = query.max_results.unwrap_or(usize::MAX);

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

        let children: Vec<u32> = ast.children(idx).collect();
        for &child_idx in children.iter().rev() {
            stack.push((child_idx, depth + 1));
        }
    }

    matches
}
```

- [ ] **Step 4: Update existing tests to include new fields**

In `libs/nimt-core/tests/search_test.rs`, update all existing `SearchQuery` constructions to include the new fields:

```rust
SearchQuery { kind: Some("function_declaration".into()), identity: None, max_depth: None, max_results: None }
```

Apply this to all 7 existing tests.

- [ ] **Step 5: Update CLI search to use new fields and show depth**

In `libs/nimt-cli/src/main.rs`, update the `search` subcommand definition to add `--depth` and `--max` flags:

```rust
.subcommand(
    Command::new("search")
        .about("Search AST for matching nodes")
        .arg(Arg::new("input").required(true).help("File to search (.ts or .ast)"))
        .arg(Arg::new("kind").short('k').long("kind").help("Filter by node kind"))
        .arg(Arg::new("identity").short('i').long("identity").help("Filter by identity (substring match)"))
        .arg(Arg::new("depth").short('d').long("depth").help("Maximum tree depth to search"))
        .arg(Arg::new("max").short('n').long("max").help("Maximum number of results")),
)
```

Update `cmd_search`:

```rust
fn cmd_search(matches: &ArgMatches) -> Result<()> {
    let input = PathBuf::from(matches.get_one::<String>("input").unwrap());
    let ast = load_ast(&input)?;
    let query = nimt_core::search::SearchQuery {
        kind: matches.get_one::<String>("kind").cloned(),
        identity: matches.get_one::<String>("identity").cloned(),
        max_depth: matches.get_one::<String>("depth").map(|s| s.parse::<usize>()).transpose()
            .with_context(|| "invalid --depth value")?,
        max_results: matches.get_one::<String>("max").map(|s| s.parse::<usize>()).transpose()
            .with_context(|| "invalid --max value")?,
    };
    let results = nimt_core::search::search(&ast, &query);
    if results.is_empty() {
        println!("No matches");
    } else {
        for m in &results {
            let id = m.identity.as_deref().unwrap_or("");
            let indent = "  ".repeat(m.depth);
            println!("{indent}{}: {} [{}..{}]", m.kind, id, m.span_start, m.span_end);
        }
        println!("\n{} match(es)", results.len());
    }
    Ok(())
}
```

- [ ] **Step 6: Run full test suite**

Run: `cargo test --workspace`
Expected: All tests pass.

- [ ] **Step 7: Commit**

```bash
git add libs/nimt-core/src/search.rs libs/nimt-core/tests/search_test.rs libs/nimt-cli/src/main.rs
git commit -m "feat(search): add max_depth and max_results filters, show depth in CLI output"
```

---

## Task 4: UI Cleanup — Extract Shared Components, Delete Dead Code

`DiffView` is dead code (no route uses it). `SourceDiffView` duplicates the summary bar from `DiffView`. The `buildSpans` function is buried inside `SourceDiffView` but could be reusable. This task extracts shared pieces and removes the dead component.

**Files:**
- Create: `ui/src/components/DiffSummaryBar.tsx`
- Create: `ui/src/utils/diff.ts`
- Modify: `ui/src/components/SourceDiffView.tsx`
- Delete: `ui/src/components/DiffView.tsx`
- Delete: `ui/src/__tests__/DiffView.test.tsx`

- [ ] **Step 1: Create DiffSummaryBar component**

Create `ui/src/components/DiffSummaryBar.tsx`:

```tsx
import type { DiffSummary } from "../types/nimt"

export function DiffSummaryBar({ summary }: { summary: DiffSummary }) {
  return (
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
  )
}
```

- [ ] **Step 2: Extract buildSpans to utils/diff.ts**

Create `ui/src/utils/diff.ts`:

```typescript
import type { Edit } from "../types/nimt"

export type SpanType = "add" | "del" | "mod"

export interface HighlightSpan {
  start: number
  end: number
  type: SpanType
}

export function buildSpans(edits: Edit[], target: "old" | "new"): HighlightSpan[] {
  const spans: HighlightSpan[] = []

  for (const edit of edits) {
    if (edit.editType === "insert" && target === "new") {
      spans.push({ start: edit.node.spanStart, end: edit.node.spanEnd, type: "add" })
    } else if (edit.editType === "delete" && target === "old") {
      spans.push({ start: edit.node.spanStart, end: edit.node.spanEnd, type: "del" })
    } else if (edit.editType === "update") {
      if (target === "new") {
        spans.push({ start: edit.node.spanStart, end: edit.node.spanEnd, type: "mod" })
      } else if (target === "old" && edit.oldNode) {
        spans.push({ start: edit.oldNode.spanStart, end: edit.oldNode.spanEnd, type: "mod" })
      }
    }
  }

  spans.sort((a, b) => a.start - b.start || b.end - a.end)
  return spans
}
```

- [ ] **Step 3: Update SourceDiffView to use extracted modules**

In `ui/src/components/SourceDiffView.tsx`:

- Remove the local `SpanType`, `HighlightSpan`, and `buildSpans` definitions
- Import from utils: `import { buildSpans, type HighlightSpan } from "../utils/diff"`
- Remove the inline summary bar markup
- Import and use: `import { DiffSummaryBar } from "./DiffSummaryBar"`
- Replace the summary `<div>` with `<DiffSummaryBar summary={summary} />`

- [ ] **Step 4: Delete dead DiffView component and its tests**

```bash
rm ui/src/components/DiffView.tsx
rm ui/src/__tests__/DiffView.test.tsx
```

Verify no imports remain: search for `DiffView` in the codebase. The only reference should be gone (the diff route already uses `SourceDiffView`).

- [ ] **Step 5: Write tests for the extracted utilities**

Create `ui/src/__tests__/diff-utils.test.ts`:

```typescript
import { describe, it, expect } from "vitest"
import { buildSpans } from "../utils/diff"
import type { Edit } from "../types/nimt"

const makeRef = (kind: string, start: number, end: number) => ({
  kind,
  identity: null,
  spanStart: start,
  spanEnd: end,
})

describe("buildSpans", () => {
  it("maps insert edits to new source spans", () => {
    const edits: Edit[] = [
      { editType: "insert", node: makeRef("fn", 10, 50), parent: makeRef("prog", 0, 100) },
    ]
    const spans = buildSpans(edits, "new")
    expect(spans).toHaveLength(1)
    expect(spans[0]).toEqual({ start: 10, end: 50, type: "add" })
  })

  it("maps delete edits to old source spans", () => {
    const edits: Edit[] = [
      { editType: "delete", node: makeRef("fn", 10, 50) },
    ]
    const spans = buildSpans(edits, "old")
    expect(spans).toHaveLength(1)
    expect(spans[0]).toEqual({ start: 10, end: 50, type: "del" })
  })

  it("maps update edits to both sources", () => {
    const edits: Edit[] = [
      { editType: "update", node: makeRef("fn", 10, 50), oldNode: makeRef("fn", 10, 45) },
    ]
    expect(buildSpans(edits, "new")).toHaveLength(1)
    expect(buildSpans(edits, "old")).toHaveLength(1)
  })

  it("ignores insert edits for old source", () => {
    const edits: Edit[] = [
      { editType: "insert", node: makeRef("fn", 10, 50), parent: makeRef("prog", 0, 100) },
    ]
    expect(buildSpans(edits, "old")).toHaveLength(0)
  })

  it("sorts spans by start position", () => {
    const edits: Edit[] = [
      { editType: "insert", node: makeRef("b", 50, 80), parent: makeRef("prog", 0, 100) },
      { editType: "insert", node: makeRef("a", 10, 30), parent: makeRef("prog", 0, 100) },
    ]
    const spans = buildSpans(edits, "new")
    expect(spans[0].start).toBe(10)
    expect(spans[1].start).toBe(50)
  })
})
```

- [ ] **Step 6: Run UI tests**

Run: `cd ui && bunx vitest run`
Expected: All tests pass. DiffView tests are gone (deleted), new diff-utils tests pass.

- [ ] **Step 7: Commit**

```bash
git add ui/src/components/DiffSummaryBar.tsx ui/src/utils/diff.ts ui/src/__tests__/diff-utils.test.ts ui/src/components/SourceDiffView.tsx
git rm ui/src/components/DiffView.tsx ui/src/__tests__/DiffView.test.tsx
git commit -m "refactor(ui): extract DiffSummaryBar and buildSpans, delete dead DiffView"
```
