# Contributing

## Development Setup

### Prerequisites

- Rust stable toolchain (`rustup`)
- Bun v1.0+

### Build

```bash
# Build the default Rust crates (nimt-editor is excluded; use -p nimt-editor)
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
│   ├── nimt-core/            # .ast format, tree-sitter parsing, hashing, languages
│   ├── nimt-diff/            # Structural diff, anchors, three-way merge
│   ├── nimt-store/           # .nimt/ repo: changes, history, blame, git import/export
│   ├── nimt-code/            # Declaration-level agent tools
│   ├── nimt-cli/             # `nimt` binary (main.rs, vcs.rs, mcp.rs, git.rs, import.rs, export.rs)
│   ├── nimt-editor/          # gpui desktop editor (not in default-members)
│   ├── nimt-napi/            # Node bindings for the web UI
│   └── nimt-bench/           # Benchmarks
├── ui/                       # Web frontend + API
│   ├── server/               # Elysia app calling @nimt/napi
│   └── src/                  # React + TanStack
├── fixtures/                 # Sample source files
└── docs/                     # Documentation
```

See [Architecture](../internals/architecture.md) for what each crate contains.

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
- **Server**: Elysia, calling `@nimt/napi` in-process
- **Strict mode**: `tsconfig.json` has `"strict": true`

### General

- No MSRV pin. Use latest stable Rust.
- Minimal comments -- code should be self-explanatory.
- No formatting wars -- the project uses default formatters (`cargo fmt` for Rust).

## Adding a New Language

Supported today: TypeScript, TSX, JavaScript and Rust. To add another (e.g. Python):

1. Add the tree-sitter grammar crate to `libs/nimt-core/Cargo.toml`.
2. Add a `Language` variant, its extensions and its name parsing in `libs/nimt-core/src/language.rs`.
3. Wire the grammar into `parser.rs` and add its per-language spec (`spec.rs`) if the language has declarations.
4. Add fixture files in `fixtures/` and tests under `libs/nimt-core/tests/`.

CLI language detection goes through `Language::detect`, so the CLI needs no change; unknown extensions already fail with "unsupported file type".

## Adding a New CLI Command

1. Add a subcommand in `cli()` in `libs/nimt-cli/src/main.rs` using `clap::Command`.
2. Add a handler (`cmd_*`, or a module like `vcs.rs`/`mcp.rs` for larger groups).
3. Wire it in the `match matches.subcommand()` block.
4. Document it in the [CLI reference](../reference/cli-reference.md).
