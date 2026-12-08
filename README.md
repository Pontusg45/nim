# nimt

An AST-based version control system that stores diffs of abstract syntax tree nodes instead of raw text lines. Supports TypeScript, TSX, JavaScript (including JSX) and Rust.

Instead of "line 42 changed," nimt tells you "function `getUser` gained a parameter `includeEmail: boolean`."

## Prerequisites

- [Rust](https://rustup.rs/) (stable)
- [Bun](https://bun.sh/) (v1.0+), only for the web UI

## Quick Start

```bash
# Build the CLI
cargo build

# Parse a source file into .ast format
cargo run -p nimt-cli -- parse fixtures/sample.ts -o sample.ast

# View the AST structure
cargo run -p nimt-cli -- print sample.ast

# Structural diff between two files (any supported language, or .ast)
cargo run -p nimt-cli -- diff fixtures/sample.ts fixtures/sample_modified.ts
```

## Project Structure

```
nimt/
├── libs/
│   ├── nimt-core/      # .ast binary format, tree-sitter parsing, Merkle hashing, languages
│   ├── nimt-diff/      # Structural diff, statement anchors, three-way merge
│   ├── nimt-store/     # .nimt/ repository: changes, bookmarks, history, blame, git import/export
│   ├── nimt-code/      # Declaration-level agent tools (outline, symbol, refs, edits, refactors)
│   ├── nimt-cli/       # `nimt` binary: parse, diff, print, search, vcs, mcp, code, completions, man
│   ├── nimt-editor/    # gpui desktop editor (not in default-members; build with -p nimt-editor)
│   ├── nimt-napi/      # Node bindings (parse, diff) used by the web UI server
│   └── nimt-bench/     # Benchmarks
├── ui/
│   ├── server/         # Elysia REST API, calls @nimt/napi in-process
│   └── src/            # React + TanStack Router/Query frontend
├── fixtures/           # Sample source files
└── docs/               # Guides, reference, internals
```

Supported languages, detected by extension: TypeScript (`.ts`, `.mts`, `.cts`), TSX (`.tsx`),
JavaScript (`.js`, `.jsx`, `.mjs`, `.cjs`) and Rust (`.rs`). Other extensions are rejected with an
"unsupported file type" error.

## CLI

### `nimt parse <file> [-o output]`

Parse a source file into the `.ast` binary format. Defaults to writing `<file>.ast` next to the source.

```bash
nimt parse src/index.ts
nimt parse src/app.tsx -o app.ast
```

### `nimt print <file>`

Display the AST structure of a source or `.ast` file as a tree.

```bash
nimt print src/index.ts
```

```
program
  function_declaration: getUser
    identifier: getUser
    formal_parameters
      required_parameter
        identifier: id
        type_annotation
          predefined_type: number
    type_annotation
      type_identifier: User
    statement_block
      ...
```

### `nimt diff <old> <new>`

Structural diff between two files, `ref:path` pairs, or every supported file changed between two git revisions (`nimt diff a..b`). Shows semantic changes instead of line-level noise.

```bash
nimt diff old.ts new.ts
nimt diff main:src/a.rs HEAD:src/a.rs
nimt diff main..HEAD
```

```
  + property_signature role
  + required_parameter
  - function_declaration formatUser
  + function_declaration getUserById
```

### `nimt vcs`

An AST-native version control store in `.nimt/` (see the [design](docs/superpowers/specs/2026-11-16-editor-and-ast-vcs-design.md)).
Every declaration and statement gets a stable id that survives renames, reformatting and moves, also between files.

```bash
nimt vcs init
nimt vcs commit -m "first"
nimt vcs log
nimt vcs cat src/a.ts --rev HEAD~1
nimt vcs diff                 # HEAD vs working copy
nimt vcs diff HEAD~1 HEAD
```

`nimt vcs log` lists each change with the declarations it touched:

```
a9434e58f9d9 2026-12-08 ann rework user api
    2 files · ~fn getUser, +fn format, fn area→surface, -method put, M README.md
```

```
M a.ts
  R function_declaration greet → hello #c6920813
  ~ expression_statement #03efd194 "" → ", 1"
  ~ function_declaration total #936bae81 (format)
  ~ return_statement #036d3df1 "+" → "-"
  + function_declaration extra #d5d3bdbd
```

`R` rename, `~` update (token changes, or `(format)` for whitespace/comment-only),
`+`/`-` insert/delete, `>` move, `?` change inside a syntax error.

Each change stores its structural edits, so blame and history never re-diff:

```bash
nimt vcs blame src/a.ts                    # per line: change that last touched its statement
nimt vcs blame --ignore-format src/a.ts    # skip whitespace/comment-only changes
nimt vcs history src/a.ts User.save        # changes to a declaration and everything inside it
nimt vcs history src/a.ts :42              # ... or to the statement on line 42
```

Blame follows statements across moves (also between files); moving code does not count as changing it.
Repositories made before stored edits (no `.nimt/format`) must be re-created with `nimt vcs init`.

Branches are bookmarks; merges are three-way per statement and token:

```bash
nimt vcs bookmark topic              # create at HEAD (no name: list; -d: delete)
nimt vcs checkout topic              # working copy + HEAD; topic becomes the active bookmark
nimt vcs merge main                  # fast-forward, or a merge change with two parents
nimt vcs status                      # changed files and unresolved conflicts
nimt vcs export ../repo.git          # bookmarks -> git branches (incremental)
```

Edits to different statements, or to different tokens of one statement, merge cleanly; both sides
inserting at the same place keeps both (ours first); a move on one side and an edit on the other
gives both. Overlapping edits, delete vs modify and move vs move are conflicts. They are stored in
the merge change (with ours' version in place) and written to the working copy as
`<<<<<<< ours` / `||||||| base` / `=======` / `>>>>>>> theirs` markers. Committing the file with the
markers removed resolves them; leftover markers are refused. Text files merge by line. Blame and
history follow the side a merged statement came from.

The editor (`cargo run -p nimt-editor -- <file>`) has an Outline panel (click to jump), a History
panel for the statement or declaration under the cursor with an "ignore format" toggle, and, when
the file has conflict markers, a Conflicts panel that shows ours and theirs side by side with
ours / theirs / both / base buttons.

Structural editing works on TypeScript, TSX and Rust:

| Key | Action |
|---|---|
| `alt-up` / `alt-down` | Grow / shrink the selection to the enclosing syntax node |
| `alt-shift-up` / `alt-shift-down` | Move the statement or declaration under the cursor past its neighbour |
| `cmd-shift-k` | Delete the statement or declaration under the cursor |
| `f2`, type, `enter` | Rename: retype the identifier, Enter renames every same-named identifier in the file (`escape` cancels) |

Moves and renames are recorded in `.nimt/intents`, so the next commit keeps the statement's or
declaration's identity even after a large rewrite. The rename is by identifier text, not by scope.

Scale and git interop:

```bash
nimt vcs import ../some-git-repo           # replay history (resumable; -n N for the oldest N commits)
nimt vcs stats                             # store size by object kind, last import's commit times
nimt vcs gc                                # repack into one pack file
```

Objects are stored in pack files (one per commit, zstd blocks, file deltas). On the first 1500 commits
of a TypeScript monorepo the store is 1.27× the size of git's (see the design doc, §10 Phase 5).

## Agent tools

`nimt mcp` serves declaration-level code navigation, editing and history tools to coding agents over MCP
(`nimt code <tool>` runs the same tools from the shell). Install with `cargo install --path libs/nimt-cli`;
the repo's `.mcp.json` runs this checkout's build via `scripts/nimt-mcp`. See [docs/agents/nimt-tools.md](docs/agents/nimt-tools.md).

## Web UI

A React frontend for visualizing AST trees and structural diffs, backed by an Elysia REST API that calls `@nimt/napi` in-process (build the addon first; see [the web UI guide](docs/guides/web-ui.md)).

### Setup

```bash
cd ui
bun install
```

### Development

Run these in two separate terminals:

```bash
# Terminal 1: API server (port 3000)
bun run dev:api

# Terminal 2: Vite dev server (port 5173)
bun run dev:web
```

Open http://localhost:5173. The Vite dev server proxies `/api` requests to the Elysia backend.

The UI has two pages:

- **Parse** -- paste source, view the AST as a collapsible tree
- **Diff** -- paste old and new source side-by-side, view structural changes

### Production Build

```bash
cd ui
bun run build    # outputs to ui/dist/
```

## Architecture

### .ast Binary Format

A compact binary format optimized for structural diffing:

- **Header**: magic bytes, version, language ID, SHA-256 source hash
- **Node table**: flat array of fixed-size nodes with parent/child/sibling links
- **Kind table**: maps `u16` IDs to tree-sitter node kind strings
- **String table**: deduplicated identifier and text storage

Each node stores a subtree hash (xxh3) enabling Merkle-walk diffing -- only descend into subtrees where hashes differ.

### Diff Engine

Compares two AST files by walking the Merkle tree. Matching subtree hashes are skipped entirely. Children are matched by `(kind, identity)` pairs. Unmatched nodes are reported as inserts or deletes.

### Tech Stack

| Layer | Technology |
|-------|-----------|
| Parsing | tree-sitter (TypeScript, TSX, JavaScript, Rust grammars) |
| Binary format | Custom (.ast), SHA-256 + xxh3 hashing |
| CLI | Rust, clap (builder) |
| Editor | gpui |
| API | Elysia, `@nimt/napi` (napi-rs) |
| Frontend | React, TanStack Router, TanStack Query |
| Runtime | Bun |

## Development

```bash
# Build the default Rust crates (excludes nimt-editor)
cargo build

# Run tests
cargo test

# Type-check the UI
cd ui && bunx tsc --noEmit
```

## Design Decisions

- **Standalone with future jj integration in mind** -- core libraries are independent crates
- **Language-agnostic core** -- tree-sitter node kinds, one grammar per language
- **Lossless trees** -- the `.ast` format keeps tokens and trivia (v2+), so text round-trips
- **Content-addressed store** -- `nimt-store` keeps changes in pack files under `.nimt/`
- **thiserror in libraries, anyhow in CLI** for error handling
- **TOML for config, postcard for binary caches** via serde

See the design exploration notes below for the full vision including smart merges, graph indexing, and a review UI with per-viewer formatting preferences.

---

<details>
<summary>Design Exploration Notes</summary>

## 1. Core Concept: Storing AST Instead of Raw Text

Instead of storing diffs of text lines, store diffs of **abstract syntax tree nodes**. This fundamentally changes what "a change" means:

| Text VCS (git) | AST VCS |
|---|---|
| "Line 42 changed" | "Function `parse` gained a parameter `strict: bool`" |
| "Lines 10-15 deleted" | "Method `validate` removed from class `User`" |
| Merge conflicts on adjacent lines | Conflicts only on the *same semantic node* |

### Key Advantages

1. **Smarter merges** -- different subtrees merge without conflict
2. **Semantic diffs** -- rename = one op, not 47 line changes
3. **Formatting independence** -- reindenting never creates noise
4. **Richer queries** -- "show commits that changed public method signatures"
5. **Language-aware blame** -- blame at the symbol level

### Hard Problems

1. **Multi-language support** -- need a parser per language (tree-sitter helps)
2. **Comments and whitespace** -- need CST or comment annotations
3. **Unparseable states** -- mid-edit code is often invalid
4. **Performance** -- tree diff is O(n^2) general case (mitigated by Merkle hashing)
5. **Interop** -- must round-trip losslessly: text -> AST -> stored -> AST -> text

## 2. The .ast File Format

```
+------------------------------------+
| Magic: "AST\x01"        (4 bytes)  |
| Version:                 (2 bytes) |
| Language ID:             (2 bytes) |
| Source hash (SHA-256):  (32 bytes) |
| Node count:              (4 bytes) |
+------------------------------------+
| Node Table (flat array)            |
|   kind:        u16                 |
|   flags:       u8 (NAMED/ERROR/    |
|                ANCHOR/EXTRA)       |
|   identity:    u32 (str ref)       |
|   parent:      u32 (node idx)      |
|   first_child: u32 (node idx)      |
|   next_sibling:u32 (node idx)      |
|   shape_hash:  u64 (xxh3, tokens,  |
|                no trivia)          |
|   span_start:  u32                 |
|   span_end:    u32                 |
+------------------------------------+
| Kind Table                         |
+------------------------------------+
| String Table (deduplicated)        |
+------------------------------------+
| v2+: lossless flag, token table    |
|   (owner, kind, named, leading,    |
|   text), trailing text             |
+------------------------------------+
```

Version 3 (current) changed `shape_hash` to cover anonymous tokens and the
kind *name*; versions 1 and 2 still load.

## 3. Future Vision

- **Smart Review UI** -- render AST with reviewer's preferred formatting
- **Graph Index Layer** -- derived cross-reference edges (calls, references, inherits)
- **jj (Jujutsu) integration** -- AST-aware split, squash, rebase, revset predicates
- **Content-addressed store** -- commit graph with .ast snapshots + .asd deltas
- **More languages** -- add a tree-sitter grammar per language
- **Native editor + AST-native VCS (draft)** -- gpui editor and a `.nimt/` store that diffs, merges and blames syntax nodes, falling back to text where code doesn't parse. See [the design draft](docs/superpowers/specs/2026-11-16-editor-and-ast-vcs-design.md)

## Prior Art

- **Unison** -- language where code is stored as content-addressed AST
- **Semantic Merge** (Plastic SCM) -- language-aware merging
- **GumTree** -- AST diff algorithm
- **Difftastic** -- structural diff viewer
- **Pijul** -- patch-theory-based VCS
- **Jujutsu (jj)** -- modern VCS with first-class conflicts and Git interop
- **Tree-sitter** -- incremental, error-tolerant parsers for 200+ languages

</details>
