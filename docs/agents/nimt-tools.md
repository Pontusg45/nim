# nimt code tools for agents

`nimt mcp` is an MCP server (newline-delimited JSON-RPC over stdio) that gives a coding agent declaration-level views and edits of TypeScript, TSX and Rust code, plus structural history when the project is a nimt repository. It works on the project root (the nimt repo root, else the working directory; override with `--root`).

## Install

```bash
cargo install --path libs/nimt-cli     # installs the `nimt` binary
```

This repo's `.mcp.json` runs `scripts/nimt-mcp`, which starts the server from this checkout's own release build (`target/release/nimt`, used directly when newer than every `libs/*/src` file and `Cargo.lock`; otherwise it first runs `cargo build -q --release -p nimt-cli`, output on stderr only). The first start after a fresh clone or a code change therefore compiles, which takes a few minutes; later starts are instant. cargo is found via `$CARGO`, `~/.cargo/bin/cargo`, then `PATH`; the repo root comes from the script's own location, and the server discovers the project root from its cwd unless `--root` is given. So a stale installed `nimt` cannot break it. In other projects, install `nimt` and register it:

```bash
claude mcp add --scope user nimt -- nimt mcp     # every project
# or a project-level .mcp.json: {"mcpServers": {"nimt": {"command": "nimt", "args": ["mcp"]}}}
```

Troubleshooting: `nimt mcp --check` prints `{"name","version","tools"}` as JSON and exits 0; an installed binary that predates `nimt mcp` fails here (reinstall with the `cargo install` line above).

## Tools

Paths are relative to the project root. Names are dotted (`Cart.checkout`); a unique suffix works for reads, and `name#LINE` disambiguates same-named declarations in the edit tools.

Read:
- `outline(path, skeleton?, max_results?)`: use to learn what a file or directory contains; `skeleton=true` adds signatures with bodies elided.
- `symbol(path, name, max_lines?)`: use to read one declaration instead of the whole file.
- `find_symbol(query, max_results?)`: use when you know part of a name but not where it lives.
- `context(path, line)`: use to interpret a stack trace, compiler error or grep hit (enclosing declarations and statement).
- `references(path, name | line+col, max_results?)`: use to find call sites; in-file results are scope-aware, other files are textual matches.

Edit (all take `dry_run`; they refuse and leave the file untouched if the result would not parse, and return a compact diff):
- `edit_in_symbol(path, name, old, new, occurrence?)`: **the default for small changes.** Exact-substring replace inside one declaration (copy `old` from `symbol`, whitespace included). Errors if `old` is missing, or ambiguous without `occurrence` (1-based; the error lists the line of each match).
- `replace_symbol(path, name, new_text)`: rewrite a whole declaration (its doc comment/attributes are part of it); use when most of it changes.
- `insert(path, text, after|before|inside, position?, contains?)`: add a declaration or statement. `after`/`before` take a declaration name, or `name:LINE` (the statement on that line inside the declaration), or a plain name plus `contains` (the first statement inside it containing that text). Plain names behave as before.
- `apply_edits(edits, dry_run?)`: several edits, possibly across files, as one atomic batch. Each edit is `{op, ...args}` with `op` one of `replace_symbol`, `edit_in_symbol`, `insert`, `delete_symbol`, `rename`, `move_symbol`. Ops apply in order on in-memory text (names are re-resolved, so later ops see earlier results); every touched file is validated once at the end; then all files are written together. On any failure nothing is written and the error names the op/file. One combined diff is returned.
- `delete_symbol(path, name)`: remove a declaration with its doc comment.
- `rename(path, name, new_name)`: scope-aware in-file rename; other-file matches are reported, not changed.
- `move_symbol(path, name, to_path?, after?, update_imports?)`: reorder within a file or move to another file. Moving to another file rewrites imports (default): TS `import`/`export … from` retargeted, merged and re-added in the source, the moved code's own imports copied; Rust `use` paths (grouped, `super::`, globs) rewritten, `pub(crate)` added if private. Changes are listed in `imports_updated`. Rust needs the destination declared with `mod`. Not handled: namespace imports, trait-method imports, other source items the moved code uses.
- `extract_function(path, start_line, end_line, name)`: pull whole statements into a new function.

History (nimt repositories only; elsewhere they return an error saying to use git):
- `history(path, name, max_entries?)`: use to learn why/when a declaration changed (hash, author, date, message, short edit lines such as `~ return_statement`, `R old → new`).
- `blame(path, name? | start_line+end_line?)`: use to see who last changed each line; reflects the committed (HEAD) version.
- `changes(path?)`: use to review uncommitted work as declaration-level edits per file.

## Workflows

- Understand a file: `outline(path, skeleton=true)`, then `symbol` for the parts you need.
- Find code: `find_symbol(query)`, then `symbol`.
- Small change: `symbol`, then `edit_in_symbol` (add `occurrence` if the text repeats).
- Refactor across call sites: one `apply_edits` call, so a refusal leaves everything untouched.
- Change one function wholesale: `symbol`, then `replace_symbol` with `dry_run=true`, then again without.
- Restructure: `move_symbol` (same or other file), `extract_function`, `rename`; imports are updated by `move_symbol`; fix other-file references of a renamed name by hand.
- Why did this change: `history(path, name)`, then `blame` for line-level detail; `changes` for what is uncommitted.

## Limits

- TypeScript, TSX and Rust only.
- Cross-file references are textual identifier matches, not resolved symbols.
- `rename` only renames inside the file; `references` marks cross-file uses `exact` when they resolve through relative TS imports / Rust `use` paths (bare packages ignored).
- History tools need a nimt repository and committed files; blame granularity is the statement.

## Running manually

The same tools are available as JSON on the command line:

```bash
nimt code outline src/cart.ts --skeleton --pretty
nimt code symbol src/cart.ts Cart.checkout
nimt code replace-symbol src/cart.ts Cart.checkout --stdin --dry-run < new.ts
nimt code history src/cart.ts Cart.checkout -n 5
nimt code blame src/cart.ts --name Cart.checkout
nimt code changes
```

Use `nimt code --help` for the full list; `--root DIR` selects the project.
