# Slice 0 — Lossless CST, Object Store, gpui Editor — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Prove that a lossless CST, a content-addressed `.nimt/` store and a gpui editor fit together. You can commit a directory with `nimt vcs commit`, read any file back byte for byte with `nimt vcs cat`, and open a file in `nimt-editor` with highlighting and a gutter showing changes against HEAD.

**Architecture:** `nimt-core` keeps every token and the text in front of it in a side table on `AstFile`, so `render_source(ast)` rebuilds the source exactly. A new `nimt-store` crate turns that into content-addressed CST objects (one object per top-level statement in this slice), plus File/Tree/Change objects, and keeps HEAD. `nimt-cli` gets `nimt vcs …` commands. A new `nimt-editor` crate holds pure, tested logic (buffer, highlighting, gutter) and a thin gpui view.

**Tech Stack:** Rust 2021, tree-sitter 0.24, tree-sitter-typescript 0.23, tree-sitter-javascript 0.23.1 (highlight queries only), blake3, zstd, serde + bincode 1.3, ignore, ropey 1.6, gpui 0.2.2 (crates.io).

**Spec:** `docs/superpowers/specs/2026-11-16-editor-and-ast-vcs-design.md` (§3.1, §3.2, §4.1, §7, §9 Slice 0)

## Global Constraints

- gpui pinned exactly: `gpui = "=0.2.2"`. Its own example `examples/input.rs` (in `~/.cargo/registry/src/*/gpui-0.2.2/`) is the reference for text input, `EntityInputHandler`, actions and key bindings.
- Round-trip invariant: `render(stored) == bytes_on_disk` for every committed file. On any failure the file is stored as `FileObject::Opaque` with its raw bytes. Data is never lost.
- Hashes: BLAKE3, 32 bytes, computed over the **uncompressed** serialized object. Objects are zstd-compressed on disk at `.nimt/objects/<2 hex>/<62 hex>`.
- `AstFile.nodes` stays **named-only**. Existing consumers (search, diff, `render_tree`, NAPI, web UI) must keep passing their tests unchanged.
- `FORMAT_VERSION` becomes 2. Version 1 `.ast` files must still load, with `lossless == false`.
- `nimt-editor` is **not** in the workspace's `default-members`, so `cargo test` at the root stays fast. Test it with `cargo test -p nimt-editor`.
- Paths inside the store are relative to the repo root and `/`-separated.
- Always skip the `.nimt/` and `.git/` directories during a snapshot. Respect `.gitignore` (via the `ignore` crate) and include hidden files.
- No `Co-Authored-By` or "Generated with" lines in commits.

## Review Focus

1. **Odd but valid source bytes:** CRLF line endings, a UTF-8 BOM, a file with no trailing newline, a whitespace-only file, an empty file and non-ASCII identifiers must all round-trip exactly → covered by Task 1 `round_trip_edge_cases`.
2. **Syntax errors:** a half-typed file (`function (`) produces ERROR/MISSING nodes and must still round-trip and be stored as `Cst`, not lost → Task 1 `round_trip_syntax_error`, Task 3 `commit_file_with_syntax_error_is_cst`.
3. **Non-UTF-8 or binary files with a `.ts` name, and files with no language**, must be stored as `Opaque` and returned byte for byte → Task 3 `commit_non_utf8_ts_is_opaque`, `commit_unknown_extension_is_opaque`.
4. **Committing twice with no changes** must not silently create an identical Change; it must report "nothing to commit" → Task 3 `commit_without_changes_errors`.
5. **Running `nimt vcs` from a subdirectory:** the repo is found by searching upward, and `cat` paths are relative to the current directory → Task 4 `cat_from_subdirectory`.

Known limitation, accepted for this slice: the existing `nimt_diff::diff` ignores anonymous tokens, so changing `+` to `-` shows no gutter mark. Phase 1 fixes this with the token-aware hash.

---

## File Structure

