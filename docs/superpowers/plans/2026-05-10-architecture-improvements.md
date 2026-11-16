# Architecture Improvements Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deepen five shallow modules by consolidating language detection, absorbing nimt-pretty, centralizing error codes, implementing Edit::Update in the diff algorithm, and extracting tree reconstruction into a shared utility.

**Architecture:** Each task targets a specific architectural friction point. Tasks are ordered by dependency: Language enum first (foundational), then nimt-pretty absorption (removes a crate), then error codes (uses Language), then diff Update (self-contained), then UI utility extraction (UI-only). All five tasks touch `libs/nimt-napi/src/lib.rs` so they must be applied sequentially.

**Tech Stack:** Rust (nimt-core, nimt-diff, nimt-cli, nimt-napi), TypeScript (Elysia server, React UI), tree-sitter, napi-rs, insta (snapshot testing)

---

## Task 1: Consolidate Language Detection into nimt-core

Language detection is duplicated: `detect_language` in the CLI (file-extension-based) and `lang_from_str` in NAPI (string-based). Both are shallow 4-line functions. This task creates a single `Language` enum in nimt-core that both consumers use.

**Files:**
- Create: `libs/nimt-core/src/language.rs`
- Modify: `libs/nimt-core/src/lib.rs`
- Modify: `libs/nimt-core/src/parser.rs`
- Modify: `libs/nimt-core/src/format.rs` (remove `LANG_TYPESCRIPT`/`LANG_TSX` constants, update `AstFile`)
- Modify: `libs/nimt-cli/src/main.rs`
- Modify: `libs/nimt-napi/src/lib.rs`
- Modify: `libs/nimt-core/tests/parser_test.rs`
- Modify: `libs/nimt-diff/tests/diff_test.rs`
- Modify: `libs/nimt-pretty/tests/render_test.rs`
- Create: `libs/nimt-core/tests/language_test.rs`

- [ ] **Step 1: Write tests for the Language enum**

Create `libs/nimt-core/tests/language_test.rs`:

```rust
use std::path::Path;
use nimt_core::Language;

#[test]
fn from_str_ts() {
    assert_eq!("ts".parse::<Language>().unwrap(), Language::TypeScript);
}

#[test]
fn from_str_typescript() {
    assert_eq!("typescript".parse::<Language>().unwrap(), Language::TypeScript);
}

#[test]
fn from_str_tsx() {
    assert_eq!("tsx".parse::<Language>().unwrap(), Language::Tsx);
}

#[test]
fn from_str_invalid() {
    assert!("python".parse::<Language>().is_err());
}

#[test]
fn from_extension_tsx() {
    assert_eq!(Language::from_extension(Path::new("app.tsx")), Language::Tsx);
}

#[test]
fn from_extension_ts() {
    assert_eq!(Language::from_extension(Path::new("app.ts")), Language::TypeScript);
}

#[test]
fn from_extension_no_ext_defaults_typescript() {
    assert_eq!(Language::from_extension(Path::new("file")), Language::TypeScript);
}

#[test]
fn id_round_trip() {
    assert_eq!(Language::from_id(Language::TypeScript.id()).unwrap(), Language::TypeScript);
    assert_eq!(Language::from_id(Language::Tsx.id()).unwrap(), Language::Tsx);
}

#[test]
fn from_id_invalid() {
    assert!(Language::from_id(99).is_err());
}
```

- [ ] **Step 2: Run tests to confirm they fail**

Run: `cargo test -p nimt-core --test language_test 2>&1 | head -20`
Expected: Compilation error — `Language` type does not exist yet.

- [ ] **Step 3: Implement the Language enum**

Create `libs/nimt-core/src/language.rs`:

```rust
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    TypeScript,
    Tsx,
}

impl Language {
    pub fn id(self) -> u16 {
        match self {
            Language::TypeScript => 1,
            Language::Tsx => 2,
        }
    }

    pub fn from_id(id: u16) -> crate::Result<Self> {
        match id {
            1 => Ok(Language::TypeScript),
            2 => Ok(Language::Tsx),
            _ => Err(crate::Error::UnsupportedLanguage(format!("language id {id}"))),
        }
    }

    pub fn from_extension(path: &Path) -> Self {
        if path.extension().is_some_and(|e| e == "tsx") {
            Language::Tsx
        } else {
            Language::TypeScript
        }
    }
}

impl std::str::FromStr for Language {
    type Err = crate::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "ts" | "typescript" => Ok(Language::TypeScript),
            "tsx" => Ok(Language::Tsx),
            _ => Err(crate::Error::UnsupportedLanguage(s.to_string())),
        }
    }
}

impl std::fmt::Display for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Language::TypeScript => write!(f, "ts"),
            Language::Tsx => write!(f, "tsx"),
        }
    }
}
```

