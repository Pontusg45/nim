# Architecture

## Overview

nimt is a Rust workspace of layered library crates with several frontends, plus a TypeScript web UI. Dependencies flow downward:

```
 nimt-cli      nimt-editor      nimt-napi -> ui/ (React + Elysia)
     \             |             /
      +------- nimt-code --------+     agent tools, MCP via `nimt mcp`
                   |
              nimt-store                repo, history, blame
                   |
              nimt-diff                 structural diff, anchors, merge
                   |
              nimt-core                 parse, .ast format, hashing
                   |
              tree-sitter
```

This is the conceptual flow. Not every frontend depends on every layer: `nimt-napi` uses only core and diff, and `nimt-cli` links all of them.

## Crates

### `libs/nimt-core`

Parsing and the `.ast` format.

- `language.rs` -- `Language` (TypeScript, TSX, JavaScript, Rust) and extension detection: `.ts/.mts/.cts`, `.tsx`, `.js/.jsx/.mjs/.cjs`, `.rs`.
- `parser.rs` -- tree-sitter integration; builds an `AstFile` with deduplicated strings, interned kinds and bottom-up Merkle hashes (xxh3).
- `format.rs` -- binary `.ast` serialization (see [AST format](ast-format.md)).
- `anchor.rs`, `incremental.rs`, `load.rs`, `render.rs`, `search.rs`, `source.rs`, `spec.rs`, `walk.rs`, `error.rs` -- anchors, incremental reparse, file loading, tree rendering, node search, source helpers, per-language specs, directory walking and typed errors.

### `libs/nimt-diff`

Structural diff and merge. Depends on core. See [diff engine](diff-engine.md).

- `diff.rs` -- Merkle-walk comparison of two `AstFile`s; children matched by `(kind, identity)`; reports inserts, deletes and updates.
- `anchor.rs` -- stable statement/declaration anchors that survive renames, reformatting and moves.
- `merge.rs` -- three-way merge per anchor and token, with conflicts.

### `libs/nimt-store`

The `.nimt/` repository. Depends on core and diff.

- `repo.rs`, `store.rs`, `object.rs` -- changes, bookmarks, working copy and pack-file object storage.
- `identity.rs`, `edits.rs`, `intent.rs` -- stable ids and the structural edits stored per change.
- `history.rs` -- history and blame from stored edits, without re-diffing.
- `merge.rs`, `fmt.rs`, `cst.rs`, `hash.rs`, `stats.rs`, `error.rs` -- merge application, format-only detection, lossless trees, hashing, store stats.

### `libs/nimt-code`

Declaration-level tools for coding agents. Depends on core, diff and store.

- Read: outline, symbol, find, context, refs, history, blame, changes.
- Edit: replace/delete/insert symbol, edit in symbol, atomic apply-edits, rename, move symbol (with import rewriting), extract function.
- The same tool set is served over MCP by `nimt mcp` and run from the shell by `nimt code`. See [agent tools](../agents/nimt-tools.md).

### `libs/nimt-cli`

The `nimt` binary (clap, `anyhow`). Subcommands: `parse`, `diff`, `print`, `search`, `vcs`, `mcp`, `code`, `completions`, `man`. See the [CLI reference](../reference/cli-reference.md). `import.rs`/`export.rs`/`git.rs` bridge to git.

### `libs/nimt-editor`

A gpui desktop editor with structural editing, outline, history, blame and conflict panels. It is a workspace member but not in `default-members`; build it with `-p nimt-editor`.

### `libs/nimt-napi`

napi-rs Node bindings exposing `parse` and `diff`, used by the web UI server.

### `libs/nimt-bench`

Benchmarks and synthetic source generators.

### `ui/`

A single Bun project.

- `server/` -- Elysia REST API (`/api/parse`, `/api/diff`) that calls `@nimt/napi` in-process. No subprocess and no temp files.
- `src/` -- React SPA with TanStack Router and TanStack Query.

## Data Flow

### Parse

```
source text -> tree-sitter CST -> node builder (kinds, identities)
            -> Merkle hashes (xxh3, bottom-up) -> AstFile -> .ast bytes
```

### Diff

```
old + new AstFile
   |
   equal root hash? -> no changes
   |
   differ -> match children by (kind, identity)
             matched   -> recurse
             unmatched -> delete (old) / insert (new)
```

### Version control

```
working copy -> parse -> anchors -> edits vs HEAD -> change in pack file (.nimt/)
blame / history read the stored edits; merge is three-way per anchor and token
```

### Web UI

```
React -> POST /api/parse | /api/diff -> Elysia (:3000) -> @nimt/napi -> JSON
```

The Vite dev server (:5173) proxies `/api` to Elysia.

## Design Principles

- **Library-first**: logic lives in library crates with typed errors (`thiserror`); the CLI, editor and API are thin frontends.
- **Merkle optimization**: the diff skips subtrees whose hashes match.
- **Stable identity**: anchors let blame, history and merge follow code across renames, reformatting and moves.
- **Self-contained `.ast`**: usable without a repository.
