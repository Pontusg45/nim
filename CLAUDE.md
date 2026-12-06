# Working in this repo

- Build: `cargo build`. Test: `cargo test` (or `cargo test -p nimt-code -p nimt-cli`). `nimt-editor` (gpui) is not a default member: use `cargo test --workspace` or `-p nimt-editor` to include it. UI: `cd ui && bun run typecheck && bun run test` (needs `libs/nimt-napi` built: `bun run build:debug` there).
- The `nimt` MCP server (see `.mcp.json`, started by `scripts/nimt-mcp`) gives declaration-level tools for TS/TSX/Rust. Prefer them to reading and rewriting whole files: `outline`/`symbol`/`find_symbol` to read, `replace_symbol`/`insert`/`rename` to edit (use `dry_run` first), `history`/`blame`/`changes` for why code changed.
- Details, workflows and limits: `docs/agents/nimt-tools.md`. Troubleshoot the server with `nimt mcp --check`.
