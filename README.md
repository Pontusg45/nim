# AST Version Control System — Exploration

## Main purpose of this repo

Explore and investigate a more structural way to store code compared to git. Wheather the outcome will be an actual useful product is doubtful, but it might spark some ideas and hopefully learns some stuff.

## 1. Core Concept: Storing AST Instead of Raw Text

Instead of storing diffs of text lines, store diffs of **abstract syntax tree nodes**. This fundamentally changes what "a change" means:

| Text VCS (git) | AST VCS |
|---|---|
| "Line 42 changed" | "Function `parse` gained a parameter `strict: bool`" |
| "Lines 10-15 deleted" | "Method `validate` removed from class `User`" |
| Merge conflicts on adjacent lines | Conflicts only on the *same semantic node* |

### Architecture

```
┌─────────────┐     ┌──────────────┐     ┌─────────────────┐
│ Source File │────▶│ Language     │────▶│ Canonical AST   │
│ (text)      │     │ Parser       │     │ (stored object) │
└─────────────┘     └──────────────┘     └─────────────────┘
                                                  │
                                          ┌───────▼────────┐
                                          │ AST Diff Engine│
                                          └───────┬────────┘
                                                  │
                                          ┌───────▼────────┐
                                          │ Change Graph   │
                                          │ (commit store) │
                                          └────────────────┘
```

### What Gets Stored Per Commit

Structural edits instead of text patches:

```json
{
  "commit": "a3f7c...",
  "edits": [
    {
      "type": "insert_node",
      "parent": "class:UserService",
      "position": 3,
      "node": {
        "kind": "method_definition",
        "name": "get_by_email",
        "params": [{"name": "email", "type": "str"}],
        "return_type": "Optional[User]",
        "body_hash": "e4d2a..."
      }
    },
    {
      "type": "rename_symbol",
      "target": "method:UserService.get",
      "old_name": "get",
      "new_name": "get_by_id"
    }
  ]
}
```

### Key Advantages

1. **Smarter merges** — different subtrees merge without conflict
2. **Semantic diffs** — rename = one op, not 47 line changes
3. **Formatting independence** — reindenting never creates noise
4. **Richer queries** — "show commits that changed public method signatures"
5. **Language-aware blame** — blame at the symbol level

### Hard Problems

1. **Multi-language support** — need a parser per language (tree-sitter helps)
2. **Comments and whitespace** — need CST or comment annotations
3. **Unparseable states** — mid-edit code is often invalid
4. **Performance** — tree diff is O(n²) general case (mitigated by Merkle hashing)
5. **Interop** — must round-trip losslessly: text → AST → stored → AST → text

---

## 2. The `.ast` File Format

A dedicated binary format optimized for structural diffing and compact storage.

### File Layout

```
┌────────────────────────────────────┐
│ Magic: "AST\x01"        (4 bytes)  │
│ Version:                 (2 bytes) │
│ Language ID:             (2 bytes) │
│ Source hash (SHA-256):  (32 bytes) │
│ Node count:              (4 bytes) │
│ String table offset:    (4 bytes)  │
├────────────────────────────────────┤
│ Node Table (flat array)            │
│  ┌──────────────────────────────┐  │
│  │ Node N                       │  │
│  │  kind:        u16            │  │
│  │  flags:       u8             │  │
│  │  identity:    u32 (str ref)  │  │
│  │  parent:      u32 (node idx) │  │
│  │  first_child: u32 (node idx) │  │
│  │  next_sibling:u32 (node idx) │  │
│  │  subtree_hash:u64 (truncated)│  │
│  │  props_offset:u32            │  │
│  │  span_start:  u32            │  │
│  │  span_end:    u32            │  │
│  └──────────────────────────────┘  │
├────────────────────────────────────┤
│ Properties Section (variable-len)  │
├────────────────────────────────────┤
│ String Table (deduplicated)        │
├────────────────────────────────────┤
│ Comment Table (optional)           │
└────────────────────────────────────┘
```

Each node is **fixed-size (34 bytes)** — O(1) random access by index.

### Diffing via Merkle Hashes

Only descend into subtrees where hashes differ. Typical commit touching 1-2 functions compares ~10-30 nodes total.

### Delta Format (.asd)

```
┌─────────────────────────────┐
│ Magic: "ASD\x01"            │
│ Base tree hash:   (8 bytes) │
│ Result tree hash: (8 bytes) │
│ Edit count:       (4 bytes) │
├─────────────────────────────┤
│ Edit entries:               │
│   op: u8 (insert/del/update/move) │
│   target: u32 (node identity)     │
│   payload: variable               │
└─────────────────────────────┘
```

---

## 3. Smart Review UI

The UI renders the AST with the **reviewer's preferred formatting** and provides IDE-level navigation.

### Core Concept

```
.ast file ──▶ Renderer (user's style prefs) ──▶ Displayed code

Reviewer A sees 4-space indent, allman braces
Reviewer B sees tabs, K&R braces
Same .ast, same semantics, different presentation
```

### UI Layout