Update `libs/nimt-core/src/lib.rs`:

```rust
pub mod error;
pub mod format;
pub mod language;
pub mod parser;

pub use error::Error;
pub use language::Language;
pub type Result<T> = std::result::Result<T, Error>;
```

- [ ] **Step 4: Run Language tests to confirm they pass**

Run: `cargo test -p nimt-core --test language_test`
Expected: All 9 tests pass.

- [ ] **Step 5: Update parser.rs to accept Language instead of u16**

Replace the full contents of `libs/nimt-core/src/parser.rs`:

```rust
use tree_sitter::Parser;

use crate::format::{self, AstFile, Node, NULL_INDEX};
use crate::Language;

pub fn parse(source: &str, language: Language) -> crate::Result<AstFile> {
    let mut parser = Parser::new();
    let ts_lang = match language {
        Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        Language::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
    };
    parser
        .set_language(&ts_lang)
        .map_err(|e| crate::Error::Parse(e.to_string()))?;

    let tree = parser
        .parse(source, None)
        .ok_or_else(|| crate::Error::Parse("tree-sitter parse returned None".into()))?;

    let source_hash = format::compute_source_hash(source.as_bytes());
    let mut ast = AstFile::new(language.id(), source_hash);

    let root = tree.root_node();
    build_node(&mut ast, &root, NULL_INDEX, source.as_bytes());
    compute_hashes(&mut ast);

    Ok(ast)
}

fn build_node(ast: &mut AstFile, ts_node: &tree_sitter::Node, parent: u32, source: &[u8]) -> u32 {
    let kind_id = ast.kind_table.intern(ts_node.kind());

    let identity = if let Some(name_node) = ts_node.child_by_field_name("name") {
        let name = name_node.utf8_text(source).unwrap_or_default();
        ast.strings.intern(name)
    } else if ts_node.named_child_count() == 0 {
        let text = ts_node.utf8_text(source).unwrap_or_default();
        ast.strings.intern(text)
    } else {
        NULL_INDEX
    };

    let node_idx = ast.nodes.len() as u32;
    ast.nodes.push(Node {
        kind: kind_id,
        flags: 0,
        identity,
        parent,
        first_child: NULL_INDEX,
        next_sibling: NULL_INDEX,
        subtree_hash: 0,
        span_start: ts_node.start_byte() as u32,
        span_end: ts_node.end_byte() as u32,
    });

    let mut prev_child = NULL_INDEX;
    let child_count = ts_node.named_child_count();

    for i in 0..child_count {
        if let Some(child) = ts_node.named_child(i) {
            let child_idx = build_node(ast, &child, node_idx, source);
            if prev_child == NULL_INDEX {
                ast.nodes[node_idx as usize].first_child = child_idx;
            } else {
                ast.nodes[prev_child as usize].next_sibling = child_idx;
            }
            prev_child = child_idx;
        }
    }

    node_idx
}

fn compute_hashes(ast: &mut AstFile) {
    for i in (0..ast.nodes.len()).rev() {
        let mut child_hashes = Vec::new();
        let mut child_idx = ast.nodes[i].first_child;
        while child_idx != NULL_INDEX {
            child_hashes.push(ast.nodes[child_idx as usize].subtree_hash);
            child_idx = ast.nodes[child_idx as usize].next_sibling;
        }
        let node = &ast.nodes[i];
        ast.nodes[i].subtree_hash =
            format::compute_subtree_hash(node.kind, node.identity, &child_hashes);
    }
}
```

- [ ] **Step 6: Update all test files to use Language enum**

Update `libs/nimt-core/tests/parser_test.rs` — replace all occurrences:
- `use nimt_core::format::LANG_TYPESCRIPT;` → `use nimt_core::Language;`
- `LANG_TYPESCRIPT` → `Language::TypeScript`
- `nimt_core::format::LANG_TSX` → `Language::Tsx`
- `assert_eq!(ast.language, nimt_core::format::LANG_TSX)` → `assert_eq!(ast.language, Language::Tsx.id())`

Update `libs/nimt-diff/tests/diff_test.rs` — replace all occurrences:
- `use nimt_core::format::LANG_TYPESCRIPT;` → `use nimt_core::Language;`
- `LANG_TYPESCRIPT` → `Language::TypeScript`

