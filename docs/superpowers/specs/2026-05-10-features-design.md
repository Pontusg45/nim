# Source-Mapped Diffs, Git Integration, Multi-File Diff, AST Search — Design Spec

**Goal:** Add four features that transform nimt from a paste-and-compare sandbox into a tool usable in real workflows: source-level diff highlighting, native git integration, multi-file project diffs, and AST search/query.

---

## Feature 1: Source-Mapped Diffs

### Problem

The diff currently outputs abstract edit labels ("function `getUser` was updated") but doesn't show where in the source the change occurred. Nodes already carry `span_start`/`span_end` byte offsets — this data just isn't surfaced through the diff pipeline.

### Design

**Rust — Extend `NodeRef` with span data:**

`libs/nimt-diff/src/diff.rs`: Add `span_start` and `span_end` to `NodeRef`:

```rust
pub struct NodeRef {
    pub kind: String,
    pub identity: Option<String>,
    pub span_start: u32,
    pub span_end: u32,
}
```

Update `node_ref()` to populate spans from the AST node. All `Edit` variants (`Insert`, `Delete`, `Update`) automatically gain span info through their `NodeRef` fields.

**NAPI — Expose spans in edit serialization:**

`libs/nimt-napi/src/lib.rs`: Add `spanStart` and `spanEnd` to `NapiNodeRef`:

```rust
#[napi(object)]
pub struct NapiNodeRef {
    pub kind: String,
    pub identity: Option<String>,
    pub span_start: u32,
    pub span_end: u32,
}
```

**TypeScript types:**

`ui/src/types/nimt.ts`: Update `NodeRef`:

```typescript
export interface NodeRef {
  kind: string
  identity: string | null
  spanStart: number
  spanEnd: number
}
```

**UI — Diff page with source highlighting:**

Two display modes, togglable by the user:

1. **Side-by-side:** Old source on left, new source on right. Each source panel highlights the byte ranges from edits: red for deletions (old side), green for insertions (new side), yellow for updates (both sides).

2. **Unified:** Single source panel showing the new source with inline markers for insertions (green background), deletions (red strikethrough, injected from old source), and updates (yellow background).

The diff page already has both source strings (user typed them into textareas). The spans index into these strings. No additional data fetching needed.

**CLI — Source context in terminal output:**

Extend the CLI `diff` output to optionally show source snippets around each edit:

```
  ~ function_declaration getUser [line 5-12]
  + required_parameter includeEmail [line 6]
```

Add `--context` / `-c` flag to show N lines of source around each edit. Default output stays compact (current format + line numbers).

### Files

- Modify: `libs/nimt-diff/src/diff.rs` (NodeRef struct, node_ref function)
- Modify: `libs/nimt-napi/src/lib.rs` (NapiNodeRef)
- Modify: `ui/src/types/nimt.ts` (NodeRef interface)
- Modify: `ui/src/components/DiffView.tsx` (source highlighting, view toggle)
- Modify: `ui/src/routes/diff.tsx` (pass source strings to DiffView)
- Modify: `libs/nimt-cli/src/main.rs` (line numbers, --context flag)
- Modify: `libs/nimt-diff/tests/diff_test.rs` (update tests for new NodeRef fields)

---

## Feature 2: Git Integration

### Problem

nimt can only diff two source strings or files passed directly. It can't diff between git commits, branches, or tags — making it unusable in a real version control workflow.

### Design

**New dependency:** `git2` crate (Rust libgit2 bindings) added to workspace.

**New module — `libs/nimt-core/src/git.rs`:**

```rust
pub fn resolve_file(repo: &git2::Repository, rev: &str, path: &Path) -> crate::Result<String>
```

Resolves `rev` to a commit (via `revparse_single`), walks its tree to find `path`, reads the blob content as UTF-8.

```rust
pub fn changed_files(repo: &git2::Repository, old_rev: &str, new_rev: &str) -> crate::Result<Vec<PathBuf>>
```

Computes the git diff between two revisions, returns paths of changed `.ts`/`.tsx` files.

**CLI — Enhanced `diff` command:**

New syntax: `nimt diff <old-ref>:<path> <new-ref>:<path>`

Examples:
- `nimt diff HEAD~1:src/foo.ts HEAD:src/foo.ts` — diff a file between commits
- `nimt diff main:src/api.ts feature:src/api.ts` — diff between branches

The CLI parses the `ref:path` format. If the argument contains `:` and doesn't look like a file path, it's treated as a git ref. Falls back to file-based loading if no `:` is present (preserving existing behavior).

The git repo is discovered by walking up from the current directory (`Repository::discover(".")`).

**Error handling:**

