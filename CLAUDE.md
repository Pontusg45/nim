# Working in this repo

- Build: `cargo build`. Test: `cargo test` (or `cargo test -p nimt-code -p nimt-cli`). UI type-check: `cd ui && bunx tsc --noEmit`.
- The `nimt` MCP server (see `.mcp.json`, started by `scripts/nimt-mcp`) gives declaration-level tools for TS/TSX/Rust. Prefer them to reading and rewriting whole files: `outline`/`symbol`/`find_symbol` to read, `replace_symbol`/`insert`/`rename` to edit (use `dry_run` first), `history`/`blame`/`changes` for why code changed.
- Details, workflows and limits: `docs/agents/nimt-tools.md`. Troubleshoot the server with `nimt mcp --check`.