Update `libs/nimt-pretty/tests/render_test.rs` — replace all occurrences:
- `use nimt_core::format::LANG_TYPESCRIPT;` → `use nimt_core::Language;`
- `LANG_TYPESCRIPT` → `Language::TypeScript`
- `nimt_core::format::AstFile::new(LANG_TYPESCRIPT, ...)` → `nimt_core::format::AstFile::new(Language::TypeScript.id(), ...)`

Also update any other test files that reference `LANG_TYPESCRIPT` or `LANG_TSX` (check `format_test.rs`, `bounds_test.rs`, `hash_test.rs`).

- [ ] **Step 7: Update CLI to use Language::from_extension**

In `libs/nimt-cli/src/main.rs`:
- Remove the `detect_language` function entirely
- Replace `detect_language(&input)` calls with `nimt_core::Language::from_extension(&input)`
- Update `parse` call: `nimt_core::parser::parse(&source, language)` (no change needed since `language` is now `Language`)

- [ ] **Step 8: Update NAPI to use Language::from_str**

In `libs/nimt-napi/src/lib.rs`:
- Remove the `lang_from_str` function entirely
- Replace `lang_from_str(&language)?` with:
  ```rust
  let lang: nimt_core::Language = language.parse().map_err(|e: nimt_core::Error| {
      napi::Error::new(napi::Status::InvalidArg, e.to_string())
  })?;
  ```
- Update `parse` call: `nimt_core::parser::parse(&source, lang)`
- Update `diff` calls similarly
- Update `render_tree` call similarly

- [ ] **Step 9: Remove LANG_TYPESCRIPT and LANG_TSX constants from format.rs**

In `libs/nimt-core/src/format.rs`, remove:
```rust
pub const LANG_TYPESCRIPT: u16 = 1;
pub const LANG_TSX: u16 = 2;
```

These are now defined inside `Language::id()` and `Language::from_id()`.

- [ ] **Step 10: Run the full test suite**

Run: `cargo test --workspace`
Expected: All tests pass. Fix any remaining references to the removed constants.

- [ ] **Step 11: Commit**

```bash
git add libs/nimt-core/src/language.rs libs/nimt-core/src/lib.rs libs/nimt-core/src/parser.rs libs/nimt-core/src/format.rs libs/nimt-core/tests/language_test.rs libs/nimt-core/tests/parser_test.rs libs/nimt-diff/tests/diff_test.rs libs/nimt-pretty/tests/render_test.rs libs/nimt-cli/src/main.rs libs/nimt-napi/src/lib.rs
git commit -m "refactor: consolidate language detection into Language enum in nimt-core

Replaces duplicated detect_language (CLI) and lang_from_str (NAPI) with
a single Language enum that provides FromStr, from_extension, and from_id."
```

---

## Task 2: Absorb nimt-pretty into nimt-core

`nimt-pretty` fails the deletion test: its render function is 30 lines, and `RenderConfig` is accepted but ignored. Absorbing it into nimt-core concentrates rendering next to the data it renders, removes a crate boundary, and eliminates the unused config type.

**Files:**
- Create: `libs/nimt-core/src/render.rs`
- Modify: `libs/nimt-core/src/lib.rs`
- Modify: `libs/nimt-core/Cargo.toml` (no new deps needed — render uses no extra crates)
- Delete: `libs/nimt-pretty/` (entire crate)
- Modify: `Cargo.toml` (workspace members)
- Modify: `libs/nimt-cli/Cargo.toml`
- Modify: `libs/nimt-cli/src/main.rs`
- Modify: `libs/nimt-napi/Cargo.toml`
- Modify: `libs/nimt-napi/src/lib.rs`
- Move: `libs/nimt-pretty/tests/render_test.rs` → `libs/nimt-core/tests/render_test.rs`
- Move: `libs/nimt-pretty/tests/snapshots/` → `libs/nimt-core/tests/snapshots/` (merge with existing)

- [ ] **Step 1: Create render module in nimt-core**

Create `libs/nimt-core/src/render.rs`:

```rust
use crate::format::AstFile;

pub fn render_tree(ast: &AstFile) -> String {
    if ast.nodes.is_empty() {
        return String::new();
    }
    let mut output = String::new();
    render_node(ast, 0, 0, &mut output);
    output
}

fn render_node(ast: &AstFile, idx: u32, depth: usize, output: &mut String) {
    let Some(node) = ast.node(idx) else {
        return;
    };
    let kind = ast.kind_str(node).unwrap_or("unknown");
    let indent = "  ".repeat(depth);

    match ast.identity_str(node) {
        Some(name) => output.push_str(&format!("{indent}{kind}: {name}\n")),
        None => output.push_str(&format!("{indent}{kind}\n")),
    }

    for child_idx in ast.children(idx) {
        render_node(ast, child_idx, depth + 1, output);
    }
}
```

