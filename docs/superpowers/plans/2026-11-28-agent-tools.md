# Agent tools — plan (2026-11-28)

Branch `t3/agent-tools`. Approved ("proceed"): project-scoped `.mcp.json`
registration (global `claude mcp add` documented), edit tools included.

Goal: let coding agents read and change code by declaration/statement instead
of whole files — fewer tokens, safer edits — via an MCP server (`nimt mcp`,
stdio JSON-RPC) and the same operations as JSON CLI (`nimt code …`).

## Data
No new store objects. Symbol index built lazily per server process, refreshed
by file mtime. Output caps (`max_lines`, `max_results`) everywhere.

## Slices
1. `libs/nimt-code` (new, gpui-free): move scope.rs, commands.rs, refactor.rs,
   outline.rs, fuzzy.rs (+ needed helpers/tests) out of nimt-editor; editor
   re-exports/uses them unchanged.
2. Read tools + MCP server: `outline(path|dir, skeleton)`, `symbol(path, name)`,
   `find_symbol(query)`, `context(path, line)`, `references(path, name)`;
   `nimt mcp` (initialize, tools/list, tools/call; newline-delimited JSON over
   stdio) and `nimt code <tool> --json`.
3. Edit tools: `replace_symbol`, `insert(after|before|inside)`, `delete_symbol`,
   `rename`, `move_symbol` (same/other file), `extract_function`; re-parse and
   refuse if the edit adds ERROR nodes; atomic writes; return a short
   structural diff (nimt-store `Repo::diff_paths` when in a nimt repo, else a
   line diff).
4. History tools + docs: `history(path, name)`, `blame(path, name|range)`,
   `changes()`; `.mcp.json`; `docs/agents/nimt-tools.md` (when to use which
   tool); README section.
Review after slice 4 (one fix round), then final verification.

## Status
(updated per slice)
- Slice 2 done: `nimt-code::tools` (outline, symbol, find_symbol, context, references), `nimt mcp`, `nimt code`.
- Slice 3 done: `nimt-code::edit` (replace_symbol, insert, delete_symbol, rename, move_symbol, extract_function), shared diff formatter `nimt_store::fmt`, MCP + `nimt code` wiring.
- Slice 4 done: `nimt-code::history` (history, blame, changes), `.mcp.json`, `docs/agents/nimt-tools.md`, README section.
