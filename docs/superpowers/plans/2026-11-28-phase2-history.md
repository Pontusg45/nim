# Phase 2: History — plan (2026-11-28)

Spec: `docs/superpowers/specs/2026-11-16-editor-and-ast-vcs-design.md` §3.1, §4.4, §7, §9.
Branch: `t3/history-phase-2`. Data model approved 2026-11-28.

## Data model

```rust
struct ChangeObject { …, identities: Hash, edits: Hash }   // new field
enum Object { …, Edits(EditsObject) }
struct EditsObject { files: Vec<FileEdits> }              // changed CST files, sorted by path
struct FileEdits  { path: String, edits: Vec<nimt_diff::anchor::Edit> }
```

- Edits are vs the first parent, computed in `Repo::commit` from the trees and ids
  the identity pass already has (same per-file code as `Repo::diff`, plus the
  cross-file `Move { new_path }` fold).
- Stored edits also hold an `Insert` for every *nested* new anchor (an anchor
  not present anywhere on the old side of the change whose parent is new too),
  so every id has a creating change. Display code hides an Insert whose parent
  is inserted in the same change.
- Root change stores an empty `EditsObject`: ids unresolved at the root are
  blamed on it.
- `.nimt/format` holds the store format version (`2`); `Repo::open` rejects
  other values. Slice 0 / Phase 1 repos must be re-initialised (bincode
  layout changed).
- `FileEdits.structural` from the proposal is dropped: only CST files get
  entries, which is all blame/history read.

## Semantics

- **blame(rev, path, ignore_format):** walk first parents from `rev`; an id is
  resolved at the first change with `Insert`/`Update`/`Rename`/`Opaque` on it
  (`Move` never counts; `Update { trivia_only }` skipped with
  `ignore_format`). Per line: owners = innermost anchors of tokens whose text
  starts on the line (blank line: owner of the token whose leading trivia
  covers it); the line's change = newest change among its owners; no owner →
  `-`.
- **history(rev, id, ignore_format):** walk back to the id's creating change
  (or root), seed descendants from the identity map there, replay forward
  keeping the descendant set (Insert/Move into → add; Move out/Delete →
  remove), and report every change with an edit on the id or the set.
- Merges: first parent only (Phase 3 revisits).

## Tasks

### Slice 1 — stored edits + blame (thin end-to-end)
1. `nimt-core::anchor::line_owners(ast, tree) -> Vec<Vec<usize>>`, with test.
2. `nimt-store`: `EditsObject`/`FileEdits`, `ChangeObject.edits`,
   `Object::Edits`, `.nimt/format`; shared `change_edits` helper used by
   `commit` and `diff`; nested inserts; `Repo::edits(change)`.
3. `nimt-store::history`: `Repo::anchors(rev, path)`, `Repo::blame`.
4. `nimt-cli`: `nimt vcs blame <file> [--rev R] [--ignore-format]`.
5. CLI test over 4 commits: insert, body edit, reformat-only, move to another file.

### Slice 2 — history
6. `Repo::resolve_symbol(rev, path, "Foo.bar" | ":line")`, `Repo::history`.
7. `nimt vcs history <file> <symbol|:line> [--ignore-format]`; tests incl.
   deleted child statement and cross-file move.

### Slice 3 — editor
8. `Repo::anchors` for working-copy bytes (carry HEAD ids, new anchors flagged
   uncommitted).
9. `OutlinePanel` (decl anchors, nested, click → jump), right sidebar.
10. `HistoryPanel` for the anchor under the cursor, ignore-format toggle.
11. Docs: spec §10 "Phase 2 as built", README.

## Status (2026-11-28)
Slices 1–3 done. Editor verification: lib logic is tested (`outline_test`,
`history_panel_test`); in the running app the History panel loads the right
history at startup (`NIMT_EDITOR_TRACE=1`). Screenshots and synthetic
keystrokes are blocked for the agent (macOS permissions), so layout and
click/cursor interaction need a manual check. gpui's `test-support` feature
can't be used: its `git2` conflicts with nimt-cli's.

## Known limitations (carried)
- CST→opaque with a moved-out anchor shows as Insert, not Move.
- Commit fsyncs every object.
- History panel re-parses and re-matches the buffer on every keystroke (same
  as the gutter; incremental parse is Phase 4).