```
┌────────────────────┬────────────────────────────────────────┐
│ Symbol Tree        │  Rendered Diff View                    │
│                    │  (structural or source view)           │
├────────────────────┼────────────────────────────────────────┤
│ Navigation         │  Context Panel                         │
│ [Jump to Def]      │  (callers, usages, history)            │
│ [Find Usages]      │                                        │
│ [Show History]     │                                        │
│ [Blame Node]       │                                        │
└────────────────────┴────────────────────────────────────────┘
```

### Features Enabled by AST Storage

- **Semantic diff display** — shows intent, not line noise
- **Jump to definition** — resolved from node identities, no LSP needed
- **Node-level blame** — reformatting never changes blame
- **Review by scope** — collapse unchanged, expand changed subtrees
- **Syntax highlighting from AST kinds** — semantically correct, no regex

### User Preferences

```yaml
rendering:
  indent: 4 spaces
  brace_style: allman
  max_line_length: 100
  import_order: alphabetical
  trailing_commas: always
syntax_theme: monokai
review:
  collapse_unchanged: true
  show_type_annotations: true
  inline_usages: true
  auto_expand_depth: 2
```

---

## 4. Feasibility Assessment

### What Makes It Feasible Now

- **Tree-sitter** — incremental parsers for ~200 languages
- **GumTree** — AST diff algorithm
- **Unison** — proved the concept (code stored as content-addressed AST)
- **Difftastic** — proved demand for structural diffs

### Recommended MVP (3-6 months, solo)

1. One language (Python or Go)
2. `.ast` format — store and load
3. Diff engine — structural diff between two `.ast` files
4. Terminal review UI
5. Git integration — store `.ast` as hook artifact

### Risk Summary

| Risk | Severity | Mitigation |
|---|---|---|
| Pretty-printer (AST → natural text) | High | Start with one language with opinionated formatter |
| Adoption barrier | High | Hybrid approach — overlay on git |
| Edge cases (macros, embedded langs) | Medium | Fall back to text-blob nodes |

---

## 5. Performance Analysis

### Key Benchmarks

| Operation | Git | AST VCS | Winner |
|---|---|---|---|
| diff (small change) | 1-5ms | < 0.5ms | AST |
| diff (large change) | 5-20ms | 20-50ms | Git |
| blame | 50-500ms | 5-20ms | AST |
| commit | < 5ms | 10-30ms | Git (+20ms parse overhead) |
| merge (false conflicts) | Manual resolution | Auto-resolved | AST |
| find usages | 100-500ms (grep) | < 1ms (graph) | AST |
| rename tracking | 50-200ms (heuristic) | < 1ms (identity) | AST |

### Storage Comparison

| Change type | Git diff size | .asd delta size |
|---|---|---|
| Fix typo | ~200 bytes | ~50 bytes |
| Rename method (20 usages) | ~2 KB | ~100 bytes |
| Reformat entire file | ~5-50 KB | **0 bytes** |
| Move function between files | ~800 bytes | ~60 bytes |

---

## 6. Graph Index Layer (Derived, Not Versioned)

### Decision: Store Trees, Index as Graph

- **Tree (.ast)** = storage format — compact, diffable, Merkle-friendly
- **Graph index** = query format — enables O(1) navigation

The graph is derived from `.ast` files, not versioned. Avoids the unsolved graph diff/merge problem.

### Edge Types

```
contains    — structural parent → child
calls       — function → function
references  — expression → symbol
inherits    — class → class
implements  — class → interface
returns     — function → type
imports     — module → module
annotated_by — symbol → decorator
```

---

## 7. Hybrid Solution: Git + AST Overlay

### Architecture

```
.git/                        .git/ast/
├── objects/ (text blobs)    ├── nodes/   (.ast files)
├── refs/                    ├── deltas/  (.asd files)
├── pack/                    ├── graph.idx
└── ...                      └── cache/

Source of truth: text         Derived: AST layer
Fallback: always works        Enhancement: when available
```

### Graceful Degradation

- Full AST available → structural diff, node blame, graph navigation, smart merge
- AST missing → normal git operations, nothing breaks
- Partial AST → smart features for parseable files, text fallback for rest

### Ships as `git-ast` Extension

```bash
git ast init          # set up hooks + cache
git ast diff          # structural diff
git ast blame         # node-level blame
git ast review        # open review UI
git ast merge-check   # preview conflicts structurally
```

---

## 8. jj (Jujutsu) as Foundation

### Why jj Is a Better Base Than Git

| Feature | Benefit for AST VCS |
|---|---|
| First-class conflicts | Can represent as typed AST conflict nodes |
| Auto-committed working copy | Natural hook point for AST generation |
| Operation log | Atomic undo/redo for structural operations |
| Change identity ≠ commit hash | Maps perfectly to AST node identities |
| No staging area | Simpler model, every state is a commit |
| Git interop | Don't lose the ecosystem |
| Extensible Rust codebase | Designed for this kind of enhancement |

### Architecture with jj

