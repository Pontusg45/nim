# nimt Foundation Hardening & NAPI Binding

Two-phase improvement plan: harden the Rust libraries with tests, bounds checking, and benchmarks (Phase 1), then replace the CLI subprocess integration with NAPI native bindings and restructure the frontend around structured data (Phase 2).

## Decisions

- **Approach**: Parallel tracks (Phase 1 is stable regardless of Phase 2)
- **CI**: Out of scope
- **NAPI over subprocess**: Direct native binding via napi-rs, not CLI spawning
- **API surface**: Richer than CLI — exposes node-level primitives for future UI features
- **Benchmarks**: Self-comparison and comparison against text-based line diff
- **Test coverage**: Full stack — Rust unit/integration, Vitest component, Playwright E2E

---

## Phase 1: Rust Library Hardening

### 1A. Bounds Checking (nimt-core/src/format.rs)

`Node` fields (`first_child`, `next_sibling`, `parent`, `identity`) are raw `u32` indices with no validation. A malformed `.ast` file causes panics on out-of-bounds access.

Add safe accessor methods to `AstFile`:

```rust
fn node(&self, idx: u32) -> Option<&Node>
fn children(&self, idx: u32) -> ChildIter  // iterator over siblings via next_sibling
fn identity_str(&self, node: &Node) -> Option<&str>
fn kind_str(&self, node: &Node) -> Option<&str>
```

Add a `validate(&self) -> Result<()>` method that checks all node indices are in bounds (or `NULL_INDEX`). Call it at the end of `AstFile::read_from` before returning.

Update `diff.rs` and `render.rs` to use the safe accessors instead of direct index arithmetic.

### 1B. Rust Test Suite

Framework: `#[test]` + `insta` for snapshot tests. Fixtures: `fixtures/sample.ts` and `fixtures/sample_modified.ts`.

#### nimt-core tests (`libs/nimt-core/src/tests/`)

**parser_test.rs**
- Parse `sample.ts` → snapshot node count, root node kind, identities extracted (e.g. `User`, `getUser`)
- Parse `sample_modified.ts` → snapshot differences from `sample.ts`
- Parse TSX content → verify `LANG_TSX` detection
- Parse invalid syntax → verify `Error::Parse` returned

**format_test.rs**
- Round-trip: `parse` → `write_to` bytes → `read_from` bytes → assert `nodes.len()`, `strings`, `kind_table` match original
- Corrupt magic bytes → verify `Error::InvalidFormat`
- Corrupt version → verify `Error::InvalidFormat`
- Truncated file → verify error (not panic)
- Inject out-of-bounds `first_child` index → `validate()` returns error

**string_table_test.rs**
- `intern("foo")` returns an ID, `get(id)` returns `"foo"`
- Interning the same string twice returns the same ID
- `get(out_of_bounds)` returns `None`

**hash_test.rs**
- Same source → same `source_hash`
- Different source → different `source_hash`
- Same tree structure → same `subtree_hash` on root
- Add a child node → root `subtree_hash` changes

#### nimt-diff tests (`libs/nimt-diff/src/tests/`)

**diff_test.rs**
- Diff identical files → `edits` is empty
- Diff `sample.ts` vs `sample_modified.ts` → snapshot the edit list
- Add a function → produces `Insert` edit
- Remove a function → produces `Delete` edit
- Rename a function → produces `Update` + related edits
- Reorder children → correct detection of structural changes

#### nimt-pretty tests (`libs/nimt-pretty/src/tests/`)

**render_test.rs**
- Render `sample.ts` AST → insta snapshot of full output
- Render `sample_modified.ts` AST → insta snapshot
- Verify indent depth: a node at tree depth N has `N * 2` leading spaces

#### CLI integration tests (`libs/nimt-cli/tests/`)

**cli_test.rs** (using `assert_cmd`)
- `nimt parse fixtures/sample.ts -o /tmp/test.ast` → exit 0, output file exists
- `nimt print /tmp/test.ast` → exit 0, stdout matches expected tree
- `nimt diff fixtures/sample.ts fixtures/sample_modified.ts` → exit 0, stdout contains edit markers
- `nimt parse nonexistent.ts` → exit non-zero, stderr contains error
- `nimt diff fixtures/sample.ts fixtures/sample.ts` → exit 0, "No structural changes"

### 1C. Benchmarks (`libs/nimt-bench/`)

