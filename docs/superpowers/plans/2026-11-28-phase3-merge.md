# Phase 3: Merge — plan (2026-11-28)

Spec: `docs/superpowers/specs/2026-11-16-editor-and-ast-vcs-design.md` §4.3, §6, §7, §9.
Branch: `t3/merge-phase-3`. Data model approved 2026-11-28 (jj-style conflicted
merge changes, conflicts as an overlay on a stored file, bookmarks now).

## Data model

```rust
// .nimt/refs/bookmarks/<name>  → change hash; .nimt/BOOKMARK → active bookmark name (may be absent)
enum FileObject { Cst{..}, Opaque{..}, Conflicted { view: Hash /* FileObject */, conflicts: Vec<Conflict> } }   // slice 2
struct Conflict { at: ConflictAt, base: Option<ConflictSide>, ours: Option<ConflictSide>, theirs: Option<ConflictSide> }
enum ConflictAt { Anchor { id: NodeId }, Insert { parent: Option<NodeId>, after: Option<NodeId> }, Lines { start: u32, end: u32 }, WholeFile }
enum ConflictSide { Anchor { object: Hash, ids: Vec<AnchorEntry> }, Text(String), File(Hash) }
```

- A merge is a `ChangeObject { parents: [HEAD, theirs] }`, written at once
  (with conflicts if any). Its `edits` are vs the first parent, as for any change.
- `AnchorTree` gains `root_own: Vec<OwnItem>` (tokens outside every anchor plus
  root anchor slots, ending with the EOF trivia) so a tree renders to its exact
  bytes from own items alone.

## Merge algorithm (`nimt_diff::merge`)

- Change-wide: every file changed on either side goes in with its base / ours /
  theirs `(AnchorTree, ids)`. Anchors are keyed by NodeId across all files;
  each file root is a pseudo-anchor.
- Each anchor's own item sequence (tokens and `Child(id)` slots) is merged with
  diff3. Tokens compare by (kind, text, trivia); leading whitespace of an
  aligned token is taken from the side that changed it (ours on a tie). Both
  sides inserting only child slots at the same point: keep both, ours first.
  Any other overlap → conflict on that anchor.
- Post-checks: an id that one side removed while the other changed its
  content (delete/modify) → conflict; an id placed twice (move/move) → conflict.
- Output per file: rendered text and the ids of its anchors in preorder,
  or a conflict list. The repo parses the text, attaches the ids when the
  anchor kinds line up (else re-matches against ours with a warning), and stores
  it through the normal commit path (`store_identities` with preassigned ids).
- Non-CST files: one-sided change wins; both changed → line diff3 (slice 3),
  conflict until then.

## Blame / history through merges

- `last_touched`: at a merge change, an id with an edit there whose anchor object
  equals parent 2's follows parent 2; other ids continue on parent 1.
- `history`: for a merge on the first-parent chain whose edits touch the
  anchor, add the anchor's history on parent 2 limited to changes not reachable
  from parent 1; drop the merge's own entry when the anchor's object equals
  parent 2's.

## Tasks

### Slice 1 — clean merge, thin end-to-end
1. `nimt-core`: `AnchorTree.root_own` + `render_anchor_tree`, round-trip test.
2. `nimt-store`: bookmarks (`bookmark`, `bookmarks`, active bookmark moved by
   commit/merge), `resolve` over all reachable changes + bookmark names,
   `checkout(rev)` (clean working copy required), `merge_base`.
3. `nimt-diff::merge`: change-wide three-way merge (diff3 on own items), tests.
4. `nimt-store`: `Repo::merge(rev, message, author)` → fast-forward or merge
   change; refuses on conflicts for now. `store_identities` with preassigned ids.
5. Blame and history through merges.
6. `nimt-cli`: `nimt vcs checkout|bookmark|merge`, `log` marks merges; CLI test:
   branch, edit different functions on both sides, merge, blame shows both.