| File | Responsibility |
|---|---|
| `libs/nimt-core/src/format.rs` (modify) | `Token` struct, `AstFile.tokens/trailing/lossless`, v2 read/write with v1 compatibility |
| `libs/nimt-core/src/parser.rs` (modify) | Collect leaf tokens and their leading text in document order |
| `libs/nimt-core/src/source.rs` (new) | `render_source(&AstFile) -> Option<String>` |
| `libs/nimt-core/src/language.rs` (modify) | `Language::detect(path) -> Option<Language>` |
| `libs/nimt-store/src/hash.rs` | `Hash` newtype, hex, prefix match |
| `libs/nimt-store/src/object.rs` | `Object`, `NodeObject`, `CstItem`, `FileObject`, `TreeObject`, `ChangeObject` |
| `libs/nimt-store/src/store.rs` | `Store`: put/get objects on disk |
| `libs/nimt-store/src/cst.rs` | `AstFile` → `NodeObject` DAG, and render back to text |
| `libs/nimt-store/src/repo.rs` | `Repo`: init/open/commit/log/read_file/HEAD |
| `libs/nimt-store/src/error.rs` | `Error`, `Result` |
| `libs/nimt-cli/src/vcs.rs` (new) | `nimt vcs` subcommands |
| `libs/nimt-editor/src/{buffer,highlight,gutter}.rs` | Pure editor logic |
| `libs/nimt-editor/src/{main,view}.rs` | gpui app and view |

---

### Task 1: Lossless tokens in `nimt-core`

**Files:**
- Modify: `libs/nimt-core/src/format.rs`, `libs/nimt-core/src/parser.rs`, `libs/nimt-core/src/language.rs`, `libs/nimt-core/src/lib.rs`
- Create: `libs/nimt-core/src/source.rs`
- Test: `libs/nimt-core/tests/lossless_test.rs`

**Interfaces:**
- Produces:
  - `pub struct Token { pub owner: u32, pub kind: u16, pub named: bool, pub leading: u32, pub text: u32 }` in `format.rs`. `owner` is the index of the nearest named node in `AstFile.nodes`: the node itself for a named leaf, otherwise the closest named ancestor. `kind` is interned in `kind_table`. `leading` and `text` are `StringTable` ids.
  - New `AstFile` fields: `pub tokens: Vec<Token>` (document order), `pub trailing: u32` (string id of the bytes after the last token, or `NULL_INDEX`), `pub lossless: bool`. `AstFile::new` sets `tokens = vec![]`, `trailing = NULL_INDEX`, `lossless = false`.
  - `pub fn render_source(ast: &AstFile) -> Option<String>` in `nimt_core::source`. It concatenates `leading + text` for every token and then `trailing`. Returns `None` when `!ast.lossless`.
  - `Language::detect(path: &Path) -> Option<Language>`: `.ts`, `.mts`, `.cts` → TypeScript; `.tsx` → Tsx; anything else → `None`.

- [ ] **Step 1: Write the failing tests** in `lossless_test.rs`:
  - `round_trip_fixtures`: for `fixtures/sample.ts` and `fixtures/sample_modified.ts`, `render_source(&parse(src, TypeScript)?) == Some(src)`.
  - `round_trip_edge_cases`: the same assertion for each of `""`, `"   \n\t\n"`, `"const a = 1;\r\nconst b = 2;\r\n"`, `"\u{FEFF}let x = 1;\n"`, `"let x = 1"` (no newline), `"const ålder = \"é\"; // kommentar\n"`, `"/* a */ let /* b */ y = 2 /* c */;\n"`, plus a TSX source `"const e = <div a=\"b\">{x} text</div>;\n"` parsed as `Tsx`.
  - `round_trip_syntax_error`: `"function (\nconst = ;\n"` round-trips, and `ast.lossless == true`.
  - `named_nodes_unchanged`: for `sample.ts`, every node in `ast.nodes` is named (no kind string equal to an anonymous token such as `"("`, `";"`, `"const"`), and `ast.nodes.len()` matches the count from before this change (record it in the test from a run of the old parser).
  - `tokens_cover_anonymous`: for `"a + b;"`, the token texts are `["a", "+", "b", ";"]`, the `"+"` token has `named == false`, and its owner's kind is `binary_expression`.
  - `binary_v2_round_trip`: `write_to` then `read_from` keeps `tokens`, `trailing`, `lossless`, and `render_source` still matches.
  - `reads_v1_files`: hand-build a v1 byte stream (write a v2 file, then patch the version bytes to 1 and drop the token section), and check that `read_from` succeeds with `lossless == false` and `render_source == None`.
  - `detect_language`: `a.ts` → TypeScript, `a.tsx` → Tsx, `a.mts` → TypeScript, `a.js` → None, `Makefile` → None.

