# Architecture

## Overview

nimt is a monorepo with two layers: a Rust backend that handles parsing, diffing, and binary storage, and a TypeScript frontend that provides a web interface.

```
                    +-----------+
                    |  Web UI   |  React + TanStack
                    +-----+-----+
                          |
                    +-----+-----+
                    | REST API  |  Elysia + Effect
                    +-----+-----+
                          |
                    +-----+-----+
                    |  nimt CLI |  clap
                    +-----+-----+
                          |
          +---------------+---------------+
          |               |               |
    +-----+-----+  +-----+-----+  +------+-----+
    | nimt-core |  | nimt-diff |  | nimt-pretty|
    +-----+-----+  +-----------+  +------------+
          |
    +-----+-----+
    | tree-sitter|
    +-----------+
```

## Crate Structure

### `libs/nimt-core`

The foundation crate. Contains:

- **Binary format** (`format.rs`) -- the `.ast` file specification: header, node table, kind table, string table. Handles serialization and deserialization.
- **Parser** (`parser.rs`) -- tree-sitter integration. Walks the TypeScript CST and produces an `AstFile` with deduplicated strings, interned kind IDs, and bottom-up Merkle hashes.
- **Error types** (`error.rs`) -- `Parse`, `InvalidFormat`, `UnsupportedLanguage`, `Io`.

Key types: `AstFile`, `Node`, `StringTable`, `KindTable`.

### `libs/nimt-diff`

Structural diff engine. Depends on `nimt-core`.

- **Diff algorithm** (`diff.rs`) -- Merkle-walk comparison of two `AstFile` instances. Matches children by `(kind, identity)` pairs. Reports inserts, deletes, and updates.

Key types: `DiffResult`, `Edit`, `NodeRef`.

### `libs/nimt-pretty`

AST rendering. Depends on `nimt-core`.

- **Renderer** (`render.rs`) -- walks the AST depth-first and produces an indented tree-text representation.
- **Config** (`config.rs`) -- `RenderConfig` with indent style and line length (serde-serializable, TOML-ready).

### `libs/nimt-cli`

User-facing CLI binary. Depends on all three library crates.

- Subcommands: `parse`, `diff`, `print`.
- Uses `anyhow` for error handling (library crates use `thiserror`).
- Auto-detects language from file extension.
- Transparently handles both `.ts` and `.ast` inputs.

### `ui/`

Web frontend and API server. A single Bun project.

- **`server/`** -- Elysia REST API with Effect-based service layer. Calls the `nimt` binary via temp files.
- **`src/`** -- React SPA with TanStack Router (two routes) and TanStack Query (API mutations).

## Data Flow

### Parse

```
TypeScript source (text)
    |
    v
tree-sitter parser (CST)
    |
    v
Node builder (walks named children, extracts identities)
    |
    v
Merkle hash computation (bottom-up, xxh3)
    |
    v
AstFile (in-memory)
    |
    v
Binary serialization (.ast file)
```

### Diff

```
old.ast + new.ast
    |
    v
Compare root hashes
    |
    +-- equal? -> skip (no changes)
    |
    +-- differ? -> collect children of both
                    |
                    v
                  Match by (kind, identity)
                    |
                    +-- matched pairs -> recurse
                    +-- unmatched old  -> Delete edit
                    +-- unmatched new  -> Insert edit
```

### Web UI

```
Browser (React)
    |
    | POST /api/parse  { source, language }
    | POST /api/diff   { old, new, language }
    v
Vite dev proxy (:5173 -> :3000)
    |
    v
Elysia API server (:3000)
    |
    v
Effect service layer
    |  - creates temp dir
    |  - writes source to temp files
    |  - spawns `nimt` binary
    |  - captures stdout
    |  - cleans up temp dir
    v
nimt CLI (Rust binary)
    |
    v
JSON response -> React renders tree / diff
```

## Design Principles

- **Library-first**: core logic lives in library crates with typed errors. The CLI and API are thin wrappers.
- **Standalone with jj in mind**: no VCS coupling yet, but crate boundaries are designed so a jj extension can consume `nimt-core` and `nimt-diff` directly.
- **File-based**: no content-addressed store in phase 1. The `.ast` format is self-contained.
- **Merkle optimization**: the diff engine skips entire subtrees when hashes match, making small-change diffs very fast.

## Dependency Graph

```
nimt-cli
  ├── nimt-core
  ├── nimt-diff ──> nimt-core
  ├── nimt-pretty ──> nimt-core
  ├── anyhow
  └── clap

nimt-core
  ├── tree-sitter
  ├── tree-sitter-typescript
  ├── sha2
  ├── xxhash-rust
  └── thiserror

nimt-diff
  ├── nimt-core
  └── thiserror

nimt-pretty
  ├── nimt-core
  ├── thiserror
  ├── serde
  └── toml
```
