# CLI Reference

The `nimt` binary provides three subcommands for working with AST representations of TypeScript files.

## `nimt parse`

Parse a TypeScript file into the `.ast` binary format.

```
nimt parse <INPUT> [-o <OUTPUT>]
```

| Argument | Required | Description |
|----------|----------|-------------|
| `INPUT` | Yes | TypeScript source file (`.ts` or `.tsx`) |
| `-o`, `--output` | No | Output path. Defaults to `<INPUT>.ast` |

**Examples:**

```bash
# Write sample.ast next to the source
nimt parse src/index.ts

# Specify output path
nimt parse src/app.tsx -o build/app.ast
```

**Output:**

```
Parsed 65 nodes, wrote src/index.ast
```

## `nimt diff`

Structural diff between two files. Accepts `.ts`, `.tsx`, or `.ast` files in any combination.

```
nimt diff <OLD> <NEW>
```

| Argument | Required | Description |
|----------|----------|-------------|
| `OLD` | Yes | Old file (`.ts`, `.tsx`, or `.ast`) |
| `NEW` | Yes | New file (`.ts`, `.tsx`, or `.ast`) |

If a `.ts` or `.tsx` file is given, it is parsed on the fly. If a `.ast` file is given, it is read directly from the binary format.

**Examples:**

```bash
# Diff two TypeScript files
nimt diff old.ts new.ts

# Diff a stored .ast against a source file
nimt diff baseline.ast current.ts

# Diff two .ast files
nimt diff v1.ast v2.ast
```

**Output format:**

```
  + property_signature role
  - function_declaration formatUser
  + function_declaration getUserById
```

- `+` -- node was inserted
- `-` -- node was deleted
- `~` -- node was updated

Inserts include the parent context when available:

```
  + required_parameter (in getUser)
```

If there are no changes:

```
No structural changes
```

## `nimt print`

Display the AST structure of a file as an indented tree.

```
nimt print <INPUT>
```

| Argument | Required | Description |
|----------|----------|-------------|
| `INPUT` | Yes | File to display (`.ts`, `.tsx`, or `.ast`) |

**Examples:**

```bash
# Print from source (parses on the fly)
nimt print src/index.ts

# Print from binary format
nimt print src/index.ast
```

**Output:**

Each line shows the node kind and, if present, the node identity (name or text content):

```
program
  function_declaration: getUser
    identifier: getUser
    formal_parameters
      required_parameter
        identifier: id
        type_annotation
          predefined_type: number
    type_annotation
      type_identifier: User
    statement_block
      return_statement
        object
          shorthand_property_identifier: id
```

Indentation (2 spaces per level) reflects the tree depth.

## Language Detection

The language is determined by file extension:

| Extension | Language |
|-----------|---------|
| `.tsx` | TypeScript JSX |
| `.ts` (or anything else) | TypeScript |

## Exit Codes

| Code | Meaning |
|------|---------|
| 0 | Success |
| 1 | Error (parse failure, invalid file, I/O error) |