- [ ] **Step 2: Run** `cargo test -p nimt-core --test lossless_test`. Expected: compile failure (missing `Token`, `render_source`, `detect`).

- [ ] **Step 3: Implement.**
  - Parser: after building named nodes as today, walk the full tree with a `TreeCursor`. Every node with `child_count() == 0` is a token. Its `leading` is `source[prev_end..start]`, its `text` is `source[start..end]`, and `prev_end = end`. `trailing` is `source[prev_end..]`. Because the gaps go into `leading`, rebuilding is lossless even when a gap holds non-whitespace. If a token's `start < prev_end`, set `lossless = false` and stop collecting. Otherwise `lossless = true`.
  - To find `owner`, carry the current named node index down the walk. A named node's AstFile index is the one `build_node` assigned it, so either build both in one recursive pass or keep a map `ts node id → idx`.
  - Format v2: after the string table, write `lossless` as a u8, the token count as a u32, each token as `owner u32, kind u16, named u8, leading u32, text u32`, then `trailing u32`. Write the string table **after** collecting tokens so it contains the leading and text strings. On read, accept versions 1 and 2. A v1 file has no token section.
  - `subtree_hash` is **unchanged** in this task.

- [ ] **Step 4: Run** `cargo test -p nimt-core` and then `cargo test -p nimt-diff -p nimt-cli`. Expected: everything passes, including the existing tests.

- [ ] **Step 5: Commit:** `git commit -m "feat(core): lossless token table and render_source on AstFile"`.

---

### Task 2: `nimt-store` objects, on-disk store and the CST DAG

**Files:**
- Create: `libs/nimt-store/Cargo.toml`, `src/lib.rs`, `src/error.rs`, `src/hash.rs`, `src/object.rs`, `src/store.rs`, `src/cst.rs`
- Modify: root `Cargo.toml` (add the member and workspace deps `blake3 = "1"`, `zstd = "0.13"`, `bincode = "1.3"`, `ignore = "0.4"`, `nimt-store = { path = "libs/nimt-store" }`)
- Test: `libs/nimt-store/tests/store_test.rs`, `libs/nimt-store/tests/cst_test.rs`