- Repository not found → clear error message suggesting `git init`
- Ref not found → "revision 'xyz' not found"
- Path not in tree → "file 'src/foo.ts' not found at revision 'xyz'"
- Binary/non-UTF8 file → "file is not valid UTF-8"

### Files

- Create: `libs/nimt-core/src/git.rs`
- Modify: `libs/nimt-core/src/lib.rs` (add `pub mod git`)
- Modify: `libs/nimt-core/Cargo.toml` (add `git2` dependency)
- Modify: `Cargo.toml` (add `git2` to workspace dependencies)
- Modify: `libs/nimt-cli/src/main.rs` (parse ref:path syntax, call git module)
- Create: `libs/nimt-core/tests/git_test.rs`

---

## Feature 3: Multi-File Project Diff

### Problem

nimt can only diff one file at a time. Real projects have many files. Comparing branches or directories requires running `nimt diff` once per file manually.

### Design

**New types — `libs/nimt-core/src/project.rs`:**

```rust
pub struct FileDiff {
    pub path: PathBuf,
    pub result: DiffResult,
}

pub struct ProjectDiff {
    pub files: Vec<FileDiff>,
}
```

**Two modes:**

1. **Directory mode:** `nimt diff --recursive dir1/ dir2/`
   - Walk both directory trees, collect `.ts`/`.tsx` files
   - Pair files by relative path
   - Files only in old → all nodes deleted; only in new → all nodes inserted
   - Diff each pair, collect into `ProjectDiff`

2. **Git mode:** `nimt diff ref1..ref2`
   - Use `git::changed_files()` to get changed paths
   - Use `git::resolve_file()` to get content at each ref
   - Diff each file, collect into `ProjectDiff`

**CLI output:**

```
src/api.ts:
  ~ function_declaration getUser [line 5-12]
  + required_parameter includeEmail [line 6]

src/models.ts:
  ~ interface_declaration User [line 1-5]
  + property_signature role [line 4]

Summary: 2 files changed, 3 edits (1 insert, 0 deletes, 2 updates)
```

**Depends on:** Feature 2 (git module) for git mode. Directory mode is independent.

### Files

- Create: `libs/nimt-core/src/project.rs`
- Modify: `libs/nimt-core/src/lib.rs` (add `pub mod project`)
- Modify: `libs/nimt-cli/src/main.rs` (add --recursive flag, ref1..ref2 syntax)
- Create: `libs/nimt-core/tests/project_test.rs`

---

## Feature 4: AST Search

### Problem

After parsing a file, there's no way to find specific nodes — you have to visually scan the tree. For large files with hundreds of nodes, this is impractical.

### Design

**New module — `libs/nimt-core/src/search.rs`:**

```rust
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

pub fn search(ast: &AstFile, query: &SearchQuery) -> Vec<SearchMatch>
```

Walks the AST tree depth-first. A node matches if:
- `query.kind` is `None` OR `node.kind == query.kind`
- `query.identity` is `None` OR `node.identity` contains `query.identity` (substring match)

Both filters must pass (AND logic). Returns all matching nodes with their location and depth.

**CLI — New `search` subcommand:**

```
nimt search [--kind <kind>] [--identity <pattern>] <file>
```

Examples:
- `nimt search --kind function_declaration src/api.ts` — find all functions
- `nimt search --identity User src/models.ts` — find anything named "User"
- `nimt search --kind interface_declaration --identity User src/models.ts` — find interface "User"

Output format:
```
function_declaration: getUser [line 5, col 1]
function_declaration: formatUser [line 15, col 1]
```

**UI — Search on parse page:**

Add a search input above the AST tree on the parse page. As the user types, matching nodes are highlighted in the tree and non-matching subtrees are collapsed. Filters by kind and/or identity (same AND logic).

### Files

- Create: `libs/nimt-core/src/search.rs`
- Modify: `libs/nimt-core/src/lib.rs` (add `pub mod search`)
- Modify: `libs/nimt-cli/src/main.rs` (add `search` subcommand)
- Modify: `libs/nimt-cli/Cargo.toml` (if new deps needed)
- Modify: `ui/src/routes/parse.tsx` (add search input)
- Modify: `ui/src/components/AstTree.tsx` (highlight matching nodes)
- Create: `libs/nimt-core/tests/search_test.rs`

---

## Implementation Order

1. **Source-mapped diffs** (foundation — enriches NodeRef used everywhere)
2. **AST search** (independent, small scope)
3. **Git integration** (new dependency, new module)
4. **Multi-file project diff** (depends on git module)

---

## Out of Scope

- VS Code extension (future, uses these features as building blocks)
- Language server / LSP
- 3-way merge / conflict resolution
- Multi-language support beyond TypeScript
- Commit graph / content-addressed store
- Delta compression (.asd format)
