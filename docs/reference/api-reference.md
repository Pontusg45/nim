# API Reference

The REST API is served by Elysia on port 3000. All endpoints accept and return JSON.

## `POST /api/parse`

Parse TypeScript source and return the AST tree representation.

### Request

```json
{
  "source": "function greet(name: string) { return `Hello, ${name}`; }",
  "language": "ts"
}
```

| Field | Type | Required | Description |
|-------|------|----------|-------------|
| `source` | `string` | Yes | TypeScript source code |
| `language` | `"ts"` \| `"tsx"` \| `"js"` \| `"jsx"` \| `"rs"` | Yes | Source language |

### Response (200)

```json
{
  "tree": "program\n  function_declaration: greet\n    identifier: greet\n    ..."
}
```

| Field | Type | Description |
|-------|------|-------------|
| `tree` | `string` | Indented AST tree (same output as `nimt print`) |

### Errors

| Status | Cause |
|--------|-------|
| 400 | Invalid request body (missing fields, wrong types, oversized source, unsupported language) — `VALIDATION_ERROR` |
| 404 | Unknown route |
| 500 | Internal error |

---

## `POST /api/diff`

Structural diff between two TypeScript sources.

### Request

```json
{
  "old": "function getUser(id: number) { ... }",
  "new": "function getUser(id: number, email: string) { ... }",
  "language": "ts"
}
```

| Field | Type | Required | Description |
|-------|------|----------|-------------|
| `old` | `string` | Yes | Old TypeScript source |
| `new` | `string` | Yes | New TypeScript source |
| `language` | `"ts"` \| `"tsx"` \| `"js"` \| `"jsx"` \| `"rs"` | Yes | Source language |

### Response (200)

```json
{
  "diff": "  + required_parameter \n  - string \n  + ternary_expression \n"
}
```

| Field | Type | Description |
|-------|------|-------------|
| `diff` | `string` | Edit lines (same output as `nimt diff`). Empty or `"No structural changes\n"` if identical. |

### Errors

| Status | Cause |
|--------|-------|
| 400 | Invalid request body (see above) — `VALIDATION_ERROR` |
| 500 | Internal error |

---

## Implementation Details

### Effect Service Layer

API handlers delegate to the Effect service in `server/services/nimt.ts`. Each call:

1. Creates a temporary directory (`mkdtemp`).
2. Writes source code to temp `.ts` / `.tsx` files.
3. Spawns the `nimt` binary with appropriate arguments.
4. Captures stdout (the result) and stderr (errors).
5. Cleans up the temp directory (guaranteed via `Effect.acquireUseRelease`).

The `NimtError` tagged error type surfaces CLI failures with the stderr message.

### Binary Path

The service resolves the `nimt` binary path in this order:

1. `NIMT_BIN` environment variable (if set).
2. `../../../target/debug/nimt` relative to the service file (default for development).

### Request Validation

Elysia validates request bodies using TypeBox schemas. Invalid requests are rejected with 400 (`VALIDATION_ERROR`) before reaching the handler.