**Interfaces:**
- Consumes: `AstFile.tokens/trailing/lossless`, `render_source`, `nimt_core::parser::parse` (Task 1).
- Produces:
  - `pub struct Hash(pub [u8; 32])`: `Copy, Eq, Hash, Ord, Serialize, Deserialize`. Provides `Display` (64 lowercase hex), `FromStr` (64 hex), `fn short(&self) -> String` (first 12 hex), `fn of(bytes: &[u8]) -> Hash` (BLAKE3).
  - The object types:

    ```rust
    #[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
    pub enum Object { Node(NodeObject), File(FileObject), Tree(TreeObject), Change(ChangeObject) }
    pub struct NodeObject { pub items: Vec<CstItem> }
    pub enum CstItem {
        Open { kind: String },                                       // named node start
        Close,
        Token { kind: String, named: bool, leading: String, text: String },
        Anchor(Hash),                                                // child NodeObject
    }
    pub enum FileObject { Cst { language: u16, root: Hash, trailing: String }, Opaque { bytes: Vec<u8> } }
    pub struct TreeObject { pub entries: Vec<TreeEntry> }           // sorted by name
    pub struct TreeEntry { pub name: String, pub kind: EntryKind, pub executable: bool, pub hash: Hash }
    pub enum EntryKind { File, Tree }
    pub struct ChangeObject {
        pub parents: Vec<Hash>, pub root_tree: Hash, pub change_id: [u8; 16],
        pub author: String, pub timestamp: i64, pub message: String,
    }
    ```

    Each type derives `Serialize, Deserialize, Debug, Clone, PartialEq`.
  - `pub struct Store { dir: PathBuf }`, where `dir` is the `.nimt` directory:
    - `Store::open(dir: &Path) -> Result<Store>`
    - `fn put(&self, obj: &Object) -> Result<Hash>`: bincode-serialize, hash, then write zstd to `objects/xx/rest`. Idempotent: skip if the file exists, and write via temp file plus rename.
    - `fn get(&self, h: &Hash) -> Result<Object>`: returns `Error::MissingObject(Hash)` if the object is absent.
    - `fn has(&self, h: &Hash) -> bool`
  - `pub fn store_cst(store: &Store, ast: &AstFile) -> Result<FileObject>` in `cst.rs`. It puts the `NodeObject`s but **not** the returned `FileObject`; the caller puts that. It requires `ast.lossless` (returns `Error::NotLossless` otherwise). The root node is one `NodeObject`, and each **direct named child of the root** becomes its own `NodeObject`, referenced as `CstItem::Anchor`. Everything else is inline `Open`/`Token`/`Close` items in document order.
  - `pub fn render_file(store: &Store, file: &FileObject) -> Result<Vec<u8>>`: for `Cst`, walks the items, follows anchors, and emits `leading + text`, then `trailing`. For `Opaque`, returns `bytes`.
  - `pub enum Error { Io(std::io::Error), Encode(String), MissingObject(Hash), NotLossless, NotARepo(PathBuf), AlreadyARepo(PathBuf), NothingToCommit, UnknownRevision(String), AmbiguousRevision(String), WrongObjectType { hash: Hash, expected: &'static str } }` with `thiserror`, plus `pub type Result<T>`.

  Ordering inside a node: interleave the node's own tokens (those whose `owner` is this node) with its child named nodes **by token index**. A child is ordered by the index of the first token in its subtree. A child subtree with no tokens is ordered by `span_start`. This ordering is what makes render equal the source.

- [ ] **Step 1: Write the failing tests.**
  - `store_test.rs`:
    - `put_get_round_trip`: put a `Node`, `File::Opaque`, `Tree` and `Change`, then get each back and check equality.
    - `put_is_idempotent_and_content_addressed`: putting the same object twice gives the same hash, and exactly one file exists under `objects/`.
    - `hash_hex_round_trip`: `Display` → `FromStr` gives back the same hash, and `short().len() == 12`.
    - `missing_object_errors`: `get` of a random hash gives `Error::MissingObject`.
    - `objects_are_compressed`: the on-disk bytes start with the zstd magic `28 B5 2F FD`.
  - `cst_test.rs`:
    - `cst_round_trip_fixtures`: `render_file(store_cst(ast)) == source` for both fixtures and all Task 1 edge-case strings.
    - `shared_subtrees_dedupe`: store `sample.ts`, then the same file with only its **last** top-level statement changed. The second store adds exactly 2 new `Node` objects (the changed anchor and the root), checked by counting files under `objects/` before and after.
    - `not_lossless_errors`: an `AstFile` with `lossless = false` gives `Error::NotLossless`.

- [ ] **Step 2: Run** `cargo test -p nimt-store`. Expected: compile failure.

- [ ] **Step 3: Implement** to the interfaces above.

- [ ] **Step 4: Run** `cargo test -p nimt-store`. Expected: PASS.

- [ ] **Step 5: Commit:** `git commit -m "feat(store): content-addressed object store with CST node DAG"`.

---

### Task 3: `Repo` — init, commit, log, read_file

**Files:**
- Create: `libs/nimt-store/src/repo.rs`
- Test: `libs/nimt-store/tests/repo_test.rs`

