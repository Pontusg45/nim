# Web UI

A React frontend for visualizing ASTs and structural diffs, backed by an Elysia REST API that wraps the Rust CLI.

## Tech Stack

| Layer | Technology | Purpose |
|-------|-----------|---------|
| Frontend | React 19, TanStack Router, TanStack Query | SPA with routing and server state |
| API | Elysia | REST endpoints with schema validation |
| Services | Effect | Composable async operations with error handling |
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

The API server must be able to find the `nimt` binary. By default it looks at `../../target/debug/nimt` relative to the server file. Override with:

```bash
NIMT_BIN=/path/to/nimt bun run dev:api
```

Make sure you've run `cargo build` before starting the API server.

## Production Build

```bash
cd ui
bun run build
```

Outputs static files to `ui/dist/`.

## Pages

### Parse (`/`)

Paste TypeScript source into the editor and click **Parse**. The AST is displayed as a collapsible tree below.

- Nodes expand/collapse on click (expanded by default to depth 3).
- Node kinds are shown in accent color, identities in default text color.
- The sample code is pre-filled with a simple TypeScript snippet.

### Diff (`/diff`)

Paste old TypeScript on the left and new TypeScript on the right, then click **Diff**.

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
│   ├── index.ts                 # Elysia app, route definitions
│   └── services/
│       └── nimt.ts              # Effect service wrapping the CLI binary
└── src/
    ├── main.tsx                 # React entry point
    ├── App.tsx                  # Router + QueryClient setup
    ├── styles.css               # Global styles (dark theme)
    ├── api/
    │   └── client.ts            # TanStack Query mutation hooks
    ├── components/
    │   ├── AstTree.tsx          # Collapsible tree viewer
    │   └── DiffView.tsx         # Colored diff display
    └── routes/
        ├── parse.tsx            # Parse page
        └── diff.tsx             # Diff page
```

## Components

### `AstTree`

Receives the raw tree-text output from `nimt print` and renders it as an interactive tree.

1. Parses the indented text into a nested `TreeNode[]` structure (regex-based, using indentation depth).
2. Renders each node as a `TreeNodeView` with expand/collapse toggle.
3. Nodes at depth < 3 are expanded by default.

### `DiffView`

Receives the raw diff output from `nimt diff` and renders each line with semantic coloring based on the edit prefix (`+`, `-`, `~`).

## Hooks

### `useParse()`

TanStack Query mutation that posts to `/api/parse`.

```typescript
const parse = useParse()
parse.mutate({ source: "const x = 1;", language: "ts" })
// parse.data?.tree -- the AST tree text
```

### `useDiff()`

TanStack Query mutation that posts to `/api/diff`.

```typescript
const diff = useDiff()
diff.mutate({ old: "...", new: "...", language: "ts" })
// diff.data?.diff -- the diff output text
```

Both hooks provide `isPending`, `isError`, `error`, and `data` states.
