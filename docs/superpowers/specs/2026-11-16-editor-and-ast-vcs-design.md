# nimt Editor (gpui) + AST-Native Version Control — Design Draft

**Status:** Draft. The four open questions were decided on 2026-11-28 (see §10). The data model in §3 still needs sign-off before any plan is written. Nothing here is implemented.
**Goal:** A native code editor built on [gpui](https://www.gpui.rs/) and a version control system (`nimt vcs`) that stores, diffs, merges and blames a **lossless concrete syntax tree (CST)** wherever a file parses, and falls back to opaque text where it doesn't.

---

## 1. Where we are today

What already exists and gets reused:

| Piece | Location | Reused as |
|---|---|---|
| tree-sitter → flat `AstFile` (kind, identity, parent/child/sibling, Merkle `subtree_hash`, byte spans) | `nimt-core/src/parser.rs`, `format.rs` | Extended into the lossless CST (§3.2). It stays the in-memory and NAPI view |
| `InternTable<ID>` string/kind interning | `nimt-core/src/format.rs` | Unchanged. It also interns token text |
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
| A. Pure AST (Unison style), text is regenerated | Only with a perfect printer | Yes (high risk, per README §4) | Best | Very high |
| **B. Lossless CST (chosen)**: every token and all trivia are stored as content-addressed nodes | Yes | No (concatenate the leaves) | Very good | High |
| C. Text + node overlay: text blob stored, AST derived, structural metadata versioned | Yes, by construction | No (merge splices source spans) | Very good | Medium |

**Decision: B.** The CST *is* the stored file. Text is not stored separately. It is produced by concatenating the tree's leaves (tokens with their trivia) in order. That rebuild is exact, so no pretty-printer is needed, and identical subtrees are shared across files and versions.

**Round-trip invariant.** At every snapshot, `render(cst) == bytes_on_disk` is checked. If it fails (a parser bug, an unusual encoding), that file is stored as a single `Opaque` leaf holding its raw bytes, and a warning is logged. Losing data is never an option.

"AST when possible" works at **subtree granularity**, not per file. tree-sitter `ERROR`/`MISSING` regions stay in the CST as `Opaque` nodes that hold their tokens. They render losslessly and are diffed and merged as text (line diff3 via `similar`). The rest of the file stays structural.

---

## 3. Data model

### 3.1 Object store (`.nimt/`)

Content-addressed with BLAKE3 (32 bytes) and zstd compression. Small objects are written as loose files at first and packed later.

```rust
type Hash = [u8; 32];

enum Object {
    Node(NodeObject),           // one anchor subtree of a CST (see 3.2)
    File(FileObject),           // one file version: language + root NodeObject, or raw bytes
    Tree(TreeObject),           // directory: name -> (mode, Hash of File|Tree)
    Change(ChangeObject),       // one commit
}

enum FileObject {
    Cst { language: u16, root: Hash },     // render(root) == file bytes
    Opaque { bytes: Vec<u8> },             // no LanguageSpec, binary, or round-trip failure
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
    /// Anchor identity map for files touched by this change (see 3.3).
    identities: Vec<FileIdentities>,
}
```

### 3.2 Lossless CST and content addressing

tree-sitter gives every node, named or anonymous, plus *extras* (comments). Whitespace is the gap between tokens. The CST keeps all of it:

```rust
enum CstNode {
    /// Interior node: kind + ordered children (child anchors by hash, the rest inline).
    Inner { kind: u16, named: bool, children: Vec<CstChild> },
    /// Leaf token. Trivia is attached Roslyn-style: whitespace and comments
    /// *before* the token are leading trivia. Trailing trivia at EOF goes on a final `Eof` token.
    Token { kind: u16, leading: Vec<Trivia>, text: StrId },
    /// ERROR/MISSING region or an unparseable span: raw text, diffed as lines.
    Opaque { text: StrId },
}

enum CstChild { Inline(CstNode), Anchor(Hash) }

enum Trivia { Whitespace(StrId), Comment(StrId) }
```

**Granularity of objects.** Storing every token as its own object would cost about one object per token, which is too many. Instead, each **anchor** subtree (§3.3) is one `NodeObject`. Its non-anchor descendants are serialized inline, and its child anchors are referenced by hash. This gives git-tree-like sharing: editing one function body rewrites only that anchor's object and the chain of anchor objects above it.

**Hashes.**
- `content_hash` = BLAKE3 over kind, token text *and* trivia. It is the object address, so any byte change changes it.
- `shape_hash` = xxh3 over kind and token text, with trivia excluded. Used by the matcher and blame, so that reformatting and comment-only edits can be told apart from code changes.

**Relationship to `AstFile`.** `AstFile` is extended rather than replaced. `nodes` stays named-only. A side table `tokens` lists every leaf (named or anonymous) in document order, with its owning named node, its text and its leading text. A `trailing` field holds the bytes after the last token, and `render_source` concatenates them. `nimt-store` builds `NodeObject`s from an `AstFile` and renders them back. Existing consumers (search, diff, the NAPI bindings, the web UI) keep working unchanged.

### 3.3 Anchors and stable node identity

Diffs, merges and blame operate on **anchors**. With the 2026-11-28 decision, anchors include **statements inside bodies**:

- Declarations: function, class, method, field, interface, type alias, enum, import, export, object-literal property.
- Statements: every statement in a statement list (`statement_block`, class body, program, module body), including nested blocks inside `if`/`for`/`while`/`try`.
- Not anchors: expressions and sub-statement fragments. Changes there show up as a token-level `Update` of the enclosing statement anchor.

Each language lists its anchor kinds in its `LanguageSpec` (§5).

```rust
struct NodeId(u64);             // stable for the lifetime of a logical node

struct FileIdentities {
    path: PathId,               // PathId is also stable, so renames are tracked
    anchors: Vec<AnchorEntry>,  // in document order
}

struct AnchorEntry {
    id: NodeId,
    object: Hash,               // the anchor's NodeObject
    shape_hash: u64,
    parent: Option<NodeId>,     // enclosing anchor (statement -> function -> class)
}
```

NodeIds are assigned when an anchor first appears and are carried forward by the matcher (§4.2). Rename, move, signature change and move-between-files all keep the same `NodeId`.

**Size of identity maps.** Statement-level anchors give roughly 5–20× more entries than declaration-level ones. To keep this in check:
- `identities` is stored **as a delta** against the parent Change, listing only anchors that were added, removed or re-pointed. An unchanged subtree is inherited along with its hash.
- A full map is checkpointed every N changes (default 64) so lookups stay bounded.

### 3.4 Edits (extends `nimt_diff::Edit`)

```rust
enum Edit {
    Insert  { id: NodeId, parent: Option<NodeId>, after: Option<NodeId> },
    Delete  { id: NodeId },
    Update  { id: NodeId, tokens: Vec<TokenChange>, trivia_only: bool },
    Rename  { id: NodeId, old: String, new: String },
    Move    { id: NodeId, new_parent: Option<NodeId>, after: Option<NodeId>, new_path: Option<PathId> },
    Opaque  { id: NodeId, text_hunks: Vec<TextHunk> },   // inside an Opaque node
}
```

`trivia_only` is set when `content_hash` changed but `shape_hash` did not, meaning a whitespace or comment edit.

### 3.5 Required `nimt-core` changes

- **Lossless parse.** Emit anonymous tokens and attach whitespace and comment trivia. Add `render(&AstFile) -> Vec<u8>` and a round-trip test over a fixture corpus.
- **Two hashes.** `content_hash` (BLAKE3, trivia included) and `shape_hash` (xxh3, trivia excluded) replace `subtree_hash`.
- **Flags.** `FLAG_NAMED`, `FLAG_ERROR` (on `ERROR`/`MISSING`, propagated to the enclosing anchor), `FLAG_ANCHOR` (from the `LanguageSpec`).
- **Incremental reparse.** `parse_incremental(old_tree, edits)`, so the editor can reparse on every keystroke. Today's `parse` throws away the tree-sitter `Tree`.
- **Format version bump.** `FORMAT_VERSION` goes to 2. Readers of v1 files stay supported for the web UI.

---

## 4. VCS algorithms

### 4.1 Snapshot (commit)
Working copy → for each changed file: parse to CST → check the round-trip → build anchor `NodeObject`s, bottom-up, writing only hashes not already in the store → match against the parent's anchors → assign NodeIds → compute `Edit`s → write the File, Tree and Change objects. Unchanged files are skipped using an mtime+size cache, so nothing is reparsed.

### 4.2 Matcher (replaces greedy match)
Applied per container (file root or parent anchor), top-down, in this order:
1. **Exact hash.** Same `content_hash` → same NodeId (handles pure moves and reorders).
2. **Same shape.** Same `shape_hash` → same NodeId, recorded as `Update { trivia_only: true }`.
3. **Same kind + name** under the matched parent → same NodeId, then `Update` if the hash differs. Nameless statement anchors use *position among unmatched siblings of the same kind* instead of a name.
4. **Rename / similar.** Same kind, body similarity ≥ 0.8 (dice coefficient over descendant shape hashes, as in GumTree's bottom-up phase) → `Rename`, or an `Update` for nameless statements.
5. **Cross-container / cross-file move.** Unmatched deletes against unmatched inserts in the whole change, by hash and then by similarity → `Move`.
6. Whatever is left → `Insert` / `Delete`.

Matching is pruned top-down: an anchor whose `content_hash` matches its parent version's is skipped along with its whole subtree.

### 4.3 Three-way merge
Anchors are aligned by NodeId across base / ours / theirs:

| base→ours | base→theirs | Result |
|---|---|---|
| unchanged | X | take X |
| X | X (same hash) | take X |
| Update | Update | recurse into child anchors. At a leaf statement, merge the **token sequences** (token-level diff3). If tokens still overlap → `Conflict` |
| trivia-only | Update | take the code change and re-apply ours' trivia where the tokens still align |
| Rename a→b | Update body | rename *and* new body |
| Delete | Update | `Conflict` (delete/modify) |
| Insert | Insert in same container | keep both; order by `after` pointers, ties by ours-first |
| Opaque | Opaque | line diff3 on the text |

The merged CST is rendered by concatenating leaves, so the output is exact without splicing or a printer. `Conflict` nodes are stored *in the commit* as a CST node holding the base, ours and theirs children (jj-style first-class conflicts). The editor renders them as structural conflict widgets. Markers are written to disk only when the working copy is materialized for an external tool or exported to git.

### 4.4 Blame / history
`blame(NodeId)` walks Changes backwards, following that NodeId's `Edit`s, which is O(changes that touched it) with no re-diffing. `history(symbol)` resolves name → NodeId at HEAD, then does the same walk. With statement anchors, blame is per statement, and a `trivia_only` update can be hidden with a flag (`--ignore-format`).

### 4.5 Working copy and op log
As in jj, the working copy is itself a Change that is auto-amended on save. An **operation log** (`.nimt/oplog`) records every ref/working-copy mutation, which gives `nimt undo`. The files on disk are the rendered CST.

---

## 5. Language support

```rust
struct LanguageSpec {
    id: u16,
    ts_language: tree_sitter::Language,
    extensions: &'static [&'static str],
    decl_anchor_kinds: &'static [&'static str],
    stmt_container_kinds: &'static [&'static str],  // children of these are statement anchors
    name_field: &'static str,                        // usually "name"
    highlight_query: &'static str,                   // tree-sitter highlights.scm
}
```

The `Language` enum is replaced by a registry of these specs. Phase 1 covers TS/TSX (existing) and adds Rust (dogfooding: the repo versions itself). Any file without a spec is `FileObject::Opaque`, which diffs as text and still merges via diff3.

---

## 6. Git interop

- **`nimt vcs import <git-repo>`**: replay git history into Changes, parsing each blob into a CST and computing identities during replay. This doubles as the benchmark corpus and as the round-trip test at scale.
- **`nimt vcs export`**: write Changes back as git commits (rendered bytes, with conflicts as markers), so pushing to GitHub works.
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
├── Buffer             Entity: Rope (ropey) + tree_sitter::Tree + CST cache + undo stack
│     edit() → incremental reparse (<1ms typical) → re-anchor → emit BufferEvent
├── EditorView         Render: lines → StyledText runs from highlight query,
│                      cursor/selection, gutter (structural diff markers vs HEAD)
├── OutlinePanel       declaration anchors as a tree (identity + kind), click to jump
├── ChangesPanel       working Change: list of Edits ("~ fn parse", "→ moved validate")
├── HistoryPanel       blame/history for the anchor under the cursor
├── ConflictView       side-by-side anchor conflict, pick ours / theirs / both / edit
└── nimt-store         (no UI) object store + VCS ops, shared with CLI
```

gpui specifics: each panel is an `Entity<T>` implementing `Render`. Buffer changes are broadcast with `cx.emit` / `cx.subscribe`. Parsing and diffing for large files run in `cx.background_executor().spawn`, and results are applied back on the main thread. Text is laid out with gpui's `TextSystem` (`shape_line`), and only visible lines are shaped (`uniform_list` for the line viewport). **gpui is pinned to the crates.io release `gpui = "0.2.2"`** (decided 2026-11-28). Xcode and the Metal toolchain are required on macOS.

### 7.3 Features by priority

| P | Feature | Built on |
|---|---|---|
| 0 | Open/edit/save a file, cursor, selection, scroll, undo | Rope + gpui text |
| 0 | Syntax highlighting from highlight queries | tree-sitter |
| 0 | Gutter: anchors changed vs HEAD (added/updated/moved) | matcher §4.2 |
| 1 | Expand/shrink selection to parent/child node (`alt-↑/↓`) | CST parent/child |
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
| `nimt-core` | existing, extended | Lossless parser, `AstFile` v2, `render`, `LanguageSpec` registry, anchors, flags, incremental parse |
| `nimt-diff` | existing, extended | Matcher (§4.2), `Edit` v2, token-level three-way merge (§4.3) |
| `nimt-store` | **new** | Object store, CST `NodeObject`s, Changes, refs, op log, snapshot, blame, git import/export |
| `nimt-cli` | existing, extended | `nimt vcs init/status/commit/log/diff/merge/blame/import` |
| `nimt-editor` | **new** (binary) | gpui app; depends on core/diff/store |
| `nimt-napi`, `ui/` | existing | Keep working on the named-only view of `AstFile`. The web UI stays a viewer |

---

## 9. Phasing (thin end-to-end slice first)

Option B puts the lossless CST on the critical path, so it moves into Slice 0.

**Slice 0 (thin slice):**
1. `nimt-core`: lossless parse plus `render`, with a round-trip test over the repo's own TS fixtures.
2. `nimt-store`: `File`/`Tree`/`Change` objects, with each file stored as a CST `NodeObject` DAG and no identities yet → `nimt vcs init/commit/log/cat`, where `cat` renders a file from the store.
3. `nimt-editor`: opens a file with highlighting and saves it, and the gutter shows the existing `nimt_diff::diff` against HEAD.

This proves the lossless CST, the store, gpui and the parser fit together.

1. **Identity:** two hashes, flags, statement + declaration anchors, matcher, NodeIds with delta identity maps, `Edit` v2, `nimt vcs diff`.
2. **History:** stored edits, blame/history (`--ignore-format`), plus the editor's History panel and outline.
3. **Merge:** token-level three-way merge, conflict nodes, ConflictView, git export.
4. **Editor depth:** structural selection and commands with intent capture, incremental parse, Rust `LanguageSpec`.
5. **Scale:** git import of a real repo (benchmarks against git: store size, commit time, identity map size), packfiles.

---

## 10. Decisions (2026-11-28)

1. **Source of truth: B, lossless CST.** Text is rendered from the tree and checked on every snapshot.
2. **Store: standalone `.nimt/`**, with git import/export. It can hold first-class conflicts and intent edits.
3. **Anchor granularity: declarations *and* statements inside bodies.** Identity maps are stored as deltas to keep them small (§3.3).
4. **gpui: crates.io `gpui = "0.2.2"`.**

### Phase 1 as built (2026-11-28)
- `ChangeObject.identities` points to a separate `IdentityObject` (full or delta), not an inline `Vec<FileIdentities>`. Files are keyed by path; `PathId` and file-rename detection are deferred, though anchors in a renamed file keep their ids through the change-wide move pass.
- `shape_hash` lives on every `AstFile` node; `content_hash` is computed per anchor (`nimt_core::anchor`) and is separate from the store object hash.
- An extra flag, `FLAG_EXTRA`, marks comments: they are never anchors and never enter `shape_hash`.
- Similarity (§4.2 step 4) is dice over the subtree's code-token multiset; nameless statements try similarity before position.
- `Edit`s are not stored in Changes yet (Phase 2); `nimt vcs diff` derives them from the stored NodeIds.

### Phase 2 as built (2026-11-28)
- `ChangeObject.edits` points to a separate `EditsObject { files: Vec<FileEdits { path, edits }> }` (changed CST files only), edits vs the first parent. A root change stores none: ids unresolved there are blamed on it. `.nimt/format` (version 2) guards the bincode layout; older repos must be re-created.
- Stored edits give every new anchor its own `Insert` (also inside an inserted subtree), so each NodeId has a creating change. `nimt vcs diff` still derives edits and shows only subtree tops.
- Cross-file moves: the top of each subtree arriving from another file is a `Move { new_path }` (also into a new file), and arriving anchors get their Rename/Update edits against the old version (`nimt_diff::anchor::pair_edits`).
- Blame: a line's owners are the innermost anchors of the tokens on it (blank lines: the next token's anchor, `nimt_core::anchor::line_owners`); the line shows the newest change among them. `Insert`/`Update`/`Rename`/`Opaque` count, `Move` does not; `--ignore-format` also skips trivia-only updates.
- History covers the anchor and its descendants, tracked forward from its creation (Insert/Move in adds, Move out/Delete removes), so deleted child statements appear. A statement's history does not include moves of its enclosing declaration. Symbols are dotted declaration names (`A.run`; a wrapper such as `export` counts once) or `:LINE`.
- Merge commits: first parent only (Phase 3).
- Editor: `OutlinePanel` and `HistoryPanel` entities in a right sidebar. The History panel carries HEAD's ids onto the buffer with the matcher on every edit (`working_anchors_from`, HEAD anchors cached until save). New anchors show "not committed yet".

### Phase 3 as built (2026-11-28)
- Branches are **bookmarks** (`.nimt/refs/bookmarks/<name>`); `.nimt/BOOKMARK` names the active one, which commits and merges advance. `checkout` needs a clean working copy. Revisions resolve over every change reachable from HEAD and the bookmarks.
- **Merge** (`nimt_diff::merge`): change-wide, anchors aligned by NodeId across files. Every anchor's own item sequence (tokens and child slots) and each file root (`AnchorTree.root_own`, ending with an EOF trivia token) goes through diff3. Tokens compare by kind and text; leading trivia comes from the side that changed it (ours on a tie), so a reformat on one side and a code change on the other both survive. Both sides inserting only child anchors at one point keeps both, ours first. The result is rendered from the items, reparsed, and stored through the normal commit path with the merged ids preassigned (or re-matched against ours if the anchor kinds don't line up). Error regions are merged as tokens like everything else, not as lines. Text files use line diff3 (`merge_lines`).
- **Conflicts** are stored in the merge change as `FileObject::Conflicted { view, conflicts }`. `view` is the file with ours' side in each region; `Conflict { id, start, end, base, ours, theirs }` is a byte range of the view plus each side's text. This replaces the `ConflictAt`/`ConflictSide` enums from the proposal (regions never outlive their view, so ranges are enough), and there is no `CstItem::Conflict`. A conflicted anchor is frozen to ours' version in the view. For delete/modify it is ours' version, or an empty region when ours deleted it; the deleting side is given the base version back so the merge keeps the other side's edits. A conflict inside another conflict's region folds into it. A root conflict, or one with no place in the view, becomes a whole-file conflict. `read_file` (`cat`, checkout, export) renders diff3-style markers; `read_view` (identities, matching, blame, diff) uses the view.
- Commit after a conflicted merge: a file byte-identical to its marker rendering keeps its conflicts; a file that still has a `<<<<<<< ours` line is refused; otherwise it is matched against the view as usual. Ids of anchors that exist only inside theirs' side are new after resolution.
- Merge commits store edits vs the first parent. **Blame**: at a merge, an id edited there whose anchor object equals the second parent's follows the second parent. **History**: the second parent's changes to the anchor (not reachable from the first parent) are listed before the merge, and the merge's own entry is dropped when the anchor came over unchanged. The merge base is a common ancestor that isn't an ancestor of another one (for criss-cross histories, the one nearest to theirs).
- **Git export** (`nimt vcs export <git-dir> [-b B]…`, in nimt-cli): oldest-first git commits with rendered trees (conflicts as markers), author name plus a placeholder email, and a `Nimt-Change-Id` trailer. Bookmarks become `refs/heads/*` (HEAD as `main` when there are none). `.nimt/git-export` maps changes to commits, so exports are incremental.
- **Editor**: `conflicts` (lib, tested) parses marker blocks from the buffer and resolves a block to ours / theirs / both / base. `ConflictPanel` shows ours and theirs side by side above the Outline whenever the buffer has blocks; a pick is one undoable edit.

### Phase 4 as built (2026-11-28)
- **Rust**: `Language::Rust` (id 3), `spec::RUST` (tree-sitter-rust 0.23). Items, `impl` blocks, fields, variants, `use`, and statements in `block` / `declaration_list` / `source_file` are anchors; `impl Foo` is named by its type. New `LanguageSpec.attached_prefix_kinds`: `#[...]` attributes attach to the following item like doc comments. Every `.rs` file in this repo round-trips.
- **Incremental parse**: `nimt_core::incremental::IncrementalParser` keeps the tree-sitter tree (`edit` + `reparse`; `parser::ast_from_tree` builds the `AstFile`). The editor highlights from it on every keystroke; the gutter diff (background executor) and the side panels (main thread) run 150 ms after the last edit. Anchors are still built from a full `AstFile`.
- **Structural selection and commands** (`select`, `commands`): grow/shrink selection by syntax node; move the anchor under the cursor past its sibling (swapping texts, separators stay in place); delete it (whole lines when alone on them); file-local rename by identifier text.
- **Intent capture**: `.nimt/intents` holds `IntentLog { head, intents: Vec<Intent { path, id, kind, locate }> }`, `Locate::Name(new name)` for renames and `Locate::Shape(shape hash)` for moves (the planned content hash would change with the moved anchor's leading whitespace). Commit, after the matcher, pins the single anchor of that kind and name/shape in the file to the intent's id (`identity::apply_pins`); a log for another HEAD, an id unknown at the parent, or an ambiguous match is ignored. Commit, checkout and fast-forward clear the log. Nothing new is stored in changes.

### Phase 5 as built (2026-11-28)
- **Packs**: each commit, merge or imported git commit writes its new objects as one pack (`packs/pack-*.pack` + `.idx`, index `NIMTIDX2`), fsynced once each before HEAD moves; loose objects (format 2) are still read. Entries are grouped into ~256 KiB zstd blocks, so small CST node objects compress together; reads go through a 32-block cache. Opaque files are stored as zstd "patch-from" deltas against the previous version of the same path, and full identity checkpoints against the previous checkpoint (chains ≤ 50, used when < 80 % of compressing alone). Object hashes and encoding are unchanged. `nimt vcs gc` repacks everything into one pack (no pruning); imports merge small packs past 32. `.nimt/format` is 3.
- **Commit path**: `Repo::commit_files` commits in-memory files (used by import). Files unchanged from the parent copy its identity entries without parsing; working-copy commits skip reading unchanged files via `.nimt/stat-cache` (mtime + size, 2 s racy window). Merge commits match still-new anchors against the second parent too.
- **Git import**: `nimt vcs import <git-dir> [-b B]… [-n N]` replays history oldest first (tree diff against the first parent), maps parents, strips `Nimt-Change-Id` trailers, derives change ids from git oids, creates bookmarks, and resumes from `.nimt/git-import`. Symlinks and submodules are skipped. Import → export reproduces git tree ids.
- **Benchmarks** (vpg-platform, oldest 1500 of 8790 commits, release build, M-series Mac; `nimt vcs stats`):

  | | git | nimt |
  |---|---|---|
  | total on disk | 282 MiB (blobs 279, trees 1.8, commits 0.5) | 357 MiB |
  | TS/TSX source | 5.1 MiB (blobs, 81.7 MiB raw) | 33 MiB nodes + 12 MiB identities + 3 MiB edits |
  | other files | ~274 MiB | 297 MiB file objects (1.6 GiB raw, mostly a committed 60 MB binary and JSON) |
  | import | — | 627 s; per commit median 180 ms, p95 0.9 s, max 11 s; 2.2 GB peak RSS |

  Full identity checkpoints went from 44 MiB to 6 MiB once stored as deltas, so the checkpoint interval stays at 64. The CST representation of source is about 7× git's delta-compressed blobs; the next steps there are a token dictionary in `NodeObject` (kind strings are repeated per token) and deltas for node objects against the previous version of the same anchor.

### Remaining open questions
- ~~Trivia attachment~~ **Resolved (Phase 1):** yes. A comment that starts its own line directly above a declaration anchor, with no blank line between, belongs to that declaration (`LanguageSpec.doc_comment_kinds`). It moves with it, and editing it is a trivia-only update. Other comments stay where they are.
- ~~Checkpoint interval~~ **Resolved (Phase 5):** stays 64; full checkpoints are pack deltas (44 → 6 MiB at 1500 commits of vpg-platform).
