# Web UI

A React frontend for visualizing ASTs and structural diffs, backed by an Elysia REST API that calls the Rust library in-process through `@nimt/napi`.

## Tech Stack

| Layer | Technology | Purpose |
|-------|-----------|---------|
| Frontend | React 19, TanStack Router, TanStack Query | SPA with routing and server state |
| API | Elysia | REST endpoints with schema validation |
| Bindings | `@nimt/napi` | `parse` and `diff` from `libs/nimt-napi` |
| Runtime | Bun | Server runtime and package manager |
| Build | Vite | Frontend bundling and dev server |

## Setup

```bash
cd ui
bun install
```

## Development

Run both servers in separate terminals:

```bash
# Terminal 1: Elysia API server on port 3000
bun run dev:api

# Terminal 2: Vite dev server on port 5173
bun run dev:web
```

Open http://localhost:5173. The Vite dev server proxies all `/api` requests to the Elysia backend.

The API server loads the `@nimt/napi` addon from `libs/nimt-napi` (`bun install` links it). Build or rebuild the addon after changing Rust code; see `libs/nimt-napi/package.json` for the build script. `PORT` sets the API port and `NIMT_MAX_SOURCE_SIZE` the request body limit (default 1 MiB).

## Production Build

```bash
cd ui
bun run build
```

Outputs static files to `ui/dist/`.

## Pages

### Parse (`/`)

Paste source (ts, tsx, js, jsx or rs) into the editor and click **Parse**. The AST is displayed as a collapsible tree below.

- Nodes expand/collapse on click (expanded by default to depth 3).
- Node kinds are shown in accent color, identities in default text color.
- The sample code is pre-filled with a simple snippet.

### Diff (`/diff`)

Paste old source on the left and new source on the right, then click **Diff**.

- Inserts (`+`) are highlighted green.
- Deletes (`-`) are highlighted red.
- Updates (`~`) are highlighted yellow.
- Pre-filled with sample code showing a property addition, parameter change, and function swap.

## Project Structure

```
ui/
├── package.json
├── tsconfig.json
├── vite.config.ts
├── index.html
├── server/
│   ├── index.ts                 # Starts the server
│   └── app.ts                   # Elysia app, routes, calls @nimt/napi
└── src/
    ├── main.tsx                 # React entry point
    ├── App.tsx                  # Router + QueryClient setup
    ├── styles.css               # Global styles (dark theme)
    ├── api/
    │   └── client.ts            # TanStack Query mutation hooks
    ├── components/
    │   ├── AstTree.tsx          # Collapsible tree viewer
    │   ├── DiffSummaryBar.tsx   # Insert/delete/update counts
    │   └── SourceDiffView.tsx   # Source with highlighted changes
    └── routes/
        ├── parse.tsx            # Parse page
        └── diff.tsx             # Diff page
```

## Components

### `AstTree`

Renders the `AstNode[]` returned by `/api/parse` as a collapsible tree.

1. `buildTree` (`utils/ast.ts`) links nodes by `parentIndex` into a `TreeNode` structure.
2. Each node is a `TreeNodeView` with an expand/collapse toggle.
3. Nodes at depth < 3 are expanded by default.

### `SourceDiffView` and `DiffSummaryBar`

`SourceDiffView` shows the old and new source with the edits from `/api/diff` highlighted (spans built by `utils/diff.ts`). `DiffSummaryBar` shows the insert, delete and update counts.

## Hooks

### `useParse()`

TanStack Query mutation that posts to `/api/parse`.

```typescript
const parse = useParse()
parse.mutate({ source: "const x = 1;", language: "ts" })
// parse.data?.nodes -- the flat AstNode[] array
```

### `useDiff()`

TanStack Query mutation that posts to `/api/diff`.

```typescript
const diff = useDiff()
diff.mutate({ old: "...", new: "...", language: "ts" })
// diff.data?.edits and diff.data?.summary
```

Both hooks provide `isPending`, `isError`, `error`, and `data` states.
