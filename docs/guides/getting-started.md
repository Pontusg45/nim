# Getting Started

## Prerequisites

- [Rust](https://rustup.rs/) stable toolchain
- [Bun](https://bun.sh/) v1.0+ (for the web UI only)

## Installation

Clone the repository and build:

```bash
git clone <repo-url>
cd nim

# Build the Rust crates (the desktop editor, nimt-editor, is built separately with -p nimt-editor)
cargo build

# Optional: install UI dependencies
cd ui && bun install
```

The CLI binary is at `target/debug/nimt` (or `target/release/nimt` with `cargo build --release`). Install it with `cargo install --path libs/nimt-cli`.

nimt reads TypeScript (`.ts`, `.mts`, `.cts`), TSX, JavaScript (`.js`, `.jsx`, `.mjs`, `.cjs`) and Rust (`.rs`). Any other extension fails with "unsupported file type".

## Quick Start

### Parse a source file

```bash
cargo run -p nimt-cli -- parse fixtures/sample.ts
```

This produces `fixtures/sample.ast` -- a compact binary representation of the AST.

### View the AST

```bash
cargo run -p nimt-cli -- print fixtures/sample.ast
```

Output:

```
program
  interface_declaration: User
    type_identifier: User
    interface_body
      property_signature: id
        property_identifier: id
        type_annotation
          predefined_type: number
      property_signature: name
        ...
  function_declaration: getUser
    identifier: getUser
    formal_parameters
      ...
```

You can also pass source files directly -- nimt parses on the fly:

```bash
cargo run -p nimt-cli -- print fixtures/sample.ts
```

### Diff two files

```bash
cargo run -p nimt-cli -- diff fixtures/sample.ts fixtures/sample_modified.ts
```

Output:

```
  + property_signature role
  + required_parameter
  - string
  + ternary_expression
  + pair
  - function_declaration formatUser
  - export_specifier formatUser
  + export_specifier getUserById
  + function_declaration getUserById
```

Instead of line-level noise, you see semantic changes: a property was added, a function was removed, another was introduced. `nimt diff main..HEAD` diffs every supported file changed between two git revisions.

### Track history structurally

```bash
nimt vcs init
nimt vcs commit -m "first"
nimt vcs log
nimt vcs blame src/a.ts
```

See the [CLI reference](../reference/cli-reference.md#nimt-vcs).

### Run the Web UI

In two separate terminals:

```bash
# Terminal 1: API server
cd ui && bun run dev:api   # needs the @nimt/napi addon built; see the Web UI guide

# Terminal 2: Frontend dev server
cd ui && bun run dev:web
```

Open http://localhost:5173. Paste source on the Parse page or compare two snippets on the Diff page.

## Next Steps

- [CLI Reference](../reference/cli-reference.md) -- full command documentation
- [Architecture](../internals/architecture.md) -- how the system is structured
- [AST Format](../internals/ast-format.md) -- the `.ast` binary format specification
- [Web UI](web-ui.md) -- frontend and API setup
- [Agent tools](../agents/nimt-tools.md) -- `nimt mcp` and `nimt code`
