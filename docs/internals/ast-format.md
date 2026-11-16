# .ast Binary Format

The `.ast` format is a compact binary representation of a TypeScript AST, optimized for structural diffing via Merkle hashes.

## File Layout

```
+--------------------------------------+
| Header                    (44 bytes) |
+--------------------------------------+
| Node Table          (N * 35 bytes)   |
+--------------------------------------+
| Kind Table             (variable)    |
+--------------------------------------+
| String Table           (variable)    |
+--------------------------------------+
```

All multi-byte integers are little-endian.

## Header

| Field | Type | Size | Description |
|-------|------|------|-------------|
| Magic | `[u8; 4]` | 4 | `AST\x01` (0x41 0x53 0x54 0x01) |
| Version | `u16` | 2 | Format version (currently 1) |
| Language | `u16` | 2 | Language ID: 1 = TypeScript, 2 = TSX |
| Source hash | `[u8; 32]` | 32 | SHA-256 of the original source text |
| Node count | `u32` | 4 | Number of nodes in the node table |

Total: 44 bytes.

## Node Table

A flat array of fixed-size node records. Nodes are stored in depth-first order (matching tree-sitter's traversal).

| Field | Type | Size | Description |
|-------|------|------|-------------|
| kind | `u16` | 2 | Index into the kind table |
| flags | `u8` | 1 | Reserved (0 for now) |
| identity | `u32` | 4 | Index into string table, or `NULL_INDEX` |
| parent | `u32` | 4 | Parent node index, or `NULL_INDEX` for root |
| first_child | `u32` | 4 | First child node index, or `NULL_INDEX` if leaf |
| next_sibling | `u32` | 4 | Next sibling node index, or `NULL_INDEX` if last |
| subtree_hash | `u64` | 8 | xxh3 Merkle hash of this subtree |
| span_start | `u32` | 4 | Byte offset of node start in source |
| span_end | `u32` | 4 | Byte offset of node end in source |

Total per node: 35 bytes. `NULL_INDEX` is `0xFFFFFFFF` (`u32::MAX`).

### Tree links

Nodes form a tree via three link fields:

- `parent` -- points up. Root node has `NULL_INDEX`.
- `first_child` -- points to the first child. Leaf nodes have `NULL_INDEX`.
- `next_sibling` -- forms a linked list of siblings. Last sibling has `NULL_INDEX`.

This is a left-child right-sibling representation, enabling O(1) access by index and compact storage.

### Identity field

The identity captures the "name" of a node:

- For declarations (`function_declaration`, `class_declaration`, `interface_declaration`): the declaration name (e.g., `getUser`).
- For leaf nodes with no children: the source text (e.g., `"hello"` for a string literal, `42` for a number).
- For structural nodes without a name field: `NULL_INDEX`.

Identity is used by the diff engine to match nodes across versions.

### Subtree hash

Each node stores an xxh3 hash computed from:

1. The node's `kind` (u16)
2. The node's `identity` (u32)
3. All children's subtree hashes (in order)

Hashes are computed bottom-up after parsing. This creates a Merkle tree where any change to a subtree propagates upward, enabling the diff engine to skip unchanged regions in O(1).

## Kind Table

Maps `u16` kind IDs to tree-sitter node kind strings (e.g., `function_declaration`, `identifier`, `type_annotation`).

| Field | Type | Size |
|-------|------|------|
| Count | `u16` | 2 |
| For each entry: | | |
| -- String length | `u16` | 2 |
| -- String data | `[u8]` | length bytes (UTF-8) |

Kind IDs are assigned incrementally as new kinds are encountered during parsing. The kind table is specific to each `.ast` file.

## String Table

Deduplicated storage for identifiers, literals, and other text content.

| Field | Type | Size |
|-------|------|------|
| Count | `u32` | 4 |
| For each entry: | | |
| -- String length | `u32` | 4 |
| -- String data | `[u8]` | length bytes (UTF-8) |

String IDs are assigned incrementally. Interning ensures each unique string is stored once.

## Parsing Pipeline

```
TypeScript source
       |
       v
  tree-sitter (produces CST with named + anonymous nodes)
       |
       v
  Walk named children only (skip punctuation: { } ; , etc.)
       |
       v
  For each named node:
    - Intern kind string -> kind_table -> u16 ID
    - Extract identity:
        if node has "name" field -> intern name -> string_table -> u32 ID
        else if leaf node -> intern source text -> string_table -> u32 ID
        else -> NULL_INDEX
    - Record span_start, span_end from tree-sitter byte offsets
    - Link to parent, wire first_child/next_sibling
       |
       v
  Compute subtree hashes bottom-up (reverse iteration)
       |
       v
  AstFile ready for serialization
```

## Example

For this TypeScript:

```typescript
function greet(name: string): string {
  return `Hello, ${name}!`;
}
```

The `.ast` file contains approximately 12 nodes:

```
program
  function_declaration: greet          (kind=1, identity="greet")
    identifier: greet                  (kind=2, identity="greet")
    formal_parameters                  (kind=3, identity=NULL)
      required_parameter               (kind=4, identity=NULL)
        identifier: name               (kind=2, identity="name")
        type_annotation                (kind=5, identity=NULL)
          predefined_type: string      (kind=6, identity="string")
    type_annotation                    (kind=5, identity=NULL)
      predefined_type: string          (kind=6, identity="string")
    statement_block                    (kind=7, identity=NULL)
      return_statement                 (kind=8, identity=NULL)
        template_string                (kind=9, identity=NULL)
          ...
```

Notice that `"string"` appears once in the string table despite being used twice, and `predefined_type` has kind ID 6 everywhere.