**Interfaces:**
- Consumes: `Store`, `store_cst`, `render_file`, object types (Task 2); `Language::detect`, `parse` (Task 1).
- Produces:
  - `pub struct Repo { root: PathBuf, store: Store }`
  - `Repo::init(root: &Path) -> Result<Repo>`: creates `.nimt/objects/` and an empty `.nimt/HEAD`. Returns `AlreadyARepo` if `.nimt` already exists.
  - `Repo::open(start: &Path) -> Result<Repo>`: searches `start` and its ancestors for `.nimt/`. Returns `NotARepo(start)` if none is found.
  - `fn root(&self) -> &Path`
  - `fn head(&self) -> Result<Option<Hash>>`: the 64-hex content of HEAD, or `None` if HEAD is empty.
  - `fn commit(&self, message: &str, author: &str) -> Result<Hash>`: snapshots the working copy, writes the Tree and Change objects, and updates HEAD atomically (temp file plus rename). Returns `NothingToCommit` if the root tree equals the HEAD change's root tree. The `change_id` is 16 random bytes; derive them from BLAKE3 of the timestamp nanos plus the pid and the root tree, so no `rand` dependency is needed.
  - `fn log(&self) -> Result<Vec<(Hash, ChangeObject)>>`: from HEAD, following first parents, newest first.
  - `fn resolve(&self, rev: &str) -> Result<Hash>`: accepts `"HEAD"`, a full hex hash, or a unique hex prefix of at least 4 characters among the `log()` entries. Errors are `UnknownRevision` / `AmbiguousRevision`.
  - `fn read_file(&self, rev: Option<Hash>, path: &str) -> Result<Option<Vec<u8>>>`: `rev = None` means HEAD. Returns `Ok(None)` when there is no HEAD or the path is not in the tree.

  Snapshot per file: if `Language::detect(path)` matches **and** the bytes are valid UTF-8 **and** parsing succeeds **and** `ast.lossless` **and** `render_file(store_cst(ast)) == bytes`, store `FileObject::Cst`. Otherwise store `FileObject::Opaque`, and if the reason was a failed render check, print a warning to stderr. Set `executable` from the Unix mode bit (`0o111`). Skip symlinks. Build nested `TreeObject`s bottom-up and leave out empty directories.

- [ ] **Step 1: Write the failing tests** (use `tempfile::TempDir`; `tempfile` is a dev-dependency):
  - `init_creates_layout`; `init_twice_errors` (gives `AlreadyARepo`).
  - `open_finds_repo_from_subdir`: open from `root/a/b` gives the same `root()`.
  - `commit_and_read_back`: write `src/main.ts` (fixture text) and `README.md`. After `commit`, `read_file(None, "src/main.ts")` and `read_file(None, "README.md")` return the exact bytes.
  - `commit_file_with_syntax_error_is_cst`: `bad.ts = "function (\n"`. The stored `FileObject` (found through the tree) is `Cst`, and it reads back exactly.
  - `commit_non_utf8_ts_is_opaque`: `x.ts = [0xff, 0xfe, 0x00]` is stored `Opaque` and reads back exactly.
  - `commit_unknown_extension_is_opaque`: `notes.txt` is stored `Opaque`.
  - `commit_without_changes_errors`: a second commit with no edits gives `NothingToCommit`.
  - `log_is_newest_first`: three commits with edits in between. `log()` messages are `[3, 2, 1]`, and each one's `parents[0]` is the next.
  - `read_old_revision`: after editing and committing again, `read_file(Some(first), path)` returns the old bytes.
  - `skips_nimt_git_and_gitignored`: create `.git/config`, `target/x.ts` and `.gitignore` containing `target/`. None of them are in the tree, and `.gitignore` itself is.
  - `resolve_prefix`: `resolve(&h.to_string()[..8])` equals `h`, `resolve("HEAD")` equals the head, and `resolve("zzzz")` gives `UnknownRevision`.

- [ ] **Step 2: Run** `cargo test -p nimt-store --test repo_test`. Expected: compile failure.

- [ ] **Step 3: Implement** to the interfaces above, walking with `ignore::WalkBuilder` (`hidden(false)`, `git_ignore(true)`, `require_git(false)`, a filter that skips `.nimt` and `.git`).

- [ ] **Step 4: Run** `cargo test -p nimt-store`. Expected: PASS.

- [ ] **Step 5: Commit:** `git commit -m "feat(store): Repo with init, commit, log and read_file"`.

---

### Task 4: `nimt vcs` CLI commands

**Files:**
- Create: `libs/nimt-cli/src/vcs.rs`
- Modify: `libs/nimt-cli/src/main.rs` (register a `vcs` subcommand and dispatch to `vcs::run`), `libs/nimt-cli/Cargo.toml` (add `nimt-store`)
- Test: `libs/nimt-cli/tests/vcs_test.rs`

