# Diff Engine

The diff engine compares two `.ast` files and produces a list of structural edits. It uses Merkle hashing to skip unchanged subtrees entirely.

## Algorithm

### 1. Merkle Shortcut

Every node stores a subtree hash (xxh3) that incorporates its kind, identity, and all descendants' hashes. When comparing two nodes:

- **Hashes match** -- the entire subtree is identical. Skip it. This is the common case for most of a file.
- **Hashes differ** -- something changed in this subtree. Descend and compare children.

For a typical commit touching 1-2 functions in a file with hundreds of nodes, the diff engine examines only 10-30 nodes.

### 2. Child Matching

When a subtree differs, the engine collects the direct children of both the old and new nodes, then matches them by `(kind, identity)` pairs:

```
Old children:          New children:
  [A] fn: getUser       [A'] fn: getUser      <- matched (same kind+identity)
  [B] fn: formatUser    [C]  fn: getUserById   <- B deleted, C inserted
  [D] export_clause     [D'] export_clause     <- matched
```

Matching rules:
- Kind strings must be equal (e.g., both `function_declaration`).
- Identity strings must be equal (e.g., both `getUser`).
- First match wins (no backtracking).

### 3. Edit Generation

After matching:

- **Matched pairs**: recurse into them (their hashes already differed, so there are changes inside).
- **Unmatched old children**: emit `Delete` edits.
- **Unmatched new children**: emit `Insert` edits with the parent as context.

## Edit Types

```rust
enum Edit {
    Insert { parent: NodeRef, node: NodeRef },
    Delete { node: NodeRef },
    Update { node: NodeRef, old: NodeRef },
}
```

Each `NodeRef` carries the node's kind and identity (if any):

```rust
struct NodeRef {
    kind: String,              // e.g., "function_declaration"
    identity: Option<String>,  // e.g., Some("getUser")
}
```

## Output Format

Edits are displayed one per line:

```
  + function_declaration getUserById        (inserted)
  - function_declaration formatUser         (deleted)
  + property_signature role (in User)       (inserted, with parent context)
  ~ identifier getUser                      (updated)
```

- `+` for inserts
- `-` for deletes
- `~` for updates
- Parent context is shown in parentheses when the insert has a named parent

## Example Walkthrough

Given two versions of a file:

**Old:**
```typescript
interface User {
  id: number;
  name: string;
}

function getUser(id: number): User {
  return { id, name: "Alice" };
}
```

**New:**
```typescript
interface User {
  id: number;
  name: string;
  role: string;
}

function getUser(id: number, includeEmail: boolean): User {
  return { id, name: "Alice", role: "admin" };
}
```

**Diff process:**

1. Compare root `program` nodes -- hashes differ, descend.
2. Compare `interface_declaration: User` -- hashes differ (new property), descend.
3. Compare `interface_body` children:
   - `property_signature: id` matches, hashes equal -- skip.
   - `property_signature: name` matches, hashes equal -- skip.
   - No match for new `property_signature: role` -- **Insert**.
4. Compare `function_declaration: getUser` -- hashes differ, descend.
5. Compare `formal_parameters` children:
   - `required_parameter` matches (first unnamed param), recurse -- may find changes inside.
   - No match for new second `required_parameter` -- **Insert**.
6. Compare `statement_block` -- descend into return value, find new `pair` node for `role` -- **Insert**.

**Output:**

```
  + property_signature role
  + required_parameter
  + pair
```

## Limitations (Phase 1)

- **No move detection**: if a function moves between files, it appears as a delete + insert rather than a move.
- **No fuzzy matching**: nodes must match exactly on `(kind, identity)`. A renamed function is a delete + insert.
- **Positional ambiguity**: if multiple children share the same kind and have no identity (e.g., two unnamed `required_parameter` nodes), the first-match heuristic may misalign them.
- **No GumTree fallback**: the full GumTree algorithm (which handles moves and fuzzy matches) is planned but not yet implemented.

## Performance

The Merkle shortcut means diff cost scales with the size of the change, not the size of the file:

| Scenario | Nodes examined |
|----------|---------------|
| No changes | 1 (root only) |
| One function body changed | ~10-20 |
| New function added | ~5-10 |
| Large refactor | Proportional to changed subtrees |