New workspace member crate using `criterion`. Run with `cargo bench -p nimt-bench`.

**Fixture generation**: a `gen.rs` helper that programmatically generates TypeScript source of configurable size (functions with parameters, interfaces with fields, nested blocks).

**Benchmark groups:**

| Benchmark | What it measures |
|---|---|
| `parse/small` | Parse `sample.ts` (~10 lines) |
| `parse/medium` | Parse generated 500-line file |
| `parse/large` | Parse generated 5000-line file |
| `diff/identical` | Diff two identical large files (Merkle skip fast path) |
| `diff/1pct` | Diff large files with 1% structural changes |
| `diff/10pct` | Diff large files with 10% structural changes |
| `diff/50pct` | Diff large files with 50% structural changes |
| `format/roundtrip` | `write_to` + `read_from` for large AST |
| `baseline/textdiff_small` | `similar` crate line-diff on small files |
| `baseline/textdiff_large` | `similar` crate line-diff on large files |

The text-diff baselines use the `similar` crate to line-diff the raw TypeScript source, providing a wall-time comparison point.

---

## Phase 2: NAPI Binding & Frontend Restructuring

### 2A. NAPI Crate (`libs/nimt-napi/`)

New crate using `napi-rs` (with `napi-derive`). Compiles to a native `.node` addon loadable by Bun/Node.

#### Exported functions

```typescript
// High-level (matches CLI surface)
export function parse(source: string, language: "ts" | "tsx"): AstResult
export function diff(oldSource: string, newSource: string, language: "ts" | "tsx"): DiffResult
export function renderTree(source: string, language: "ts" | "tsx"): string

// TypeScript utility functions (pure JS, no Rust boundary crossing)
// Shipped alongside the NAPI binding as a convenience layer.
// Since parse() returns all nodes eagerly, these are array lookups.
export function getNode(ast: AstResult, index: number): AstNode
export function getChildren(ast: AstResult, index: number): AstNode[]
export function getSubtree(ast: AstResult, index: number): AstNode[]
export function findByKind(ast: AstResult, kind: string): AstNode[]
export function findByIdentity(ast: AstResult, identity: string): AstNode[]
```

#### Types

```typescript
interface AstResult {
  nodes: AstNode[]
  sourceHash: string
  language: string
}

interface AstNode {
  index: number
  kind: string
  identity: string | null
  parentIndex: number | null
  childIndices: number[]
  spanStart: number
  spanEnd: number
  subtreeHash: string
}

interface DiffResult {
  edits: Edit[]
  summary: { inserts: number; deletes: number; updates: number }
}

interface Edit {
  type: "insert" | "delete" | "update"
  node: NodeRef
  parent?: NodeRef
  oldNode?: NodeRef
}

interface NodeRef {
  kind: string
  identity: string | null
}
```

#### Error mapping

Rust errors map to thrown JS errors with a `code` string property:

| Rust variant | JS `error.code` | HTTP status (when used in API) |
|---|---|---|
| `Error::Parse` | `PARSE_ERROR` | 400 |
| `Error::InvalidFormat` | `INVALID_FORMAT` | 400 |
| `Error::UnsupportedLanguage` | `UNSUPPORTED_LANGUAGE` | 400 |
| `Error::Io` | `IO_ERROR` | 500 |

### 2B. Server Restructuring (`ui/server/`)

#### Architecture change

**Before:** `Elysia → Effect service → spawn CLI → temp files → read stdout text → return string`

**After:** `Elysia → import nimt-napi → call function → return structured JSON`

#### Files to change

- **Delete** `ui/server/services/nimt.ts` — the Effect-based subprocess wrapper is replaced entirely
- **Rewrite** `ui/server/index.ts` — import from `nimt-napi`, call directly in route handlers

#### Input validation

Added at the Elysia layer using its built-in `t.Object()` type schemas:

- `source` / `old` / `new`: `t.String({ maxLength: 1_048_576 })` (1MB, configurable via `NIMT_MAX_SOURCE_SIZE` env var)
- `language`: `t.Union([t.Literal("ts"), t.Literal("tsx")])`
- Operation timeout: 10 seconds (wraps NAPI call in a `Promise.race` with a timeout rejection)

#### Error response shape

All errors return:

```json
{
  "error": {
    "code": "PARSE_ERROR",
    "message": "Unexpected token at line 5, column 12"
  }
}
```

