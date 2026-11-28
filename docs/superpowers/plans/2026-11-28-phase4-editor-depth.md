# Phase 4: Editor depth — plan (2026-11-28)

Spec: `docs/superpowers/specs/2026-11-16-editor-and-ast-vcs-design.md` §3.5, §5, §7, §9.
Branch: `t3/editor-phase-4`. Data model approved 2026-11-28 (rename is text-based, file-local).

## Data model

```rust
// nimt-core
enum Language { TypeScript, Tsx, Rust }           // Rust = id 3, spec::RUST
struct IncrementalParser { parser, tree: Option<Tree>, lang }   // edit(range, new_len) + reparse(text)

// .nimt/intents (bincode), cleared by commit / checkout / merge
struct IntentLog { head: Option<Hash>, intents: Vec<Intent> }   // ignored when HEAD moved
struct Intent { path: String, id: NodeId, kind: String, locate: Locate }
enum Locate { Name(String), Content([u8; 32]) }
```

- At commit, each intent pins the single new anchor in `path` with `kind` and the
  given name / content hash to `id` (matcher `hints`); ambiguous → skipped.
- Editor: highlighting and structural selection use the incremental tree on
  every keystroke; gutter / outline / history / conflicts run on a background
  task, debounced ~150 ms, newest result wins.

## Tasks

### Slice 1 — Rust LanguageSpec (thin slice)
1. `tree-sitter-rust`; `Language::Rust`, `spec::RUST`; update every `Language` match.
2. Round-trip test over the repo's own `.rs` files; anchor kinds test.
3. Editor highlighting for Rust; CLI test: commit/diff/blame a `.rs` file.

### Slice 2 — incremental parse + background anchors
4. `nimt_core::incremental::IncrementalParser`, test vs full parse.
5. Editor: buffer edits feed the parser; highlight from the tree; debounced
   background recompute of gutter / panels.

### Slice 3 — structural selection
6. `select::expand/shrink` (lib, tested) on the tree; `alt-up` / `alt-down`.

### Slice 4 — move up/down, delete node, intents
7. `commands::{move_anchor, delete_anchor}` (lib, tested): text edit + intent.
8. `nimt-store`: `IntentLog` read/append/clear; matcher hints in `store_identities`.

### Slice 5 — rename (file-local, text-based)
9. `commands::rename` (identifier tokens with the declaration's name) + `Locate::Name` intent.
10. Test: rename + large body change keeps the id through commit.

### Slice 6 — docs
11. Spec §10 "Phase 4 as built", README.

## Status
- Slice 1 done: `Language::Rust` (id 3, tree-sitter-rust 0.23, ABI-compatible
  with tree-sitter 0.24), `spec::RUST`. New `LanguageSpec.attached_prefix_kinds`:
  `#[...]` attributes attach to the following item like doc comments and stop
  being anchors. Every `.rs` file in the repo round-trips (CST render and
  anchor own-item render). Editor highlights Rust with the grammar's query.
- Slice 2 done: `nimt_core::incremental::IncrementalParser` (`edit`, `reparse`,
  `reset`, `ast`; `parser::ast_from_tree`), tested against full parses.
  Editor: highlighting from the edited tree on every keystroke (undo/redo reset
  it); gutter + panels run 150 ms after the last edit, the gutter diff on the
  background executor, stale generations dropped. Outline/History/Conflicts
  work stays on the main thread after the debounce (HistorySource owns the
  repo and caches). The debounce path is not exercised by tests (no gpui
  test-support); startup verified in the app on a Rust file.
- Slice 3 done: `select::{expand, SelectionStack}` (lib, tested) on the
  incremental tree; `alt-up` / `alt-down` (`ExpandSelection` /
  `ShrinkSelection`). Key handling in the app not checked (no keystrokes).
- Slice 4 done: `commands::{move_anchor, delete_anchor}` (lib, tested; TS and
  Rust). `nimt_store::intent` (`.nimt/intents`, bincode `IntentLog`; cleared by
  commit, checkout, fast-forward). `Locate::Shape(u64)` replaces the planned
  `Content([u8; 32])`: a move changes the anchor's leading whitespace, so its
  content hash changes but its shape does not. Commit pins each intent's single
  matching anchor to its HEAD id (`identity::apply_pins`, after the matcher;
  an anchor that held the id gets a fresh one). Editor: `alt-shift-up/down`
  move, `cmd-shift-k` delete; the History source records the intent.
  Deleting an inline anchor (object property) leaves its separator.
- Slice 5 done: `commands::{identifier_at, rename_target, rename_all}`
  (identifier tokens by text, file-local, no scopes). Editor: F2 selects the
  identifier and starts a rename session; the user retypes it; Enter renames
  the other occurrences (one undo step) and records a `Locate::Name` intent for
  the declaration (looked up in the text from when F2 was pressed); Escape
  cancels. Test: rename + full body rewrite keeps the id through commit.
- Slice 6 done: README key table, spec §10 "Phase 4 as built".
- Final review fixes: delete takes a list item's trailing comma; Rust
  attributes attach to any anchor (statements too), not only declarations;
  a move that would add syntax errors (a block's tail expression) is refused;
  lifetimes are not renamed; a rename session ends on any edit outside its
  occurrence, and Enter outside it is a normal newline.

## Known limitations
- Rename is text-based: shadowed or unrelated identifiers with the same name
  are renamed too; strings and comments are not.
- Outline / History / Conflicts updates still run on the main thread (after
  the 150 ms debounce); only the gutter diff is on a background thread.
- Undo/redo reparse from scratch (their ranges are not tracked).
- An intent log is matched only by HEAD: if HEAD returns to an earlier change
  without a commit/checkout/fast-forward, old intents apply again; undoing a
  command does not remove its intent (pins need a unique kind+name/shape match).
- Key bindings and the rename session are not checked in the running app
  (no keystroke permissions for the agent); the logic is tested in the lib.