Note: `RenderConfig` parameter is dropped — it was never used.

- [ ] **Step 2: Export render module from nimt-core**

Update `libs/nimt-core/src/lib.rs`:

```rust
pub mod error;
pub mod format;
pub mod language;
pub mod parser;
pub mod render;

pub use error::Error;
pub use language::Language;
pub type Result<T> = std::result::Result<T, Error>;
```

- [ ] **Step 3: Move render tests into nimt-core**

Copy `libs/nimt-pretty/tests/render_test.rs` to `libs/nimt-core/tests/render_test.rs` and update imports:

```rust
use nimt_core::Language;
use nimt_core::parser::parse;
use nimt_core::render::render_tree;

#[test]
fn render_sample() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = parse(source, Language::TypeScript).unwrap();
    let output = render_tree(&ast);
    assert!(!output.is_empty());
    insta::assert_snapshot!("render_sample", output);
}

#[test]
fn render_sample_modified() {
    let source = include_str!("../../../fixtures/sample_modified.ts");
    let ast = parse(source, Language::TypeScript).unwrap();
    let output = render_tree(&ast);
    assert!(!output.is_empty());
    insta::assert_snapshot!("render_sample_modified", output);
}

#[test]
fn render_empty_ast() {
    let ast = nimt_core::format::AstFile::new(Language::TypeScript.id(), [0u8; 32]);
    let output = render_tree(&ast);
    assert!(output.is_empty());
}

#[test]
fn render_indent_depth_matches_tree_depth() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast = parse(source, Language::TypeScript).unwrap();
    let output = render_tree(&ast);

    for line in output.lines() {
        let leading_spaces = line.len() - line.trim_start().len();
        assert_eq!(leading_spaces % 2, 0, "indent not a multiple of 2: {line:?}");
    }
}

#[test]
fn render_root_has_no_indent() {
    let source = "let x = 1;";
    let ast = parse(source, Language::TypeScript).unwrap();
    let output = render_tree(&ast);
    let first_line = output.lines().next().unwrap();
    assert!(!first_line.starts_with(' '), "root should have no indent");
}
```

Copy snapshot files from `libs/nimt-pretty/tests/snapshots/` into `libs/nimt-core/tests/snapshots/`. Rename snapshot file prefixes from `render_test__` to match the new test module name (they should work as-is since snapshot names are explicit in the `assert_snapshot!` calls).

- [ ] **Step 4: Update CLI to use nimt-core::render**

In `libs/nimt-cli/src/main.rs`, update `cmd_print`:

```rust
fn cmd_print(matches: &ArgMatches) -> Result<()> {
    let input = PathBuf::from(matches.get_one::<String>("input").unwrap());
    let ast = load_ast(&input)?;
    let output = nimt_core::render::render_tree(&ast);
    print!("{output}");
    Ok(())
}
```

In `libs/nimt-cli/Cargo.toml`, remove `nimt-pretty` from dependencies:

```toml
[dependencies]
nimt-core.workspace = true
nimt-diff.workspace = true
anyhow.workspace = true
clap.workspace = true
```

- [ ] **Step 5: Update NAPI to use nimt-core::render**

In `libs/nimt-napi/src/lib.rs`, update the `render_tree` function:

```rust
#[napi]
pub fn render_tree(source: String, language: String) -> Result<String> {
    let lang: nimt_core::Language = language.parse().map_err(|e: nimt_core::Error| {
        napi::Error::new(napi::Status::InvalidArg, e.to_string())
    })?;
    let ast = nimt_core::parser::parse(&source, lang).map_err(to_napi_error)?;
    Ok(nimt_core::render::render_tree(&ast))
}
```

In `libs/nimt-napi/Cargo.toml`, remove `nimt-pretty` from dependencies:

```toml
[dependencies]
nimt-core.workspace = true
nimt-diff.workspace = true
napi.workspace = true
napi-derive.workspace = true
hex.workspace = true
```

- [ ] **Step 6: Remove nimt-pretty from workspace**

In root `Cargo.toml`, remove `"libs/nimt-pretty"` from workspace members and remove the `nimt-pretty` workspace dependency:

