# CLI Reference

The `nimt` binary works on syntax trees of TypeScript, TSX, JavaScript and Rust files.

| Subcommand | Purpose |
|------------|---------|
| `parse`, `print`, `diff`, `search` | Work with single files and `.ast` snapshots |
| `vcs` | AST-native version control in `.nimt/` |
| `mcp` | MCP server for coding agents |
| `code` | The agent tools from the shell |
| `completions`, `man` | Shell completions and man page |

`nimt --help` and `nimt <subcommand> --help` always show the current flags; this page summarizes them.

## `nimt parse`

Parse a source file into the `.ast` binary format.

```
nimt parse <INPUT> [-o <OUTPUT>]
```

| Argument | Required | Description |
|----------|----------|-------------|
| `INPUT` | Yes | Source file (TypeScript, TSX, JavaScript or Rust) |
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

Structural diff between two files, two `ref:path` git blobs, or all files changed between two git revisions. Files may be any supported source file or `.ast`, in any combination.

```
nimt diff <OLD> <NEW>
nimt diff <REF1>..<REF2>
```

| Argument | Required | Description |
|----------|----------|-------------|
| `OLD` | Yes | Old file, `ref:path`, or `ref1..ref2` |
| `NEW` | Unless `OLD` is a range | New file or `ref:path` |

Source files are parsed on the fly. `ref1..ref2` diffs every supported file changed between the two revisions (any supported language). If a `.ast` file is given, it is read directly from the binary format.

**Examples:**