### Slice 2 — conflicts
7. `FileObject::Conflicted` + `Conflict*`; merge writes conflicted changes;
   `read_file`/`cat`/checkout render markers; `stored_anchors` uses the view.
8. Commit after a conflicted merge: unchanged marker file keeps its conflicts,
   edited file with markers → error, otherwise normal. `nimt vcs status` lists conflicts.

### Slice 3 — finer merging
9. Opaque files and error regions: line diff3. Move vs update/move/delete cases.

### Slice 4 — git export
10. `nimt vcs export <git-dir> [--bookmark B]…` in nimt-cli (`git2`):
    oldest-first commits, rendered trees (conflicts as markers),
    `Nimt-Change-Id` trailer, bookmarks → `refs/heads/*`, `.nimt/git-export` map.

### Slice 5 — editor + docs
11. `conflict_view` lib model (regions of the open file, pick ours/theirs/both
    → buffer edit) + `ConflictView` panel.
12. Docs: spec §10 "Phase 3 as built", README.

## Status
- Slice 1 done (2026-11-28): `AnchorTree.root_own` + `render_anchor_tree`;
  `nimt_diff::merge::merge_change`; bookmarks, `checkout`, `merge_base`,
  `Repo::merge` (fast-forward / merge change, refuses on conflicts);
  blame/history through second parents; `nimt vcs bookmark|checkout|merge`,
  `log` shows bookmarks and merges.
- Slice 2 done (2026-11-28): `FileObject::Conflicted { view, conflicts }` with
  `Conflict { id, start, end, base, ours, theirs }` (byte range of ours' side
  in the view, each side's text) instead of the `ConflictAt`/`ConflictSide`
  enums: simpler, and regions never outlive their view. The merge engine
  freezes a conflicted anchor to ours' version in the view (delete/modify:
  ours' version, or an empty region when ours deleted it); a conflict inside
  another one's region folds into it; a root conflict or one with no place in
  the view becomes a whole-file conflict. `read_file`/`cat`/checkout render
  diff3-style markers; `read_view` (matching, blame, diff) uses the view.
  Commit keeps a conflict while the file equals its marker rendering, errors
  on leftover `<<<<<<< ours` lines, and otherwise matches against the view.
  `nimt vcs status`.
- Slice 3 done: `merge_lines` (line diff3) for text files, with per-hunk
  conflicts. Error regions inside anchors merge as tokens (finer than lines).
  Tests for move+edit and move vs delete.
- Slice 4 done: `nimt vcs export` (nimt-cli `export.rs`).
- Final review fixes: a whole-file conflict from delete-vs-modify is reported;
  binary files get no markers; text-hunk sides keep leading blank lines;
  removals before writes; export keeps mappings for other targets; bookmark
  names git rejects (`*.lock`, trailing `.`, `/.`) are refused.
- Slice 5 done: editor `conflicts` module + `ConflictPanel` (shown above the
  Outline when the buffer has marker blocks). In the running app the panel finds
  the blocks (`NIMT_EDITOR_TRACE=1` prints `conflicts: N block(s)`); clicking
  the buttons and the layout still need a manual check (no screen or keystroke
  permissions for the agent).

## Known limitations
- After resolving, anchors that existed only inside theirs' conflict side get new ids.
- `conflicted_files` loads every file object of HEAD on each commit (O(files)).
- A trivia tie (both sides changed the same token's leading whitespace) takes ours, without a conflict.
- Criss-cross merges use one merge base (no recursive merge base).
- Export writes a placeholder email; nimt has no email field.
- Exec-bit conflicts take ours.
- Binary files changed on both sides keep ours and report it (no markers, not stored as a conflict).
- Markers always start a line, so a conflict in an inline anchor (e.g. a statement inside a one-line
  arrow body) gets line breaks added around it; they stay in the resolved text.
- Marker parsing (editor, commit check) is line-based like git's: a content line that is exactly
  `=======` or `<<<<<<< ours` confuses it.
- Merge/checkout write the working copy before the commit; an I/O error midway leaves it dirty
  (removals now go first, so a directory turning into a file works).