**Interfaces:**
- Consumes: the `Repo` API (Task 3).
- Produces: `pub fn command() -> clap::Command` and `pub fn run(m: &ArgMatches) -> anyhow::Result<()>` in `vcs.rs`.

The commands and their output:

| Command | Behavior | stdout |
|---|---|---|
| `nimt vcs init` | `Repo::init(cwd)` | `Initialized empty nimt repository in <root>/.nimt` |
| `nimt vcs commit -m <msg> [--author <name>]` | author = flag, else env `NIMT_AUTHOR`, else `"unknown"` | `[<short>] <first line of msg>` |
| `nimt vcs log` | one line per change, newest first | `<short> <author> <first line of msg>` |
| `nimt vcs cat <path> [--rev <rev>]` | `path` is relative to cwd and turned into a repo-relative, `/`-separated path; rev defaults to HEAD | the raw file bytes |

Errors exit non-zero with a message on stderr: not a repo, nothing to commit, unknown or ambiguous revision, path not found (`path not found at <rev>: <path>`).

- [ ] **Step 1: Write the failing tests** (`assert_cmd`, `tempfile`):
  - `init_commit_log_cat`: init, write `a.ts`, commit `-m "first"` (stdout matches `^\[[0-9a-f]{12}\] first$`), then `log` lists one line ending in `unknown first`. `cat a.ts` stdout equals the file bytes exactly.
  - `cat_from_subdirectory`: commit `src/x.ts`; from `src/`, `cat x.ts` prints its bytes.
  - `cat_old_rev`: two commits. `cat --rev <first short> a.ts` prints the first version.
  - `author_from_env`: `NIMT_AUTHOR=pat` makes `log` show `pat`.
  - `nothing_to_commit_fails`: a second commit fails, with stderr containing `nothing to commit`.
  - `not_a_repo_fails`: `vcs log` in an empty temp dir fails, with stderr containing `not a nimt repository`.

- [ ] **Step 2: Run** `cargo test -p nimt-cli --test vcs_test`. Expected: FAIL.

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Run** `cargo test -p nimt-cli`. Expected: PASS, including the existing `cli_test`.

- [ ] **Step 5: Commit:** `git commit -m "feat(cli): nimt vcs init/commit/log/cat"`.

---

### Task 5: `nimt-editor` core logic (buffer, highlighting, gutter)

**Files:**
- Create: `libs/nimt-editor/Cargo.toml` (lib `nimt_editor` plus bin `nimt-editor`), `src/lib.rs`, `src/buffer.rs`, `src/highlight.rs`, `src/gutter.rs`, `src/main.rs` (stub `fn main() {}` for now)
- Modify: root `Cargo.toml`: add `libs/nimt-editor` to `members`, and add `default-members` listing every member **except** `libs/nimt-editor`.
- Test: `libs/nimt-editor/tests/{buffer,highlight,gutter}_test.rs`

