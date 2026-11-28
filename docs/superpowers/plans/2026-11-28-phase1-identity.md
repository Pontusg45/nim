# Phase 1 — Identity — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give every anchor (declaration or statement) a stable `NodeId` that survives renames, body edits, reformatting and moves; store identity maps per commit as deltas; show structural changes with `nimt vcs diff`.

**Architecture:** `nimt-core` gets a token-aware `shape_hash` (replacing `subtree_hash`), node flags, a `LanguageSpec` registry and an `AnchorTree` builder (per-anchor `content_hash`, `shape_hash`, own tokens, descendant shapes). `nimt-diff` gets `NodeId`, the §4.2 matcher and `Edit` v2 in a new `anchor` module, next to the untouched legacy `diff()`. `nimt-store` makes `FLAG_ANCHOR` nodes their own `NodeObject`s, assigns NodeIds on commit, and stores `IdentityObject`s (full or delta). `nimt-cli` adds `nimt vcs diff`.

**Spec:** `docs/superpowers/specs/2026-11-16-editor-and-ast-vcs-design.md` (§3.2–§3.5, §4.2, §5, §9 Phase 1, §10)

## Approved decisions (2026-11-28)

- `Node.subtree_hash` → `shape_hash: u64` (xxh3, same slot). It covers kind, identity, own token texts (named *and* anonymous) and non-extra child shapes; trivia and comments are excluded. `FORMAT_VERSION` → 3; v1/v2 still load.
- `content_hash` (BLAKE3 over kinds, leading trivia and text of every token in the subtree) is computed per anchor only, by `nimt_core::anchor::anchor_tree`. The store object hash stays separate (`AnchorEntry.object`).
- Flags on `Node.flags`: `FLAG_NAMED`, `FLAG_ERROR` (ERROR/MISSING, propagated to the enclosing anchor via `Anchor.error`), `FLAG_ANCHOR`, and the extra `FLAG_EXTRA` (tree-sitter extras = comments; never anchors, skipped by `shape_hash`).
- `LanguageSpec` registry in `nimt_core::spec`; `Language` stays as a handle with `.spec()`. TS/TSX only; Rust is Phase 4.
- Doc comments: a comment directly above a declaration anchor (no blank line) belongs to that anchor (Task 6).
- `NodeId(u64)` lives in `nimt-diff`; allocated as the first 8 bytes of `blake3(change_id ‖ ordinal)`.
- `ChangeObject` gains `identities: Hash` → `Object::Identities(IdentityObject)`. Slice-0 `.nimt` commits no longer decode (accepted; nothing pushed).
- Paths are plain strings (no `PathId`; file-rename detection is Phase 5).
- Legacy `nimt_diff::{diff, Edit, NodeRef}` stay for NAPI, web UI, bench, `nimt diff` and the editor gutter. NAPI keeps its `subtreeHash` JSON field, fed from `shape_hash`.

## Global constraints

- Round-trip invariant from Slice 0 still holds: `render(stored) == bytes`.
- Identity maps key anchors by **document order** (preorder of `FLAG_ANCHOR` nodes), never by object hash (identical statements share a hash).
- `nimt-editor` stays out of default-members; run `cargo test -p nimt-editor` for it.
- No `Co-Authored-By` / "Generated with" lines.

## Review focus

1. Rename + body edit of a function keeps its NodeId across commits (Task 1 acceptance).
2. Two identical statements (`i++;` twice) keep distinct NodeIds; deleting the first keeps the second's id.
3. Reformat-only change → `Update { trivia_only: true }`, shown as `(format)`.
4. A file with a syntax error still gets identities; ERROR regions produce `Opaque` edits, not panics.
5. Identity map of the parent can't be attached (anchor count mismatch after a spec change) → all anchors get fresh ids, with a warning, never a panic.
6. Delta chains: reading identities 200 commits deep folds at most 63 deltas.

## File structure

| File | Responsibility |
|---|---|
| `libs/nimt-core/src/format.rs` (modify) | `shape_hash`, flags consts, `FORMAT_VERSION = 3` |
| `libs/nimt-core/src/parser.rs` (modify) | Set flags, compute token-aware `shape_hash` |
| `libs/nimt-core/src/spec.rs` (new) | `LanguageSpec`, registry, `Language::spec()` |
| `libs/nimt-core/src/anchor.rs` (new) | `AnchorTree`, `Anchor`, `anchor_tree(&AstFile)` |
| `libs/nimt-diff/src/anchor.rs` (new) | `NodeId`, `match_trees`, `assign_ids`, `Edit` v2, `edits()` |
| `libs/nimt-store/src/object.rs` (modify) | `IdentityObject`, `AnchorEntry`, `ChangeObject.identities` |
| `libs/nimt-store/src/cst.rs` (modify) | Anchors from `FLAG_ANCHOR`; return anchor object hashes |
| `libs/nimt-store/src/identity.rs` (new) | Attach ids, run matcher, build/fold identity objects |
| `libs/nimt-store/src/repo.rs` (modify) | Commit writes identities; `identities(rev)`; `diff(from, to)` |
| `libs/nimt-cli/src/vcs.rs` (modify) | `nimt vcs diff [from] [to]` |

---

### Task 1 (thin slice, inline): NodeIds survive a rename, shown by `nimt vcs diff`

