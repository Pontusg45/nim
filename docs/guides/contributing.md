# Contributing

## Development Setup

### Prerequisites

- Rust stable toolchain (`rustup`)
- Bun v1.0+

### Build

```bash
# Build all Rust crates
cargo build

# Install UI dependencies
cd ui && bun install
```

### Run Tests

```bash
# Rust tests
cargo test

# TypeScript type-check
cd ui && bunx tsc --noEmit
```

### Run Locally

```bash
# Build the CLI first
cargo build

# Start the API server (terminal 1)
cd ui && bun run dev:api

# Start the frontend (terminal 2)
cd ui && bun run dev:web
```

## Project Layout

```
nim/
├── Cargo.toml                # Rust workspace root
├── libs/
│   ├── nimt-core/            # .ast format, parser, hashing
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── format.rs     # Binary format types + serialization
│   │       ├── parser.rs     # tree-sitter integration
│   │       └── error.rs
│   ├── nimt-diff/            # Structural diff engine
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── diff.rs       # Diff algorithm
│   │       └── error.rs
│   ├── nimt-pretty/          # Renderer
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── render.rs     # Tree-text renderer
│   │       ├── config.rs     # RenderConfig (serde)
│   │       └── error.rs
│   └── nimt-cli/             # CLI binary
│       └── src/
│           └── main.rs
├── ui/                       # Web frontend + API
│   ├── server/               # Elysia + Effect
│   └── src/                  # React + TanStack
├── fixtures/                 # Test TypeScript files
└── docs/                     # Documentation
```

## Conventions

### Rust

- **Edition**: 2021
- **Error handling**: `thiserror` in library crates, `anyhow` in the CLI.
- **Testing**: `insta` for snapshot tests. Test fixtures live in `fixtures/`.
- **Dependencies**: declared in `[workspace.dependencies]` and referenced with `.workspace = true` in each crate.

### TypeScript

- **Runtime**: Bun
- **Bundler**: Vite
- **Framework**: React 19 with TanStack Router and TanStack Query
- **Server**: Elysia with Effect for service composition
- **Strict mode**: `tsconfig.json` has `"strict": true`

### General

- No MSRV pin. Use latest stable Rust.
- Minimal comments -- code should be self-explanatory.
- No formatting wars -- the project uses default formatters (`cargo fmt` for Rust).

## Adding a New Language

To add support for a new language (e.g., Python):

1. Add the tree-sitter grammar crate to `libs/nimt-core/Cargo.toml` (e.g., `tree-sitter-python`).
2. Add a new `LANG_*` constant in `format.rs`.
3. Add a match arm in `parser.rs` to create the parser with the new language.
4. Add a match arm in `nimt-cli/src/main.rs` `detect_language()` for the file extension.
5. Add fixture files in `fixtures/`.

The `.ast` format, diff engine, and renderer are language-agnostic -- they operate on tree-sitter node kinds regardless of the source language.

## Adding a New CLI Command

1. Add a new subcommand in `libs/nimt-cli/src/main.rs` using `clap::Command`.
2. Add a handler function (`cmd_*`).
3. Wire it in the `match matches.subcommand()` block.

## Phase 1 Scope

Current phase focuses on:

- TypeScript only (`.ts` and `.tsx`)
- Parse, diff, and print operations
- File-based storage (no content-addressed store)
- Comments and whitespace skipped
- Basic child matching by `(kind, identity)`

See [Architecture](../internals/architecture.md) for the full vision and future phases.