**Interfaces:**
- Consumes: `nimt_core::parser::parse`, `Language`, `nimt_diff::diff` and `Edit`/`NodeRef`.
- Produces (all offsets are **byte offsets** into UTF-8 text, always on char boundaries):
  - `buffer.rs`: `pub struct Buffer`.
    - Opening and saving: `Buffer::from_text(text: &str) -> Buffer`, `Buffer::open(path: &Path) -> io::Result<Buffer>`, `fn save(&mut self) -> io::Result<()>` (writes to the opened path and clears `dirty`; panics if there is no path).
    - Contents: `fn path(&self) -> Option<&Path>`, `fn text(&self) -> String`, `fn len(&self) -> usize`, `fn is_dirty(&self) -> bool`, `fn line_count(&self) -> usize`, `fn line(&self, i: usize) -> String` (without the newline).
    - Positions: `fn line_col(&self, offset: usize) -> (usize, usize)` (col in chars), `fn offset_at(&self, line: usize, col: usize) -> usize` (col clamped to the line length).
    - Editing: `fn replace(&mut self, range: Range<usize>, text: &str)`, `fn undo(&mut self) -> Option<usize>` / `fn redo(&mut self) -> Option<usize>` (each returns the cursor offset after the edit), `fn break_undo_group(&mut self)`.
    - Cursor movement: `fn prev_boundary(&self, offset) -> usize` / `fn next_boundary(&self, offset) -> usize` (move by one char), `fn move_vertical(&self, offset: usize, delta: isize, goal_col: Option<usize>) -> (usize, usize)` (returns the new offset and the goal column).

    The buffer is backed by `ropey::Rope`. Undo grouping: a `replace` that inserts with an empty range, starting exactly where the previous insert ended, merges into the previous undo record unless `break_undo_group` was called in between. Any non-empty range starts a new record. `redo` is cleared on a new edit.
  - `highlight.rs`:
    - `pub enum HighlightClass { Keyword, String, Number, Comment, Function, Type, Property, Constant, Operator, Punctuation, Variable }`
    - `pub struct HighlightSpan { pub range: Range<usize>, pub class: HighlightClass }`
    - `pub struct Highlighter`, with `Highlighter::new(lang: Language) -> Highlighter` and `fn highlight(&self, source: &str) -> Vec<HighlightSpan>`. The spans are sorted by start and never overlap.

    The query is `tree_sitter_typescript::HIGHLIGHTS_QUERY` followed by the tree-sitter-javascript 0.23.1 highlight query (check its exported constant name in that crate's `bindings/rust/lib.rs`). On overlap, keep the span from the earliest pattern index, and keep the inner span for nesting. Map capture names by their first dotted segment: `keyword`→Keyword, `string`→String, `number`→Number, `comment`→Comment, `function`/`constructor`→Function, `type`→Type, `property`→Property, `constant`→Constant, `operator`→Operator, `punctuation`→Punctuation, `variable`→Variable. Drop unknown captures.
  - `gutter.rs`:
    - `pub enum MarkKind { Added, Modified, Deleted }`
    - `pub struct GutterMark { pub line: usize, pub kind: MarkKind }`
    - `pub fn gutter_marks(head: Option<&str>, current: &str, lang: Language) -> Vec<GutterMark>`. Results are sorted by line, with at most one mark per line.

    Rules:
    - `head == None`: every line is `Added`.
    - Otherwise parse both and run `diff`:
      - `Insert` marks the lines of `node`'s span in `current` as `Added`.
      - `Update` marks the lines of `node`'s span as `Modified`, but **only if no other edit's new-side span lies strictly inside it**. This drops ancestor updates such as `program`.
      - `Delete` marks `Deleted` on line `min(line_of(old.span_start in head), current_line_count - 1)`.
    - Precedence on one line: Added > Modified > Deleted.

- [ ] **Step 1: Write the failing tests.**
  - `buffer_test.rs`:
    - `replace_and_text`
    - `line_col_round_trip_unicode` (text `"å\nbcd"`: `line_col(3) == (1, 0)` and `offset_at(1, 2) == 5`)
    - `typing_coalesces_into_one_undo` (insert "a", "b", "c" at consecutive offsets, then one `undo` gives back `""`)
    - `break_group_splits_undo`
    - `redo_after_undo`
    - `new_edit_clears_redo`
    - `move_vertical_keeps_goal_column` (lines `"abcdef"`, `"ab"`, `"abcdef"`: moving down twice from col 5 lands on col 5 of line 2)
    - `save_writes_and_clears_dirty` (temp file)
    - `boundaries_respect_multibyte` (`next_boundary(0)` on `"é"` is 2)
  - `highlight_test.rs`:
    - `keywords_strings_comments`: for `"const s = \"x\"; // c\n"`, a `Keyword` span covers `const`, a `String` span covers `"x"`, a `Comment` span covers `// c`.
    - `types_in_ts`: `"let n: number = 1;"` has `number` as `Type` and `1` as `Number`.
    - `spans_sorted_non_overlapping` over `fixtures/sample.ts`.
    - `syntax_error_does_not_panic`: `"function ("` returns without panicking.
  - `gutter_test.rs`:
    - `no_head_all_added`
    - `identical_no_marks`
    - `added_function_marks_its_lines`: head has `f`; current adds `function g() {\n  return 1;\n}` after it, and lines of `g` are `Added`.
    - `modified_body_marks_only_inner`: changing the return value inside `f` marks only the changed line, not line 0 of the file.
    - `deleted_function_marks_one_line`.

- [ ] **Step 2: Run** `cargo test -p nimt-editor`. Expected: FAIL. The first build compiles gpui and takes several minutes. To keep Task 5 fast, add `gpui` in Task 6, not here.

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Run** `cargo test -p nimt-editor`, then `cargo test` at the workspace root (which must **not** build `nimt-editor`). Expected: PASS.

- [ ] **Step 5: Commit:** `git commit -m "feat(editor): buffer, highlighting and gutter logic"`.

---

### Task 6: gpui editor app

**Files:**
- Modify: `libs/nimt-editor/Cargo.toml` (add `gpui = "=0.2.2"`, `nimt-store`), `libs/nimt-editor/src/main.rs`
- Create: `libs/nimt-editor/src/view.rs`

**Interfaces:**
- Consumes: `Buffer`, `Highlighter`, `gutter_marks` (Task 5); `Repo::open`, `Repo::read_file`, `Repo::root` (Task 3).
- Produces: the binary `nimt-editor <file>`.

Behavior:
- `main` reads one path argument and exits with a usage message if it is missing. It creates the file in memory if it doesn't exist; it is written on save. It opens one window titled `<file name> — nimt`.
- On open, it tries `Repo::open(file's parent dir)`. If that works, `head = repo.read_file(None, <repo-relative path>)` as UTF-8, else `None`. If there is no repo, no gutter is shown.
- `EditorView` (an entity implementing `Render` and `EntityInputHandler`, following `gpui-0.2.2/examples/input.rs`) holds the `Buffer`, cursor and anchor offsets (selection = range between them), `goal_col`, cached `Vec<HighlightSpan>` and cached `Vec<GutterMark>`. After every edit, both caches are recomputed synchronously.
- Rendering:
  - Lines go through `uniform_list`.
  - Each line has a 4px gutter bar coloured green (Added), amber (Modified) or red (Deleted), then a line-number column, then the text as `StyledText` with highlight runs for that line.
  - It uses a monospace font and a dark theme with a fixed colour per `HighlightClass`.
  - The cursor is a 2px bar, and the selection is a translucent rect.
- Actions and key bindings (macOS):
  - `left/right/up/down`, plus the `shift-` variants to extend the selection.
  - `home/end` move to the start/end of the line.
  - `backspace`, `delete`, `enter` (inserts `\n`), `tab` (inserts 2 spaces).
  - `cmd-a/c/x/v` and `cmd-z` / `cmd-shift-z` (undo/redo).
  - `cmd-s` saves and recomputes the gutter: re-read HEAD isn't needed, but recompute against the same head.
  - `cmd-q` quits.
  - Cursor moves call `break_undo_group`.
- Mouse: click positions the cursor, and drag selects. Scrolling comes from `uniform_list`.
- The window title shows `•` before the name while `is_dirty()`.

- [ ] **Step 1: Build** with `cargo build -p nimt-editor`. Expected: success with no warnings in `nimt-editor`.

- [ ] **Step 2: Smoke run.** In a temp dir: `nimt vcs init`, copy `fixtures/sample.ts` to `a.ts`, `nimt vcs commit -m base`, then add a new function to `a.ts`. Launch `target/debug/nimt-editor a.ts` in the background and take a window screenshot with `screencapture -l <window id>`, or `screencapture -x` of the screen as a fallback. A **subagent** (not the main thread) inspects the screenshot and reports in text: are the highlight colours visible, are green gutter bars on the new function's lines, and are line numbers present. Then type, save with `cmd-s` via `osascript -e 'tell application "System Events" to keystroke "s" using command down'`, and check the file on disk changed. Kill the process.

- [ ] **Step 3: Commit:** `git commit -m "feat(editor): gpui editor with highlighting and HEAD gutter"`.

---

## Done criteria for Slice 0

- `cargo test` (root, editor excluded) and `cargo test -p nimt-editor` both pass.
- `cd ui && pnpm test` (or the repo's package manager) still passes. NAPI is unchanged in behaviour.
- The Task 6 smoke check is reported with the subagent's text verdict.