```
┌─────────────────────────────────────────────────────────┐
│                    jj (VCS engine)                      │
│  Commit graph, branches, operations, Git backend        │
├─────────────────────────────────────────────────────────┤
│                AST Extension Layer                      │
│  Tree-sitter parse, .ast metadata, structural diff,     │
│  node-level conflicts, graph index                      │
├─────────────────────────────────────────────────────────┤
│                  Review UI                              │
│  User-preference rendering, navigation, structural      │
│  conflict display                                       │
└─────────────────────────────────────────────────────────┘
```

### jj Features That Map to AST Operations

- **`jj split`** → split by node instead of by hunk
- **`jj squash`** → merge structural edits
- **`jj rebase`** → AST conflicts stored as conflict nodes, resolvable later
- **`jj diff`** → pluggable AST diff renderer
- **Revset language** → extendable with AST predicates: `functions_modified()`, `touches(class:User)`

---

## 9. Structured System Overview

```
┌─────────────────────────────────────────────────────────────────┐
│                   AST VERSION CONTROL SYSTEM                    │
├─────────────────────────────────────────────────────────────────┤
│                                                                 │
│  Layer 1: AUTHORING                                             │
│    Source → Tree-sitter Parser → .ast binary file               │
│                                                                 │
│  Layer 2: VERSION CONTROL                                       │
│    Commits (tree root hash + structural edit list)              │
│    Diff Engine (Merkle walk, GumTree fallback)                  │
│    Merge Engine (3-way node comparison)                         │
│    Storage: .ast snapshots + .asd deltas                        │
│                                                                 │
│  Layer 3: GRAPH INDEX (derived, rebuildable)                    │
│    Cross-reference edges (calls, references, inherits, etc.)    │
│    Powers: jump-to-def, find-usages, impact analysis            │
│                                                                 │
│  Layer 4: REVIEW UI                                             │
│    Pretty Printer (AST → text per user preferences)             │
│    Diff Renderer (structural / source / split views)            │
│    Navigation Engine (graph-powered, no LSP needed)             │
│                                                                 │
├─────────────────────────────────────────────────────────────────┤
│  IMPLEMENTATION PHASES                                          │
│                                                                 │
│  Phase 1 (3 mo): .ast format, parser, diff engine, CLI (1 lang) │
│  Phase 2 (6 mo): Graph index, review UI, merge engine           │
│  Phase 3 (12 mo): Git/jj overlay, web UI, node blame            │
│  Phase 4 (ongoing): More languages, editor plugins, CI/CD       │
└─────────────────────────────────────────────────────────────────┘
```

### Key Design Decisions

| Decision | Choice | Rationale |
|---|---|---|
| Storage format | Tree (.ast binary) | Diffable, compact, Merkle-friendly |
| Cross-references | Derived graph index | Avoids graph diff/merge problem |
| Formatting | Per-viewer rendering | Eliminates format wars |
| Diff algorithm | Merkle walk + GumTree | Fast typical case, correct worst case |
| Merge strategy | Node-level 3-way | Fewer false conflicts |
| VCS foundation | jj (Jujutsu) | Cleaner model, Git interop, extensible |
| Multi-language | Tree-sitter parsers | 200+ languages, battle-tested |
| Syntax highlighting | From AST node kinds | Semantically correct |

---

## 10. Draft: Native Editor (gpui) + AST-Native VCS

> Status: design draft, not implemented. Full spec: [`docs/superpowers/specs/2026-11-16-editor-and-ast-vcs-design.md`](docs/superpowers/specs/2026-11-16-editor-and-ast-vcs-design.md)

- **Source of truth: text plus versioned structure.** File text is stored as blobs. Diff, merge, blame and history operate on syntax nodes. Merge output is built by splicing source spans, so no pretty-printer is needed.
- **AST when possible.** Fallback to text is per subtree: only the declaration that contains a parse error is handled as text (line-based 3-way merge).
- **Stable node identity.** Declaration-level nodes ("anchors") get a `NodeId` that survives renames and moves, including moves between files. This makes symbol-level blame cheap.
- **jj-style model.** Stable change IDs, a working copy that is auto-committed on save, first-class conflict objects, and an operation log. Git import/export provides interop.
- **Editor (`nimt-editor`, gpui).** Text-first editing with syntax awareness: tree-sitter highlighting, expand/shrink selection by node, an outline, a gutter showing structural changes against HEAD, per-symbol history and a structural conflict view. Rename and move commands record the exact edit into the working change.
- **New crates:** `nimt-store` (object store and VCS operations) and `nimt-editor`. **Extended crates:** `nimt-core`, `nimt-diff` and `nimt-cli`.

---

## Prior Art & Related Work

- **Unison** — language where code is stored as content-addressed AST
- **Semantic Merge** (Plastic SCM) — language-aware merging
- **GumTree** — AST diff algorithm
- **Difftastic** — structural diff viewer
- **Pijul** — patch-theory-based VCS
- **Jujutsu (jj)** — modern VCS with first-class conflicts and Git interop
- **Tree-sitter** — incremental, error-tolerant parsers for 200+ languages