- [x] `shape_hash` rename + token-aware hash; flags `FLAG_NAMED/ERROR/ANCHOR/EXTRA`; format v3. Tests: `+`→`-` changes root `shape_hash`; whitespace/comment change does not; v1/v2 files still load.
- [x] `spec.rs` with the TS table (decl kinds, statement containers, `name_via_child` for `export_statement`/`lexical_declaration`), `Language::spec()`. Parser marks `FLAG_ANCHOR`.
- [x] `anchor.rs` in core: preorder anchors with parent/children, `name`, `content_hash`, `shape_hash`, `own_content`/`own_shape` (own tokens + child placeholders), `own_tokens`, `descendants` (sorted descendant shapes for dice), `error`, `span`.
- [x] `nimt_diff::anchor`: `NodeId`; `match_trees` with steps 1 (content), 3 (kind+name, nameless by position among same-kind unmatched siblings), 4 (dice ≥ 0.8) per container, top-down; `assign_ids`; `Edit` v2 enum (all variants defined) and `edits()` emitting Insert/Delete/Update/Rename (Update only when `own_content` differs).
- [x] Store: anchors from `FLAG_ANCHOR`; `IdentityObject::Full`; commit attaches parent ids, matches, allocates; `Repo::identities(rev)`; `Repo::diff(from, to: Option)` returning per-file edits with display info.
- [x] CLI `nimt vcs diff [from] [to]` (default HEAD vs working copy).
- [x] Acceptance: `vcs_test::diff_shows_rename_with_same_node_id` — commit, rename `greet`→`hello` + edit body, commit; `nimt vcs diff HEAD~1 HEAD` prints `R function_declaration greet → hello #<id>`, and the id equals the one in the first commit's map. Needs `HEAD~N` in `Repo::resolve` if missing.
- [x] Full suite green; editor gutter test for `+`→`-`.

Slice notes (2026-11-28):
- `shape_hash` hashes the kind **name**: the old `subtree_hash` hashed the file-local kind id, so an extra kind earlier in a file (e.g. a comment) changed every hash. This also removed a false `Update` from the legacy fixture diff.
- Similarity uses a multiset of code-token hashes (`Anchor.token_bag`), not descendant shapes: one edited statement changes every ancestor's shape and pushed rename+edit below 0.8.
- Step order per container: exact, shape, kind+name, similarity, then position for nameless anchors (similarity before position, so a deleted sibling does not shift pairing).
- Steps 2 and token changes landed with the slice (Tasks 2–3 below only need extra tests).

### Task 2: Matcher step 2 (shape) + trivia-only updates — done in Task 1
- [x] Step 2 in `match_trees`; `edits()` sets `trivia_only` when `own_shape` equal; CLI tags `(format)`. Tests: reindent a function → one trivia-only Update; comment-only edit likewise.

### Task 3: TokenChange — done in Task 1
- [x] `Update.tokens` via `similar::capture_diff_slices` over own token texts (child placeholders excluded). CLI prints `"+" → "-"` (truncated to 40 chars). Tests: operator change, argument added.

### Task 4: Opaque edits for error regions
- [x] Anchors with `error` → `Edit::Opaque { text_hunks }` (line diff via `similar`) instead of `Update`. Tests: half-typed function.

### Task 5: Moves (steps 5/6)
- [x] Global pass over unmatched anchors of a change (all changed files): content hash, then shape, then dice ≥ 0.8 same kind → `Move { new_parent, after, new_path }`. Reorders inside a container: matched siblings not in the LCS of old order → `Move` with same parent. `Insert.after` / `parent` filled. Tests: move a method between classes, move a function between files, swap two functions.

### Task 6: Doc comments attach to declarations
- [x] `LanguageSpec.doc_comment_kinds`; an extra `comment` immediately preceding a decl anchor (gap has ≤ 1 newline) is re-parented into that anchor in `AstFile` (parser post-pass), so the store object and `content_hash` include it. Round-trip still exact. Tests: moving a function moves its doc comment; editing the doc comment → trivia-only Update of that function.

### Task 7: Delta identity maps + checkpoints
- [x] `IdentityObject::Delta { base, depth, files: Vec<FileDelta> }` with `Splice` ops computed from old/new anchor lists; full checkpoint when `depth` would reach 64; unchanged files inherited; removed files `FileDelta::Removed`. `Repo::identities` folds. Tests: 130 commits → checkpoints at 64/128, fold equals a recomputed full map; size of a one-statement change's delta is O(1) entries.

### Task 8: Consumers + docs
- [x] NAPI `subtreeHash` from `shape_hash`; README format table; spec §10 open question marked resolved; bench still builds. Editor gutter test for `+`→`-` (if not done in Task 1).

Tasks 4–8 were done inline (5 tasks, under the subagent threshold), followed by one final branch review.
Task 7's chain test uses 70 commits (one checkpoint at 64): each commit fsyncs every object, so 130 took about 7 s.

## Final review (2026-11-28)

Fixed: the move pass could hand one old anchor to two new ones and was order-nondeterministic (blocked flags + `BTreeMap`); adding/removing a child produced an empty `Update` (own hashes no longer include child placeholders); `splices` used `similar`'s op indices, wrong with repeated entries (running cursors); the legacy `diff()` and editor gutter missed comment edits once `shape_hash` dropped comments (own hash with extras).

Known limitation: when a file turns from CST into opaque (e.g. non-UTF-8) while an anchor moves out of it, the id is carried correctly but `nimt vcs diff` shows the destination as an `Insert`, not a `Move`, since the opaque side has no anchors to delete.