```toml
[workspace]
resolver = "2"
members = [
    "libs/nimt-core",
    "libs/nimt-diff",
    "libs/nimt-cli",
    "libs/nimt-bench",
    "libs/nimt-napi",
]
```

Remove `nimt-pretty = { path = "libs/nimt-pretty" }` from `[workspace.dependencies]`.

Also remove unused workspace deps that were only used by nimt-pretty: `toml` (check if used elsewhere first — it's in workspace deps but may not be used by other crates).

- [ ] **Step 7: Delete the nimt-pretty directory**

```bash
rm -rf libs/nimt-pretty
```

- [ ] **Step 8: Run the full test suite**

Run: `cargo test --workspace`
Expected: All tests pass. The render tests now run under nimt-core. Update insta snapshots if needed: `cargo insta review`.

- [ ] **Step 9: Commit**

```bash
git add -A
git commit -m "refactor: absorb nimt-pretty into nimt-core render module

nimt-pretty was a shallow module — 30 lines of rendering with an unused
RenderConfig parameter. Merging it into nimt-core as a render module
concentrates rendering next to the data it operates on."
```

---

## Task 3: Centralize Error Codes

Error classification is currently split: nimt-core defines the error enum, NAPI maps variants to string codes and embeds them in the message as `[CODE] msg`, and Elysia regex-extracts the code back out. A wording change in Rust silently breaks error classification in the UI. This task adds an `error_code()` method to `nimt_core::Error` as the single source of truth, and defines the error code contract explicitly.

**Files:**
- Modify: `libs/nimt-core/src/error.rs`
- Modify: `libs/nimt-napi/src/lib.rs`
- Modify: `ui/server/index.ts`
- Modify: `ui/src/types/nimt.ts`
- Create: `libs/nimt-core/tests/error_test.rs`

- [ ] **Step 1: Write test for error_code method**

Create `libs/nimt-core/tests/error_test.rs`:

```rust
use nimt_core::Error;

#[test]
fn parse_error_code() {
    let err = Error::Parse("bad syntax".into());
    assert_eq!(err.error_code(), "PARSE_ERROR");
}

#[test]
fn invalid_format_error_code() {
    let err = Error::InvalidFormat("bad magic".into());
    assert_eq!(err.error_code(), "INVALID_FORMAT");
}

#[test]
fn unsupported_language_error_code() {
    let err = Error::UnsupportedLanguage("python".into());
    assert_eq!(err.error_code(), "UNSUPPORTED_LANGUAGE");
}

#[test]
fn validation_error_code() {
    let err = Error::Validation("out of bounds".into());
    assert_eq!(err.error_code(), "VALIDATION_ERROR");
}

#[test]
fn io_error_code() {
    let err = Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, "missing"));
    assert_eq!(err.error_code(), "IO_ERROR");
}
```

- [ ] **Step 2: Run tests to confirm they fail**

Run: `cargo test -p nimt-core --test error_test 2>&1 | head -10`
Expected: Compilation error — `error_code()` method does not exist.

- [ ] **Step 3: Add error_code method to Error**

Update `libs/nimt-core/src/error.rs`:

```rust
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("parse error: {0}")]
    Parse(String),

    #[error("invalid .ast file: {0}")]
    InvalidFormat(String),

    #[error("unsupported language: {0}")]
    UnsupportedLanguage(String),

    #[error("validation error: {0}")]
    Validation(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl Error {
    pub fn error_code(&self) -> &'static str {
        match self {
            Error::Parse(_) => "PARSE_ERROR",
            Error::InvalidFormat(_) => "INVALID_FORMAT",
            Error::UnsupportedLanguage(_) => "UNSUPPORTED_LANGUAGE",
            Error::Validation(_) => "VALIDATION_ERROR",
            Error::Io(_) => "IO_ERROR",
        }
    }

    pub fn is_server_error(&self) -> bool {
        matches!(self, Error::Io(_))
    }
}
```

- [ ] **Step 4: Run error tests to confirm they pass**

Run: `cargo test -p nimt-core --test error_test`
Expected: All 5 tests pass.

- [ ] **Step 5: Simplify NAPI to_napi_error using error_code**

In `libs/nimt-napi/src/lib.rs`, replace `to_napi_error`:

```rust
fn to_napi_error(e: nimt_core::Error) -> napi::Error {
    let code = e.error_code();
    napi::Error::new(napi::Status::GenericFailure, format!("[{code}] {e}"))
}
```

The manual match-on-variant is gone — the code string comes from the single `error_code()` source of truth.

- [ ] **Step 6: Update Elysia error handler with documented contract**

In `ui/server/index.ts`, replace the error handler:

```typescript
const ERROR_STATUS: Record<string, number> = {
  IO_ERROR: 500,
  INTERNAL_ERROR: 500,
}

const app = new Elysia()
  .onError(({ error, set }) => {
    const message = error.message
    const codeMatch = message.match(/^\[(\w+)\]\s*/)
    const code = codeMatch ? codeMatch[1] : "INTERNAL_ERROR"
    set.status = ERROR_STATUS[code] ?? 400
    return {
      error: {
        code,
        message: codeMatch ? message.slice(codeMatch[0].length) : message,
      },
    }
  })
```

- [ ] **Step 7: Add error code constants to TS types**

In `ui/src/types/nimt.ts`, add:

```typescript
export const ErrorCodes = {
  PARSE_ERROR: "PARSE_ERROR",
  INVALID_FORMAT: "INVALID_FORMAT",
  UNSUPPORTED_LANGUAGE: "UNSUPPORTED_LANGUAGE",
  VALIDATION_ERROR: "VALIDATION_ERROR",
  IO_ERROR: "IO_ERROR",
} as const

export type ErrorCode = (typeof ErrorCodes)[keyof typeof ErrorCodes]
```

Update the `ApiError` interface:

```typescript
export interface ApiError {
  error: {
    code: ErrorCode | string
    message: string
  }
}
```

- [ ] **Step 8: Run full test suite**

Run: `cargo test --workspace`
Expected: All Rust tests pass.

Run: `cd ui && bun test` (if Vitest tests exist for the API client)
Expected: UI tests pass.

- [ ] **Step 9: Commit**

```bash
git add libs/nimt-core/src/error.rs libs/nimt-core/tests/error_test.rs libs/nimt-napi/src/lib.rs ui/server/index.ts ui/src/types/nimt.ts
git commit -m "refactor: centralize error codes in nimt_core::Error::error_code()

Error code classification now lives in one place. NAPI and the Elysia
server consume it instead of independently mapping error variants."
```

---

## Task 4: Implement Edit::Update in Diff Algorithm

`Edit::Update` exists in every layer (Rust enum, NAPI serialization, TS types, DiffView rendering) but the diff algorithm never emits it. Modifications appear as delete-old + insert-new, losing the "same node, changed content" signal. This task makes the diff algorithm emit Update when two nodes match by (kind, identity) but have different subtree hashes.

**Files:**
- Modify: `libs/nimt-diff/src/diff.rs`
- Modify: `libs/nimt-diff/tests/diff_test.rs`

- [ ] **Step 1: Write tests for Update detection**

Add to `libs/nimt-diff/tests/diff_test.rs`:

```rust
#[test]
fn modifying_function_body_produces_update() {
    let old_source = "function greet() { return 'hello'; }";
    let new_source = "function greet() { return 'goodbye'; }";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    assert!(
        result.edits.iter().any(|e| matches!(
            e,
            Edit::Update { node, .. } if node.identity.as_deref() == Some("greet")
        )),
        "expected Update for greet, got: {:?}",
        result.edits
    );
}

#[test]
fn modifying_interface_field_produces_update() {
    let old_source = "interface Foo { a: number; }";
    let new_source = "interface Foo { a: string; }";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    assert!(
        result.edits.iter().any(|e| matches!(
            e,
            Edit::Update { node, .. } if node.identity.as_deref() == Some("Foo")
        )),
        "expected Update for Foo, got: {:?}",
        result.edits
    );
}

#[test]
fn update_includes_both_old_and_new_refs() {
    let old_source = "function greet() { return 'hello'; }";
    let new_source = "function greet() { return 'goodbye'; }";
    let old = parse(old_source, Language::TypeScript).unwrap();
    let new = parse(new_source, Language::TypeScript).unwrap();
    let result = diff(&old, &new);
    let update = result.edits.iter().find(|e| matches!(e, Edit::Update { .. }));
    assert!(update.is_some(), "expected at least one Update edit");
    if let Some(Edit::Update { node, old: old_ref }) = update {
        assert_eq!(node.kind, old_ref.kind);
        assert_eq!(node.identity, old_ref.identity);
    }
}

#[test]
fn unchanged_function_produces_no_update() {
    let source = "function greet() { return 'hello'; }";
    let ast = parse(source, Language::TypeScript).unwrap();
    let result = diff(&ast, &ast);
    assert!(result.edits.is_empty());
}
```

- [ ] **Step 2: Run tests to confirm they fail**

Run: `cargo test -p nimt-diff --test diff_test -- modifying 2>&1 | tail -20`
Expected: `modifying_function_body_produces_update` fails — no Update edits are produced.

- [ ] **Step 3: Implement Update detection in diff_nodes**

In `libs/nimt-diff/src/diff.rs`, modify the `diff_nodes` function. After matching nodes by (kind, identity), if their subtree hashes differ, emit an Update before recursing:

```rust
fn diff_nodes(old: &AstFile, old_idx: u32, new: &AstFile, new_idx: u32, edits: &mut Vec<Edit>) {
    let (Some(old_node), Some(new_node)) = (old.node(old_idx), new.node(new_idx)) else {
        return;
    };

    if old_node.subtree_hash == new_node.subtree_hash {
        return;
    }

    let old_children: Vec<u32> = old.children(old_idx).collect();
    let new_children: Vec<u32> = new.children(new_idx).collect();

    let mut matched_new = vec![false; new_children.len()];

    for &old_child in &old_children {
        let old_ref = node_ref(old, old_child);
        let mut found = false;

        for (j, &new_child) in new_children.iter().enumerate() {
            if matched_new[j] {
                continue;
            }
            let new_ref = node_ref(new, new_child);

            if old_ref.kind == new_ref.kind && old_ref.identity == new_ref.identity {
                matched_new[j] = true;
                found = true;

                let old_child_node = old.node(old_child).unwrap();
                let new_child_node = new.node(new_child).unwrap();
                if old_child_node.subtree_hash != new_child_node.subtree_hash {
                    edits.push(Edit::Update {
                        node: new_ref,
                        old: old_ref,
                    });
                }

                diff_nodes(old, old_child, new, new_child, edits);
                break;
            }
        }

        if !found {
            edits.push(Edit::Delete { node: old_ref });
        }
    }

    let parent_ref = node_ref(new, new_idx);
    for (j, &new_child) in new_children.iter().enumerate() {
        if !matched_new[j] {
            edits.push(Edit::Insert {
                parent: parent_ref.clone(),
                node: node_ref(new, new_child),
            });
        }
    }
}
```

- [ ] **Step 4: Run tests to confirm they pass**

Run: `cargo test -p nimt-diff --test diff_test`
Expected: All tests pass, including the new Update tests.

- [ ] **Step 5: Update the fixture diff snapshot**

The `diff_fixtures_produces_edits` test uses `insta::assert_debug_snapshot!`. The snapshot will change because Updates are now emitted alongside Insert/Delete edits.

Run: `cargo insta test -p nimt-diff --review`
Review the snapshot diff — it should show new `Update` entries for nodes that were modified between `sample.ts` and `sample_modified.ts`.
Accept with: `cargo insta accept`

- [ ] **Step 6: Run the full test suite**

Run: `cargo test --workspace`
Expected: All tests pass.

- [ ] **Step 7: Commit**

```bash
git add libs/nimt-diff/src/diff.rs libs/nimt-diff/tests/diff_test.rs libs/nimt-diff/tests/snapshots/
git commit -m "feat: emit Edit::Update when matched nodes have different subtree hashes

The diff algorithm now detects modifications: when two nodes match by
(kind, identity) but their subtree hashes differ, an Update edit is
emitted before recursing into children. This gives consumers a
high-level 'what changed' signal alongside the detailed child edits."
```

---

## Task 5: Extract Tree Reconstruction into Shared Utility

The `buildTree` function is defined inside `AstTree.tsx` as a component-local closure. Any future consumer of the flat node array (VS Code extension, another view) would duplicate it. Extracting it into a utility module gives it locality and makes it reusable.

**Files:**
- Create: `ui/src/utils/ast.ts`
- Modify: `ui/src/components/AstTree.tsx`
- Modify: `ui/src/__tests__/AstTree.test.tsx` (if it imports or tests buildTree)

- [ ] **Step 1: Create the utility module with buildTree**

Create `ui/src/utils/ast.ts`:

```typescript
import type { AstNode } from "../types/nimt"

export interface TreeNode {
  astNode: AstNode
  children: TreeNode[]
  depth: number
}

export function buildTree(nodes: AstNode[]): TreeNode[] {
  if (nodes.length === 0) return []

  const treeNodes = new Map<number, TreeNode>()
  for (const node of nodes) {
    treeNodes.set(node.index, { astNode: node, children: [], depth: 0 })
  }

  const roots: TreeNode[] = []
  for (const node of nodes) {
    const treeNode = treeNodes.get(node.index)!
    if (node.parentIndex == null) {
      roots.push(treeNode)
    } else {
      const parent = treeNodes.get(node.parentIndex)
      if (parent) {
        treeNode.depth = parent.depth + 1
        parent.children.push(treeNode)
      }
    }
  }

  return roots
}
```

- [ ] **Step 2: Write tests for buildTree**

Create `ui/src/__tests__/buildTree.test.ts`:

```typescript
import { describe, it, expect } from "vitest"
import { buildTree } from "../utils/ast"
import type { AstNode } from "../types/nimt"

function makeNode(overrides: Partial<AstNode> & { index: number; kind: string }): AstNode {
  return {
    identity: null,
    parentIndex: null,
    childIndices: [],
    spanStart: 0,
    spanEnd: 0,
    subtreeHash: "0000000000000000",
    ...overrides,
  }
}

describe("buildTree", () => {
  it("returns empty array for empty input", () => {
    expect(buildTree([])).toEqual([])
  })

  it("builds single root node", () => {
    const nodes = [makeNode({ index: 0, kind: "program" })]
    const tree = buildTree(nodes)
    expect(tree).toHaveLength(1)
    expect(tree[0].astNode.kind).toBe("program")
    expect(tree[0].depth).toBe(0)
    expect(tree[0].children).toHaveLength(0)
  })

  it("nests children under parent", () => {
    const nodes = [
      makeNode({ index: 0, kind: "program" }),
      makeNode({ index: 1, kind: "function", parentIndex: 0 }),
      makeNode({ index: 2, kind: "function", parentIndex: 0 }),
    ]
    const tree = buildTree(nodes)
    expect(tree).toHaveLength(1)
    expect(tree[0].children).toHaveLength(2)
    expect(tree[0].children[0].depth).toBe(1)
    expect(tree[0].children[1].depth).toBe(1)
  })

  it("handles deep nesting", () => {
    const nodes = [
      makeNode({ index: 0, kind: "program" }),
      makeNode({ index: 1, kind: "function", parentIndex: 0 }),
      makeNode({ index: 2, kind: "block", parentIndex: 1 }),
      makeNode({ index: 3, kind: "return", parentIndex: 2 }),
    ]
    const tree = buildTree(nodes)
    expect(tree[0].children[0].children[0].children[0].depth).toBe(3)
  })
})
```

- [ ] **Step 3: Run tests to confirm they pass**

Run: `cd ui && bunx vitest run src/__tests__/buildTree.test.ts`
Expected: All 4 tests pass.

- [ ] **Step 4: Update AstTree component to import from utility**

Replace `ui/src/components/AstTree.tsx`:

```tsx
import { useState, useMemo } from "react"
import type { AstNode } from "../types/nimt"
import { buildTree, type TreeNode } from "../utils/ast"

function TreeNodeView({ treeNode }: { treeNode: TreeNode }) {
  const [expanded, setExpanded] = useState(treeNode.depth < 3)
  const hasChildren = treeNode.children.length > 0
  const { astNode } = treeNode

  return (
    <div className="tree-node">
      <div
        className="tree-node-row"
        style={{ paddingLeft: `${treeNode.depth * 16}px` }}
      >
        <span
          className={`node-toggle ${hasChildren ? "expandable" : ""}`}
          onClick={() => hasChildren && setExpanded(!expanded)}
        >
          {hasChildren ? (expanded ? "▼" : "▶") : " "}
        </span>
        <span className="node-kind">{astNode.kind}</span>
        {astNode.identity && (
          <span className="node-identity">: {astNode.identity}</span>
        )}
      </div>
      {expanded &&
        treeNode.children.map((child) => (
          <TreeNodeView key={child.astNode.index} treeNode={child} />
        ))}
    </div>
  )
}

export function AstTree({ nodes }: { nodes: AstNode[] }) {
  const tree = useMemo(() => buildTree(nodes), [nodes])
  return (
    <div className="ast-tree">
      {tree.map((root) => (
        <TreeNodeView key={root.astNode.index} treeNode={root} />
      ))}
    </div>
  )
}
```

- [ ] **Step 5: Run the full UI test suite**

Run: `cd ui && bunx vitest run`
Expected: All tests pass — the AstTree component tests should still work since the behavior is identical.

- [ ] **Step 6: Commit**

```bash
git add ui/src/utils/ast.ts ui/src/__tests__/buildTree.test.ts ui/src/components/AstTree.tsx
git commit -m "refactor: extract buildTree into shared utils/ast module

Tree reconstruction from the flat node array is now reusable. The
AstTree component imports it rather than defining it inline."
```
