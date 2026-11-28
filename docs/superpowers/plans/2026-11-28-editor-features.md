# Editor features — plan (2026-11-28)

Branch: `t3/editor-features`. Approved 2026-11-28 ("you do it"): LSP uses servers
on PATH (commands in settings; missing → features off, status bar says so;
nothing installed). Format on save off by default. Found locally: rust-analyzer,
rustfmt, node; not found: typescript-language-server, prettier.

## Data
- `~/.config/nimt/settings.json` (serde_json): font_size, theme (dark|light),
  soft_wrap, tab_size, format_on_save { "ts": cmd, "rs": cmd } (off by default),
  lsp { "ts": "typescript-language-server --stdio", "rs": "rust-analyzer" }.
  Live reload (reload.rs stamp check).
- `.nimt/editor-session.json` per repo: panes [{ tabs [{path, cursor, scroll}],
  active }], active pane, file-tree expanded dirs.
- No new store objects. New crate: `lsp-types` (serde_json/ignore already in tree).

## Slices (each a Sonnet implementer; review after 3 and 6, final review)
1. Settings + themes: settings.rs, theme.rs (dark/light palettes; all colors
   via the theme), cmd +/- / cmd-0, soft wrap, tab size, format on save.
2. File tree + project search: file_tree.rs (left sidebar, lazy dirs,
   reveal active file, cmd-shift-e), project_search.rs (cmd-shift-f, parallel
   literal search over the ignore walk, grouped results, click/enter jumps).
3. Split panes + session restore: Pane (tabs + active) in workspace.rs, 1–3
   panes (cmd-\ split, cmd-1/2/3 focus, move tab to other pane), session save on
   change/quit, restore on open.
4. Inline blame + time travel: per-statement blame gutter (toggle, cached per
   HEAD via Repo::blame); History rows open the file at that change read-only;
   "restore this statement" splices the old anchor text.
5. Structural diff view: diff tab (old | new columns aligned per anchor;
   rename/move/insert/delete marks) from the Changes panel or a change.
6. Bookmarks & merge: switcher mode listing bookmarks → checkout / merge /
   create; dirty → save prompt; after merge open conflicted files; "next
   conflict" across files.
7. Smarter structural edits: extract to function (params from scope.rs),
   swap arguments/parameters, select siblings, duplicate statement; intents.
8. Language server: lsp/ JSON-RPC over stdio, doc sync (incremental via
   IncrementalParser edits), diagnostics (underline, gutter, status count),
   go to definition (F12/cmd-click, cross-file via workspace), hover, completion
   (ctrl-space + trigger chars). Tested against rust-analyzer.

## Status (2026-11-28)
All 8 slices done, plus soft wrap; three review rounds (after 3, 6, and a final
review), each with one fix commit. 263 editor tests pass; UI interaction not
exercised (no keystrokes from agents), only launch checks.

Limitations kept:
- Split panes open a second independent view of a file (edits sync on save via
  reload); the language server document is owned by the first view.
- LSP protocol types are hand-rolled on serde_json (no lsp-types crate).
  rust-analyzer on this machine is a rustup shim without the component, so the
  real-server integration test skips (`rustup component add rust-analyzer`);
  TypeScript needs `typescript-language-server` on PATH.
- Extract function: Rust needs annotated types for captured variables and
  refuses non-Copy receivers / `&mut`; arrow-function bodies unsupported.
- Soft wrap: tabs count as one column, wide chars as one; add-cursor above/
  below, find-jump and goto move by buffer line.
- Blame uses `Repo::last_touched`; hover on blame cells does nothing.
- Project search: ASCII case folding; results arrive in one batch.