HTTP status: 400 for client errors (`PARSE_ERROR`, `INVALID_FORMAT`, `UNSUPPORTED_LANGUAGE`, `VALIDATION_ERROR`, `TIMEOUT`), 500 for `IO_ERROR` and unexpected errors.

#### Endpoint changes

**`POST /api/parse`**

Request: `{ source: string, language: "ts" | "tsx" }`

Response (200):
```json
{
  "nodes": [{ "index": 0, "kind": "program", "identity": null, ... }],
  "sourceHash": "a1b2c3...",
  "language": "ts"
}
```

**`POST /api/diff`**

Request: `{ old: string, new: string, language: "ts" | "tsx" }`

Response (200):
```json
{
  "edits": [{ "type": "insert", "node": { "kind": "function_declaration", "identity": "newFn" }, "parent": { "kind": "program", "identity": null } }],
  "summary": { "inserts": 1, "deletes": 0, "updates": 0 }
}
```

### 2C. Frontend Restructuring (`ui/src/`)

#### API client (`api/client.ts`)

- Update `ParseResult` type to `AstResult` (structured node array)
- Update `DiffResult` type to structured edits + summary
- Remove all text parsing — API returns objects directly
- Add error type matching the `{ error: { code, message } }` shape

#### AstTree component (`components/AstTree.tsx`)

- **Delete** `parseTreeText()` function entirely
- Accept `nodes: AstNode[]` as props (the flat array from the API)
- Build tree structure client-side from `parentIndex` / `childIndices`
- Render `kind`, `identity`, and optionally span info per node
- Keep expand/collapse behavior (default expanded for depth < 3)

#### DiffView component (`components/DiffView.tsx`)

- Accept `edits: Edit[]` and `summary` as props instead of a text string
- Render inserts/deletes/updates using the `type` field for styling
- Display summary counts at the top
- Show "No structural changes" when `edits` is empty

### 2D. Frontend Tests (Vitest)

Add `vitest` and `@testing-library/react` as dev dependencies.

**AstTree.test.tsx**
- Render with mock `AstNode[]` → verify correct tree structure in DOM
- Verify expand/collapse toggle works
- Verify depth-based indentation
- Verify identity display (present and absent)

**DiffView.test.tsx**
- Render with mock `Edit[]` → verify insert/delete/update styling classes
- Render with empty edits → verify "No structural changes" message
- Verify summary counts display

**client.test.ts**
- Mock fetch → verify request body shape for parse and diff
- Verify response parsing into typed objects
- Verify error response handling (400 with error code)

### 2E. E2E Tests (Playwright)

Add `@playwright/test` as a dev dependency. Tests run against the full stack (Elysia + Vite dev server).

**parse.spec.ts**
- Type TypeScript code in textarea → click parse → verify tree appears with root `program` node
- Verify tree nodes are expandable/collapsible
- Clear textarea → parse → verify error message displays with structured code

**diff.spec.ts**
- Enter old and new code → click diff → verify edit items appear
- Enter identical code → diff → verify "No structural changes"
- Verify insert/delete/update elements have correct styling

**error.spec.ts**
- Submit empty source → verify error response renders with code
- Submit source exceeding 1MB → verify 400 rejection message

---

## Dependency Summary

### New Rust dependencies
- `assert_cmd` — CLI integration tests (dev dependency for nimt-cli)
- `criterion` — benchmarks (dev dependency for nimt-bench)
- `similar` — text-diff baseline in benchmarks (dev dependency for nimt-bench)
- `napi`, `napi-derive` — NAPI binding (dependency for nimt-napi)

### New JS dependencies
- `vitest`, `@testing-library/react`, `@testing-library/jest-dom` — frontend unit tests (dev)
- `@playwright/test` — E2E tests (dev)
- `nimt-napi` (local path) — replaces CLI subprocess

### Removed JS dependencies
- `effect` — no longer needed once the subprocess service is removed

---

## Implementation Order

1. **1A** — Bounds checking in format.rs (enables safer tests)
2. **1B** — Rust test suite (validates core logic)
3. **1C** — Benchmarks (establishes performance baseline before NAPI changes)
4. **2A** — NAPI crate (new integration layer)
5. **2B** — Server restructuring (consume NAPI, add validation)
6. **2C** — Frontend restructuring (consume structured data)
7. **2D** — Frontend tests (test the final components)
8. **2E** — E2E tests (validate full stack)
