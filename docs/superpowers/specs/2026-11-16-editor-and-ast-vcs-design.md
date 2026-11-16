# nimt Editor (gpui) + AST-Native Version Control — Design Draft

**Status:** Draft, not approved. Nothing here is implemented.
**Goal:** A native code editor built on [gpui](https://www.gpui.rs/) and a version control system (`nimt vcs`) that tracks, diffs, merges and blames **syntax nodes** wherever a file parses, and falls back to text where it doesn't.

---

## 1. Where we are today

What already exists and gets reused:

| Piece | Location | Reused as |
|---|---|---|
| tree-sitter → flat `AstFile` (kind, identity, parent/child/sibling, Merkle `subtree_hash`, byte spans) | `nimt-core/src/parser.rs`, `format.rs` | Node index for every file snapshot |
| `InternTable<ID>` string/kind interning | `nimt-core/src/format.rs` | Unchanged |
| Hash-pruned structural diff (`Insert/Delete/Update`, match by `(kind, identity)`) | `nimt-diff/src/diff.rs` | Starting point for the matcher in §4.2 |
| Node search by kind/identity | `nimt-core/src/search.rs` | Outline panel and symbol queries |
| git2 file resolution | `nimt-cli/src/git.rs` | Git import in §6 |

Gaps that block a real VCS:

1. **The AST is lossy.** Only *named* nodes are kept, and there are no anonymous tokens, whitespace or comments, so text cannot be rebuilt from an `AstFile` alone. Changing a `+` to a `-` gives the same tree and the same hash.
2. **No stable node identity.** `identity` is the node's *name*, so a rename looks like a delete plus an insert, and two anonymous nodes of the same kind can't be told apart.
3. **The diff is greedy.** Children are matched in order by `(kind, identity)`, moves aren't detected, and nothing is recorded across versions.
4. **Only TypeScript/TSX is supported.**

---

## 2. Key decision: what is the source of truth?

| Option | Lossless | Needs pretty-printer | Merge quality | Effort |
|---|---|---|---|---|
| A. Pure AST (Unison style), text is regenerated | Only with a perfect printer | **Yes (high risk, per README §4)** | Best | Very high |
| B. Lossless CST: every token and all trivia are stored as content-addressed nodes | Yes | No (concatenate the leaves) | Very good | High |
| **C. Text + node overlay (recommended)**: text blob stored, AST derived, *structural metadata versioned* | Yes, by construction | **No (merge splices source spans)** | Very good | Medium |

**Recommendation: C.** Each file version stores its text blob plus a parsed node index. Every VCS *operation* (diff, merge, blame, history queries, conflict representation) runs on nodes. The *bytes on disk* stay text, so round-tripping is never in question. Merge output is built by **splicing source spans** of the chosen subtrees, which means no pretty-printer is needed. That is the README's hardest problem, and this option avoids it.

"AST when possible" works at **subtree granularity**, not per file. When tree-sitter yields `ERROR`/`MISSING` nodes, only the smallest enclosing *anchor* (see §3.2) is marked `Opaque` and handled as text (line diff3 via `similar`). The rest of the file stays structural.

Option B stays open as an upgrade path, because the overlay format below can grow token leaves later without changing the commit model.

---

## 3. Data model

### 3.1 Object store (`.nimt/`)

Content-addressed with BLAKE3 (32 bytes) and zstd compression. Small objects are written as loose files at first and packed later.

```rust
type Hash = [u8; 32];

enum Object {
    Blob(Vec<u8>),              // raw file text
    Index(IndexObject),         // derived AstFile + anchors, cached, rebuildable
    Tree(TreeObject),           // directory: name -> (mode, Hash of Blob|Tree)
    Change(ChangeObject),       // one commit
}

struct ChangeObject {
    parents: Vec<Hash>,
    root_tree: Hash,
    change_id: ChangeId,        // stable across amend/rebase (jj-style), random 16 bytes
    author: Signature,
    message: String,
    /// Structural changeset vs first parent. Derivable, but stored so that
    /// blame and history never re-diff, and editor-captured intent survives.
    edits: Vec<FileEdits>,
    /// Anchor identity map for files touched by this change (see 3.2).
    identities: Vec<FileIdentities>,
}
```

### 3.2 Anchors and stable node identity

Diffs, merges and blame operate on **anchors** rather than on every node. An anchor is a declaration-level node: function, class, method, field, interface, type alias, enum, import, top-level statement, and object-literal property. Each language defines its anchor kinds in a `LanguageSpec` table (§5). Below an anchor, changes are reported as span-level updates within it.

```rust
struct NodeId(u64);             // stable for the lifetime of a logical node

struct FileIdentities {
    path: PathId,               // PathId is also stable, so renames are tracked
    anchors: Vec<AnchorEntry>,  // in document order
}

struct AnchorEntry {
    id: NodeId,
    node_idx: u32,              // index into this version's AstFile
    content_hash: u64,          // existing subtree_hash, extended to cover token text
    parent: Option<NodeId>,     // enclosing anchor (method -> class)
}
```

NodeIds are assigned when an anchor first appears and are carried forward by the matcher (§4.2). Rename, move, signature change and move-between-files all keep the same `NodeId`, and that is what makes symbol-level blame and history cheap.

### 3.3 Edits (extends `nimt_diff::Edit`)

```rust
enum Edit {
    Insert  { id: NodeId, parent: Option<NodeId>, after: Option<NodeId> },
    Delete  { id: NodeId },
    Update  { id: NodeId, inner: Vec<SpanChange> },        // body changed
    Rename  { id: NodeId, old: String, new: String },
    Move    { id: NodeId, new_parent: Option<NodeId>, after: Option<NodeId>, new_path: Option<PathId> },
    Opaque  { region: ByteRange, text_hunks: Vec<TextHunk> },  // unparseable fallback
}
```

### 3.4 Required `nimt-core` changes

- **Hash covers token text.** Today `compute_subtree_hash` ignores anonymous tokens, so `a + b` and `a - b` hash the same. Fold in each anonymous child's kind (and leaf text) while building the tree. Comments are hashed separately (`trivia_hash`), so a comment-only change counts as `Update`, not as nothing.
- **Error flag.** Set `flags & FLAG_ERROR` on `ERROR`/`MISSING` nodes and propagate it to the enclosing anchor.
- **Anchor flag.** `flags & FLAG_ANCHOR` is set from the `LanguageSpec`.
- **Incremental reparse.** `parse_incremental(old_tree, edits)`, so the editor can reparse on every keystroke. Today's `parse` throws away the tree-sitter `Tree`.

---

## 4. VCS algorithms

### 4.1 Snapshot (commit)
Working copy → for each changed file: store Blob → parse → build anchors → match against parent's anchors → assign NodeIds → compute `Edit`s → write Change. Unchanged files reuse the parent's Blob and identities through their hashes, so nothing is reparsed.

### 4.2 Matcher (replaces greedy match)
Applied per container (file root or anchor parent), top-down, in this order:
1. **Exact hash.** Same `content_hash` → same NodeId (handles pure moves and reorders).
2. **Same kind + name** under the matched parent → same NodeId, then `Update` if the hash differs.
3. **Rename.** Same kind, different name, body similarity ≥ 0.8 (dice coefficient over descendant hashes, as in GumTree's bottom-up phase) → `Rename`.
4. **Cross-container / cross-file move.** Unmatched deletes against unmatched inserts in the whole change, by hash and then by similarity → `Move`.
5. Whatever is left → `Insert` / `Delete`.

### 4.3 Three-way merge
Anchors are aligned by NodeId across base / ours / theirs:

| base→ours | base→theirs | Result |
|---|---|---|
| unchanged | X | take X |
| X | X (same hash) | take X |
| Update | Update | recurse into child anchors. If none or leaf-level, try **text diff3 within the anchor's span**. If that still overlaps → `Conflict` |
| Rename a→b | Update body | rename *and* new body (splice) |
| Delete | Update | `Conflict` (delete/modify) |
| Insert | Insert in same container | keep both; order by `after` pointers, ties by ours-first |

Output text is assembled by walking the merged anchor list and splicing each anchor's source span from whichever side won, with inter-anchor trivia taken from ours. `Conflict` nodes are stored *in the commit* (jj-style first-class conflicts). The editor renders them as structural conflict widgets rather than `<<<<<<<` markers. Markers are written to disk only when exporting to git.

### 4.4 Blame / history
`blame(NodeId)` walks Changes backwards, following that NodeId's `Edit`s, which is O(changes that touched it) with no re-diffing. `history(symbol)` resolves name → NodeId at HEAD, then does the same walk. Reformatting a file produces `Update`s only where token hashes change, and whitespace-only changes produce **zero edits**.

### 4.5 Working copy and op log
As in jj, the working copy is itself a Change that is auto-amended on save. An **operation log** (`.nimt/oplog`) records every ref/working-copy mutation, which gives `nimt undo`.

---

## 5. Language support

```rust
struct LanguageSpec {
    id: u16,
    ts_language: tree_sitter::Language,
    extensions: &'static [&'static str],
    anchor_kinds: &'static [&'static str],
    name_field: &'static str,                 // usually "name"
    highlight_query: &'static str,            // tree-sitter highlights.scm
}
```

The `Language` enum is replaced by a registry of these specs. Phase 1 covers TS/TSX (existing) and adds Rust (dogfooding: the repo versions itself). Any file without a spec is a whole-file `Opaque` that diffs as text and still merges via diff3.

---

## 6. Git interop

- **`nimt vcs import <git-repo>`**: replay git history into Changes (blob reuse is 1:1, and identities are computed during replay). This doubles as the benchmark corpus.
- **`nimt vcs export`**: write Changes back as git commits, with conflicts rendered as markers, so pushing to GitHub works.
- Using jj-lib directly as the backend (README §8) was considered. It's deferred because its library API is unstable and large. Instead, the `ChangeObject` model copies jj's concepts (change ids, auto-committed working copy, first-class conflicts, op log), so a later move onto jj-lib is mostly mechanical.

---

## 7. The editor (`nimt-editor`, gpui)

### 7.1 Principles
- **Text-first, structure-aware.** You type normally. Projectional editors that make you edit the tree itself have historically failed on UX. Structure powers navigation, selection, refactors and the VCS views.
- **The editor captures intent.** When a change is made through a structural command (rename, move node), the editor records the exact `Edit` into the working Change, so the matcher doesn't have to guess.

### 7.2 Architecture

```
nimt-editor (gpui App)
├── Workspace          Entity: open buffers, project tree, active Change
├── Buffer             Entity: Rope (ropey) + tree_sitter::Tree + AstFile cache + undo stack
│     edit() → incremental reparse (<1ms typical) → re-anchor → emit BufferEvent
├── EditorView         Render: lines → StyledText runs from highlight query,
│                      cursor/selection, gutter (structural diff markers vs HEAD)
├── OutlinePanel       anchors as a tree (identity + kind), click to jump
├── ChangesPanel       working Change: list of Edits ("~ fn parse", "→ moved validate")
├── HistoryPanel       blame/history for the anchor under the cursor
├── ConflictView       side-by-side anchor conflict, pick ours / theirs / both / edit
└── nimt-store         (no UI) object store + VCS ops, shared with CLI
```

gpui specifics: each panel is an `Entity<T>` implementing `Render`. Buffer changes are broadcast with `cx.emit` / `cx.subscribe`. Parsing and diffing for large files run in `cx.background_executor().spawn`, and results are applied back on the main thread. Text is laid out with gpui's `TextSystem` (`shape_line`), and only visible lines are shaped (`uniform_list` for the line viewport). gpui is pinned to a specific git rev of `zed-industries/zed` (or the crates.io `gpui` release if it's current enough at implementation time), because its API moves.

### 7.3 Features by priority

| P | Feature | Built on |
|---|---|---|
| 0 | Open/edit/save a file, cursor, selection, scroll, undo | Rope + gpui text |
| 0 | Syntax highlighting from highlight queries | tree-sitter |
| 0 | Gutter: anchors changed vs HEAD (added/updated/moved) | matcher §4.2 |
| 1 | Expand/shrink selection to parent/child node (`alt-↑/↓`) | AstFile parent/child |
| 1 | Outline panel, go-to-symbol | `search` |
| 1 | Changes panel, commit, describe | nimt-store |
| 2 | Symbol history and blame for anchor under cursor | §4.4 |
| 2 | Structural commands: move anchor up/down, rename (file-local), delete node | intent capture |
| 2 | Conflict view | §4.3 |
| 3 | Per-viewer formatting of diffs (README §3) | out of scope until a printer exists |

---

## 8. Crate layout

| Crate | New / existing | Responsibility |
|---|---|---|
| `nimt-core` | existing, extended | Parser, `AstFile`, `LanguageSpec` registry, anchors, flags, incremental parse |
| `nimt-diff` | existing, extended | Matcher (§4.2), `Edit` v2, three-way merge (§4.3) |
| `nimt-store` | **new** | Object store, Changes, refs, op log, snapshot, blame, git import/export |
| `nimt-cli` | existing, extended | `nimt vcs init/status/commit/log/diff/merge/blame/import` |
| `nimt-editor` | **new** (binary) | gpui app; depends on core/diff/store |
| `nimt-napi`, `ui/` | existing | Untouched. The web UI keeps working as a viewer |

---

## 9. Phasing (thin end-to-end slice first)

**Slice 0 (thin slice):** `nimt-store` with Blob/Tree/Change and no identities → `nimt vcs init/commit/log` → `nimt-editor` opens a file with highlighting and saves it, and the gutter shows the existing `nimt_diff::diff` against HEAD. This proves gpui, the store and the parser fit together.

1. **Identity:** core hash/flag fixes (§3.4), anchors, matcher, NodeIds, `Edit` v2, `nimt vcs diff`.
2. **History:** stored edits, blame/history, plus the editor's History panel and outline.
3. **Merge:** three-way merge, conflict objects, ConflictView, git export.
4. **Editor depth:** structural selection and commands with intent capture, incremental parse, Rust `LanguageSpec`.
5. **Scale:** git import of a real repo (benchmarks against git), packfiles.

---

## 10. Open questions

1. **Option C vs B.** Is "text is stored, the AST is versioned metadata" AST-native enough for the project's goals, or should Phase 1 go straight to a lossless CST (B)?
2. **Standalone store vs git/jj overlay.** This draft proposes a standalone `.nimt/` store with git import/export. The README's hybrid alternative (`.git/ast/` sidecar) is cheaper but can't hold first-class conflicts or intent edits.
3. **Anchor granularity.** Should statements inside function bodies be anchors? That gives finer merges but makes the identity maps larger.
4. **gpui pinning.** Track Zed's main branch or a crates.io release? Either way the Zed toolchain (macOS: Xcode + Metal) is needed.