```bash
# Diff two source files
nimt diff old.ts new.ts

# Diff a file between git revisions, or all changed files in a range
nimt diff main:src/a.rs HEAD:src/a.rs
nimt diff main..HEAD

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
| `INPUT` | Yes | Source file or `.ast` |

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

## `nimt search`

Search a file's AST for matching nodes.

```
nimt search <INPUT> [-k <KIND>] [-i <TEXT>] [-d <DEPTH>] [-n <MAX>]
```

| Argument | Description |
|----------|-------------|
| `INPUT` | Source file or `.ast` |
| `-k`, `--kind` | Filter by node kind |
| `-i`, `--identity` | Filter by identity (substring match) |
| `-d`, `--depth` | Maximum tree depth to search |
| `-n`, `--max` | Maximum number of results |

## `nimt vcs`

AST-native version control. The store lives in `.nimt/`; every declaration and statement gets a stable id that survives renames, reformatting and moves. Run from the repository root.

| Command | Description |
|---------|-------------|
| `vcs init` | Create an empty repository in the current directory |
| `vcs commit -m <MSG> [--author <NAME>]` | Record the working copy as a change. Author defaults to `$NIMT_AUTHOR`, then `vcs config user.name`, then git's `user.name` |
| `vcs show [REV] [--stat]` | One change with a `summary` line of changed declarations and its structural edits against the first parent (`--stat`: only changed files) |
| `vcs config <KEY> [VALUE] [--unset]` | Get, set or remove a setting such as `user.name` |
| `vcs log [-n N] [--all] [--oneline]` | Changes, newest first, each with a summary of changed declarations (`+` added, `-` deleted, `~` modified, `>` moved, `old→new` renamed; `--oneline` omits it); `--all` includes every change reachable from HEAD and bookmarks |
| `vcs status [PATHS...]` | Changed files and unresolved conflicts |
| `vcs diff [FROM] [TO]` | Structural changes (default: HEAD vs working copy) |
| `vcs cat <PATH> [--rev REV]` | Print a file as of a revision |
| `vcs blame <PATH> [--rev REV] [--ignore-format]` | Change that last touched each line, per statement |
| `vcs history <PATH> <SYMBOL> [--rev REV] [--ignore-format]` | Changes to a declaration (`Foo.bar`) or the statement on a line (`:42`) |
| `vcs bookmark [NAME] [--rev REV] [-d]` | List, create, move or delete bookmarks |
| `vcs checkout <REV>` | Replace the working copy with a revision; a bookmark becomes active |
| `vcs merge <REV> [-m MSG] [--author NAME]` | Three-way merge per statement and token; conflicts are written as `<<<<<<<` markers |
| `vcs import <GIT_DIR> [-b BRANCH]... [-n N]` | Replay git history; branches become bookmarks |
| `vcs export <GIT_DIR> [-b BOOKMARK]...` | Write changes to a git repository (created bare if missing); bookmarks become branches |
| `vcs gc [--prune]` | Repack objects into one pack file; `--prune` drops unreachable objects |
| `vcs stats` | Store size by object kind and last import's commit times |

`vcs diff` prefixes: `R` rename, `~` update (`(format)` for whitespace/comment-only), `+` insert, `-` delete, `>` move, `?` change inside a syntax error.

```bash
nimt vcs init
nimt vcs commit -m "first"
nimt vcs bookmark topic && nimt vcs checkout topic
nimt vcs merge main
nimt vcs blame --ignore-format src/a.ts
nimt vcs history src/a.ts User.save
```

## `nimt mcp`

Runs the code-intelligence MCP server on stdio (newline-delimited JSON-RPC).

```
nimt mcp [--root <DIR>] [--check]
```

| Argument | Description |
|----------|-------------|
| `--root` | Project root (default: nimt repo root or working directory) |
| `--check` | Print the version and tool count as JSON and exit, for troubleshooting |

Register it in an MCP client such as `.mcp.json`. Tool descriptions and workflows are in [Agent tools](../agents/nimt-tools.md).

## `nimt code`

Runs the same declaration-level tools as `nimt mcp` from the shell and prints JSON.

```
nimt code [--root <DIR>] [--pretty] <TOOL> ...
```

| Tool | Description |
|------|-------------|
| `outline <PATH> [--skeleton]` | Declarations of a file or directory |
| `symbol <PATH> <NAME> [--max-lines N]` | Source of one declaration by dotted name |
| `find <QUERY> [-n N]` | Find declarations by fuzzy name |
| `context <PATH> <LINE>` | Declarations and statement enclosing a line |
| `refs <PATH> [NAME] [--line N --col N]` | References to an identifier |
| `history <PATH> <NAME>` | Changes that touched a declaration (nimt repo only) |
| `blame <PATH> [--name N] [--start N --end N]` | Per-line last-changing commit (nimt repo only) |
| `changes [PATH]` | Structural summary of working copy vs HEAD (nimt repo only) |
| `replace-symbol <PATH> <NAME>` | Replace a declaration |
| `edit-in-symbol <PATH> <NAME> <OLD> <NEW> [--occurrence N]` | Replace an exact substring inside one declaration |
| `apply-edits [--edits JSON]` | Apply a JSON array of edit ops atomically (stdin if omitted) |
| `insert <PATH> --after\|--before\|--inside <NAME>` | Insert text relative to a declaration |
| `delete-symbol <PATH> <NAME>` | Delete a declaration with its doc comment |
| `rename <PATH> <NAME> <NEW_NAME>` | Scope-aware in-file rename; reports other-file textual matches |
| `move-symbol <PATH> <NAME> [--to PATH] [--after NAME]` | Move within a file or to another file |
| `extract-function <PATH> <START> <END> <NAME>` | Extract whole statements into a new function |

Edit tools accept `--dry-run` to show the result without writing, and take new text via `--text` or `--stdin`. Run `nimt code <tool> --help` for exact flags.

## `nimt completions`

Print shell completions.

```bash
nimt completions zsh > ~/.zfunc/_nimt
```

`SHELL` is one of `bash`, `zsh`, `fish`, `elvish`, `powershell`.

## `nimt man`

Print the man page (roff).

```bash
nimt man > nimt.1
```

## Language Detection

The language is determined by file extension:

| Extension | Language |
|-----------|---------|
| `.ts`, `.mts`, `.cts` | TypeScript |
| `.tsx` | TSX |
| `.js`, `.jsx`, `.mjs`, `.cjs` | JavaScript |
| `.rs` | Rust |

Any other extension fails with `unsupported file type: <path>`. `.ast` files carry their language in the header.

## Exit Codes

| Code | Meaning |
|------|---------|
| 0 | Success |
| 1 | Error (unsupported file type, parse failure, invalid file, I/O error) |
