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

## Status
(updated per slice)
