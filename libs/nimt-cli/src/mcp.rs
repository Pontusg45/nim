//! `nimt mcp` (MCP server over stdio) and `nimt code` (the same tools as JSON CLI).

use std::io::{BufRead, Write};
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use clap::{Arg, ArgAction, ArgMatches, Command};
use nimt_code::edit;
use nimt_code::history;
use nimt_code::tools::{self, RefTarget, Root, SymbolIndex};
use serde_json::{json, Value};

/// Protocol versions this server implements (latest first).
const SUPPORTED: &[&str] = &["2024-11-05"];
const PROTOCOL: &str = SUPPORTED[0];
/// Hard ceilings for the size arguments, and for one response's text.
const MAX_RESULTS: usize = 2000;
const MAX_LINES: usize = 2000;
const MAX_ENTRIES: usize = 200;
const MAX_RESPONSE_BYTES: usize = 200_000;

pub fn mcp_command() -> Command {
    Command::new("mcp")
        .about("Run the nimt code-intelligence MCP server on stdio (newline-delimited JSON-RPC)")
        .arg(Arg::new("root").long("root").help("Project root (default: nimt repo root or working directory)"))
        .arg(
            Arg::new("check")
                .long("check")
                .action(clap::ArgAction::SetTrue)
                .help("Print the version and tool count as JSON and exit (troubleshooting)"),
        )
}

pub fn code_command() -> Command {
    let max = |help: &'static str| Arg::new("max").short('n').long("max").value_parser(clap::value_parser!(usize)).help(help);
    Command::new("code")
        .about("Declaration-level code tools; prints JSON (same tools as `nimt mcp`)")
        .subcommand_required(true)
        .arg(Arg::new("root").long("root").global(true).help("Project root"))
        .arg(Arg::new("pretty").long("pretty").global(true).action(ArgAction::SetTrue).help("Pretty-print JSON"))
        .subcommand(
            Command::new("outline")
                .about("Declarations of a file or directory")
                .arg(Arg::new("path").required(true))
                .arg(Arg::new("skeleton").long("skeleton").action(ArgAction::SetTrue).help("Include signatures, bodies elided"))
                .arg(max("Maximum declarations")),
        )
        .subcommand(
            Command::new("symbol")
                .about("Source of one declaration by dotted name")
                .arg(Arg::new("path").required(true))
                .arg(Arg::new("name").required(true))
                .arg(Arg::new("max_lines").long("max-lines").value_parser(clap::value_parser!(usize))),
        )
        .subcommand(
            Command::new("find")
                .about("Find declarations by fuzzy name")
                .arg(Arg::new("query").required(true))
                .arg(max("Maximum results")),
        )
        .subcommand(
            Command::new("context")
                .about("Declarations and statement enclosing a line")
                .arg(Arg::new("path").required(true))
                .arg(Arg::new("line").required(true).value_parser(clap::value_parser!(usize))),
        )
        .subcommand(
            Command::new("refs")
                .about("References to an identifier")
                .arg(Arg::new("path").required(true))
                .arg(Arg::new("name").help("Identifier or dotted declaration name"))
                .arg(Arg::new("line").long("line").value_parser(clap::value_parser!(usize)))
                .arg(Arg::new("col").long("col").value_parser(clap::value_parser!(usize)))
                .arg(max("Maximum results")),
        )
        .subcommand(
            Command::new("history")
                .about("Changes that touched a declaration (nimt repo only)")
                .arg(Arg::new("path").required(true))
                .arg(Arg::new("name").required(true))
                .arg(max("Maximum changes")),
        )
        .subcommand(
            Command::new("blame")
                .about("Per-line last-changing commit for a declaration or line range (nimt repo only)")
                .arg(Arg::new("path").required(true))
                .arg(Arg::new("name").long("name"))
                .arg(Arg::new("start_line").long("start").value_parser(clap::value_parser!(usize)))
                .arg(Arg::new("end_line").long("end").value_parser(clap::value_parser!(usize))),
        )
        .subcommand(
            Command::new("changes")
                .about("Structural summary of working copy vs HEAD (nimt repo only)")
                .arg(Arg::new("path")),
        )
        .subcommand(
            Command::new("replace-symbol")
                .about("Replace a declaration (its full span incl. doc comment/attributes)")
                .arg(Arg::new("path").required(true))
                .arg(Arg::new("name").required(true))
                .arg(text_arg("new_text"))
                .arg(stdin_arg())
                .arg(dry()),
        )
        .subcommand(
            Command::new("edit-in-symbol")
                .about("Replace an exact substring inside one declaration (default for small changes)")
                .arg(Arg::new("path").required(true))
                .arg(Arg::new("name").required(true))
                .arg(Arg::new("old").required(true))
                .arg(Arg::new("new").required(true))
                .arg(Arg::new("occurrence").long("occurrence").value_parser(clap::value_parser!(usize)))
                .arg(dry()),
        )
        .subcommand(
            Command::new("apply-edits")
                .about("Apply a JSON array of edit ops atomically (from --edits JSON or stdin)")
                .arg(Arg::new("edits").long("edits").help("JSON array of {op, ...} objects (default: read stdin)"))
                .arg(dry()),
        )
        .subcommand(
            Command::new("insert")
                .about("Insert text after/before/inside a declaration")
                .arg(Arg::new("path").required(true))
                .arg(text_arg("text"))
                .arg(stdin_arg())
                .arg(Arg::new("after").long("after").conflicts_with_all(["before", "inside"]))
                .arg(Arg::new("before").long("before").conflicts_with("inside"))
                .arg(Arg::new("inside").long("inside"))
                .arg(Arg::new("contains").long("contains").help("With --after/--before NAME: anchor on the first statement containing this text (or use NAME:LINE)"))
                .arg(Arg::new("position").long("position").value_parser(["start", "end"]))
                .arg(dry()),
        )
        .subcommand(
            Command::new("delete-symbol")
                .about("Delete a declaration with its doc comment")
                .arg(Arg::new("path").required(true))
                .arg(Arg::new("name").required(true))
                .arg(dry()),
        )
        .subcommand(
            Command::new("rename")
                .about("Scope-aware in-file rename; reports other-file textual matches")
                .arg(Arg::new("path").required(true))
                .arg(Arg::new("name").required(true))
                .arg(Arg::new("new_name").required(true))
                .arg(dry()),
        )
        .subcommand(
            Command::new("move-symbol")
                .about("Move a declaration within a file (--after) or to another file")
                .arg(Arg::new("path").required(true))
                .arg(Arg::new("name").required(true))
                .arg(Arg::new("to_path").long("to"))
                .arg(Arg::new("after").long("after"))
                .arg(dry()),
        )
        .subcommand(
            Command::new("extract-function")
                .about("Extract whole statements in a line range into a new function")
                .arg(Arg::new("path").required(true))
                .arg(Arg::new("start_line").required(true).value_parser(clap::value_parser!(usize)))
                .arg(Arg::new("end_line").required(true).value_parser(clap::value_parser!(usize)))
                .arg(Arg::new("name").required(true))
                .arg(dry()),
        )
}

fn dry() -> Arg {
    Arg::new("dry_run").long("dry-run").action(ArgAction::SetTrue).help("Compute and show the result without writing")
}

fn text_arg(id: &'static str) -> Arg {
    Arg::new(id).long("text").help("Text to write (or --stdin)")
}

fn stdin_arg() -> Arg {
    Arg::new("stdin").long("stdin").action(ArgAction::SetTrue).help("Read the text from stdin")
}

const EDIT_NOTE: &str = " Prefer this over rewriting the whole file: it edits just this declaration, refuses (file untouched) if the result would not parse, and returns a compact diff plus the declaration's new line range. Set dry_run=true to preview.";

fn edit_tools() -> Vec<Value> {
    let dry = json!({"type": "boolean", "description": "Compute and return the result without writing (default false)"});
    let path = json!({"type": "string", "description": "File, relative to the project root"});
    let name = json!({"type": "string", "description": "Qualified dotted name, e.g. Cart.checkout; `name#LINE` picks among same-named declarations (a Rust struct and its impl)"});
    let d = |s: &str| format!("{s}{EDIT_NOTE}");
    vec![
        json!({
            "name": "replace_symbol",
            "description": d("Replace one declaration with new_text. The replaced range is the declaration's FULL span: its doc comments, attributes and `export` prefix are part of it, so include them in new_text if they should stay. Indentation is adapted to the declaration's position."),
            "inputSchema": {"type": "object", "properties": {"path": path, "name": name, "new_text": {"type": "string", "description": "Complete replacement declaration, incl. doc comment/attributes"}, "dry_run": dry}, "required": ["path", "name", "new_text"]}
        }),
        json!({
            "name": "edit_in_symbol",
            "description": d("DEFAULT for small changes: replace the exact substring `old` with `new` inside one declaration's span (whitespace must match the source; copy it from `symbol`). Errors if `old` is missing, or if it occurs more than once without `occurrence` (the error lists each match's line; occurrence is 1-based). Prefer this over replace_symbol, which needs the whole declaration."),
            "inputSchema": {"type": "object", "properties": {"path": path, "name": name, "old": {"type": "string", "description": "Exact text to replace, found within the declaration"}, "new": {"type": "string", "description": "Replacement text"}, "occurrence": {"type": "integer", "description": "1-based match to replace when `old` occurs several times"}, "dry_run": dry}, "required": ["path", "name", "old", "new"]}
        }),
        json!({
            "name": "apply_edits",
            "description": d("Apply several edits across one or more files as one atomic batch. Ops run in order on in-memory text (names are re-resolved after each op, so later ops see earlier results); each touched file is validated once at the end, then all files are written together. If any op fails or a file would get new syntax errors, NOTHING is written and the error names the op. Returns one combined diff. Each edit is an object with `op` = replace_symbol | edit_in_symbol | insert | delete_symbol | rename | move_symbol plus that tool's arguments (path, name, ...)."),
            "inputSchema": {"type": "object", "properties": {
                "edits": {"type": "array", "minItems": 1, "description": "Operations in order", "items": {"type": "object", "properties": {
                    "op": {"type": "string", "enum": ["replace_symbol", "edit_in_symbol", "insert", "delete_symbol", "rename", "move_symbol"]},
                    "path": path, "name": name,
                    "new_text": {"type": "string", "description": "replace_symbol"},
                    "old": {"type": "string", "description": "edit_in_symbol"}, "new": {"type": "string", "description": "edit_in_symbol"}, "occurrence": {"type": "integer", "description": "edit_in_symbol"},
                    "text": {"type": "string", "description": "insert"}, "after": {"type": "string", "description": "insert / move_symbol"}, "before": {"type": "string", "description": "insert"},
                    "inside": {"type": "string", "description": "insert"}, "contains": {"type": "string", "description": "insert"}, "position": {"type": "string", "enum": ["start", "end"], "description": "insert"},
                    "new_name": {"type": "string", "description": "rename"}, "to_path": {"type": "string", "description": "move_symbol"},
                    "update_imports": {"type": "boolean", "description": "move_symbol (default true)"}},
                    "required": ["op", "path"]}},
                "dry_run": dry}, "required": ["edits"]}
        }),
        json!({
            "name": "insert",
            "description": d("Insert a declaration or statement: exactly one of `after`, `before`, or `inside` (into a class/impl/function body, at `position` end (default) or start). `after`/`before` take a declaration name (`Cart.checkout`) or, to anchor on a statement, `Cart.checkout:LINE` (the statement on that line inside it) or a plain name plus `contains` (the first statement inside it containing that text). Indentation and blank-line conventions of the surroundings are matched; text needs no indentation."),
            "inputSchema": {"type": "object", "properties": {
                "path": path, "text": {"type": "string", "description": "Text to insert (one or more declarations/statements)"},
                "after": {"type": "string", "description": "Declaration name, or `name:LINE` to insert after the statement on that line inside the declaration"},
                "before": {"type": "string", "description": "Declaration name, or `name:LINE` to insert before the statement on that line inside the declaration"},
                "contains": {"type": "string", "description": "With after/before and a plain name: anchor on the first statement inside that declaration containing this text"},
                "inside": name,
                "position": {"type": "string", "enum": ["start", "end"], "description": "With `inside`: where in the body (default end)"},
                "dry_run": dry}, "required": ["path", "text"]}
        }),
        json!({
            "name": "delete_symbol",
            "description": d("Delete a declaration together with its doc comment, removing whole lines."),
            "inputSchema": {"type": "object", "properties": {"path": path, "name": name, "dry_run": dry}, "required": ["path", "name"]}
        }),
        json!({
            "name": "rename",
            "description": d("Scope-aware rename of a declaration within its file (shadowed same-named locals are untouched). Same-named identifiers in OTHER files are returned in `textual_matches` and are NOT changed: review and edit them yourself."),
            "inputSchema": {"type": "object", "properties": {"path": path, "name": name, "new_name": {"type": "string"}, "dry_run": dry}, "required": ["path", "name", "new_name"]}
        }),
        json!({
            "name": "move_symbol",
            "description": d("Move a declaration with its doc comment: within the file behind another declaration (`after`), or to `to_path` (after `after`, else appended; created if missing). In a nimt repo the move is recorded so the next commit keeps the declaration's history. Imports are updated (TS `import`/`export … from`, Rust `use` paths, copied imports of the moved code; listed in `imports_updated`) unless `update_imports` is false."),
            "inputSchema": {"type": "object", "properties": {"path": path, "name": name, "to_path": {"type": "string", "description": "Destination file (same language)"}, "after": name, "update_imports": {"type": "boolean", "description": "Rewrite imports / use paths of importers, source and destination (default true)"}, "dry_run": dry}, "required": ["path", "name"]}
        }),
        json!({
            "name": "extract_function",
            "description": d("Extract the statements fully covered by lines start_line..end_line into a new function `name`, replacing them with a call (parameters and return value inferred)."),
            "inputSchema": {"type": "object", "properties": {"path": path, "start_line": {"type": "integer"}, "end_line": {"type": "integer"}, "name": {"type": "string", "description": "New function name"}, "dry_run": dry}, "required": ["path", "start_line", "end_line", "name"]}
        }),
    ]
}

const HIST_NOTE: &str = " Only works inside a nimt repository (otherwise returns an error: use git).";

fn history_tools() -> Vec<Value> {
    let path = json!({"type": "string", "description": "File, relative to the project root"});
    vec![
        json!({
            "name": "history",
            "description": format!("Which commits changed one declaration, newest first: hash, author, date, message and short structural edit lines (`~ return_statement`, `R old → new`, `+ …`). Follows the declaration across renames and moves. Use it to answer why/when a function changed; prefer it over git log -L.{HIST_NOTE}"),
            "inputSchema": {"type": "object", "properties": {
                "path": path,
                "name": {"type": "string", "description": "Qualified dotted name, e.g. Cart.checkout, or `:LINE` for the innermost declaration at a line"},
                "max_entries": {"type": "integer", "description": "Maximum changes returned (default 20)"}},
                "required": ["path", "name"]}
        }),
        json!({
            "name": "blame",
            "description": format!("Per-line blame of the committed (HEAD) version: for each line, the change, author and date that last touched its declaration. Limit it with `name` (a declaration) or `start_line`+`end_line`; with neither, the whole file.{HIST_NOTE}"),
            "inputSchema": {"type": "object", "properties": {
                "path": path,
                "name": {"type": "string", "description": "Qualified dotted name of the declaration to blame"},
                "start_line": {"type": "integer", "description": "First line (1-based), with end_line"},
                "end_line": {"type": "integer", "description": "Last line, inclusive"}},
                "required": ["path"]}
        }),
        json!({
            "name": "changes",
            "description": format!("Structural summary of uncommitted work: per changed file, the declaration-level edits of the working copy vs HEAD. Use it to review what you or the user changed so far.{HIST_NOTE}"),
            "inputSchema": {"type": "object", "properties": {
                "path": {"type": "string", "description": "Limit to this file or directory (default: everything)"}}}
        }),
    ]
}

/// Tool descriptors for `tools/list`.
fn tool_names() -> &'static std::collections::HashSet<String> {
    static NAMES: std::sync::OnceLock<std::collections::HashSet<String>> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        tool_list()
            .as_array()
            .map(|a| a.iter().filter_map(|t| t["name"].as_str().map(String::from)).collect())
            .unwrap_or_default()
    })
}

fn tool_list() -> Value {
    let mut tools = json!([
        {
            "name": "outline",
            "description": "Declaration tree (classes, functions, methods, structs, impls, ...) of a TypeScript/TSX/JavaScript/JSX/Rust file or of every such file under a directory, with start/end lines. Prefer this over reading a file or running ls/grep when you need to learn what a file or module contains. Set skeleton=true to also get each declaration's signature with bodies elided (`{ … }`): a compact API overview of a whole directory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File or directory, relative to the project root"},
                    "skeleton": {"type": "boolean", "description": "Include signatures with bodies elided (default false)"},
                    "max_results": {"type": "integer", "description": "Maximum declarations returned (default 200)"}
                },
                "required": ["path"]
            }
        },
        {
            "name": "symbol",
            "description": "Source text of ONE declaration (with its doc comments and attributes), addressed by qualified dotted name such as `Cart.checkout`. Prefer this over reading the whole file when you know what you want to inspect or edit. If the name is ambiguous (e.g. a Rust struct and its impl) it returns `candidates` instead; retry with a more specific name or use outline for the line range.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File, relative to the project root"},
                    "name": {"type": "string", "description": "Qualified dotted name, e.g. Cart.checkout; a unique suffix such as checkout also works"},
                    "max_lines": {"type": "integer", "description": "Truncate the text after this many lines (default 200)"}
                },
                "required": ["path", "name"]
            }
        },
        {
            "name": "find_symbol",
            "description": "Fuzzy search for declarations by name across the whole project, ranked best first, returning qualified name, kind, path and line. Prefer this over grep when you know (part of) a function, class or method name but not where it lives. Follow with symbol to read it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Name or abbreviation, e.g. checkout or CartCo"},
                    "max_results": {"type": "integer", "description": "Maximum results (default 20)"}
                },
                "required": ["query"]
            }
        },
        {
            "name": "context",
            "description": "What encloses a line: the chain of enclosing declarations (outermost first) and the text of the innermost statement. Use it to interpret a stack trace line, compiler error location or grep hit without reading the surrounding file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File, relative to the project root"},
                    "line": {"type": "integer", "description": "1-based line number"}
                },
                "required": ["path", "line"]
            }
        },
        {
            "name": "references",
            "description": "Find uses of an identifier. Sites in the given file are scope-aware (`exact: true`: a shadowed local with the same name is not reported); matches in other files are plain identifier-text matches (`exact: false`) that may include unrelated same-named symbols, comments and strings. Prefer this over grep for locating call sites. Give either `name` or `line` + `col`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File containing the identifier or its declaration"},
                    "name": {"type": "string", "description": "Identifier or dotted declaration name, e.g. Cart.checkout"},
                    "line": {"type": "integer", "description": "1-based line of an occurrence (with col)"},
                    "col": {"type": "integer", "description": "1-based column (bytes) of an occurrence"},
                    "max_results": {"type": "integer", "description": "Maximum sites returned (default 100)"}
                },
                "required": ["path"]
            }
        }
    ]);
    tools.as_array_mut().unwrap().extend(edit_tools());
    tools.as_array_mut().unwrap().extend(history_tools());
    tools
}

fn get_str<'a>(a: &'a Value, k: &str) -> Result<&'a str> {
    a.get(k).and_then(Value::as_str).ok_or_else(|| anyhow!("missing string argument `{k}`"))
}

fn get_usize(a: &Value, k: &str) -> Result<Option<usize>> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(|n| Some(n as usize)).ok_or_else(|| anyhow!("argument `{k}` must be a non-negative integer")),
    }
}

fn dry_run(a: &Value) -> bool {
    a.get("dry_run").and_then(Value::as_bool).unwrap_or(false)
}

fn to_json<T: serde::Serialize>(r: Result<T, String>) -> Result<Value> {
    Ok(serde_json::to_value(r.map_err(|e| anyhow!(e))?)?)
}

/// Cap one response's text at a char boundary, with a note.
fn cap_text(mut text: String) -> String {
    if text.len() > MAX_RESPONSE_BYTES {
        let mut n = MAX_RESPONSE_BYTES;
        while !text.is_char_boundary(n) {
            n -= 1;
        }
        text.truncate(n);
        text.push_str("\n[truncated: response exceeded 200 KB; narrow the query (a more specific path, name or smaller range)]");
    }
    text
}

/// Run one tool; the same entry point serves MCP and the CLI.
fn call_tool(root: &Root, index: &mut SymbolIndex, name: &str, a: &Value) -> Result<Value> {
    let mut v = call_tool_inner(root, index, name, a)?;
    if v.get("truncated").and_then(Value::as_bool) == Some(true) {
        v["hint"] = json!("results were truncated: narrow the query (a more specific path or name) rather than raising the limit");
    }
    Ok(v)
}

fn call_tool_inner(root: &Root, index: &mut SymbolIndex, name: &str, a: &Value) -> Result<Value> {
    match name {
        "outline" => to_json(tools::outline(
            root,
            get_str(a, "path")?,
            a.get("skeleton").and_then(Value::as_bool).unwrap_or(false),
            get_usize(a, "max_results")?.unwrap_or(200).min(MAX_RESULTS),
        )),
        "symbol" => to_json(tools::symbol(root, get_str(a, "path")?, get_str(a, "name")?, get_usize(a, "max_lines")?.unwrap_or(200).min(MAX_LINES))),
        "find_symbol" => Ok(serde_json::to_value(index.find(get_str(a, "query")?, get_usize(a, "max_results")?.unwrap_or(20).min(MAX_RESULTS)))?),
        "context" => {
            let line = get_usize(a, "line")?.ok_or_else(|| anyhow!("missing integer argument `line`"))?;
            to_json(tools::context(root, get_str(a, "path")?, line))
        }
        "references" => {
            let target = match (a.get("name").and_then(Value::as_str), get_usize(a, "line")?, get_usize(a, "col")?) {
                (Some(n), _, _) => RefTarget::Name(n.to_string()),
                (None, Some(l), Some(c)) => RefTarget::Pos(l, c),
                _ => return Err(anyhow!("give `name`, or `line` and `col`")),
            };
            to_json(tools::references(root, get_str(a, "path")?, target, get_usize(a, "max_results")?.unwrap_or(100).min(MAX_RESULTS)))
        }
        "history" => to_json(history::history(root, get_str(a, "path")?, get_str(a, "name")?, get_usize(a, "max_entries")?.unwrap_or(20).min(MAX_ENTRIES))),
        "blame" => {
            let range = match (get_usize(a, "start_line")?, get_usize(a, "end_line")?) {
                (Some(s), Some(e)) => Some((s, e)),
                (None, None) => None,
                _ => return Err(anyhow!("give both `start_line` and `end_line`")),
            };
            to_json(history::blame(root, get_str(a, "path")?, a.get("name").and_then(Value::as_str), range))
        }
        "changes" => to_json(history::changes(root, a.get("path").and_then(Value::as_str))),
        "replace_symbol" => {
            to_json(edit::replace_symbol(root, get_str(a, "path")?, get_str(a, "name")?, get_str(a, "new_text")?, dry_run(a)))
        }
        "insert" => {
            let end = match a.get("position").and_then(Value::as_str) {
                None | Some("end") => true,
                Some("start") => false,
                Some(o) => return Err(anyhow!("position must be \"start\" or \"end\", got `{o}`")),
            };
            let s = |k: &str| a.get(k).and_then(Value::as_str);
            let at = edit::insert_at(s("after"), s("before"), s("inside"), s("contains"), end).map_err(|e| anyhow!(e))?;
            to_json(edit::insert(root, get_str(a, "path")?, get_str(a, "text")?, at, dry_run(a)))
        }
        "edit_in_symbol" => to_json(edit::edit_in_symbol(
            root,
            get_str(a, "path")?,
            get_str(a, "name")?,
            get_str(a, "old")?,
            get_str(a, "new")?,
            get_usize(a, "occurrence")?,
            dry_run(a),
        )),
        "apply_edits" => {
            let ops: Vec<edit::Op> = serde_json::from_value(a.get("edits").cloned().ok_or_else(|| anyhow!("missing argument `edits`"))?)
                .map_err(|e| anyhow!("invalid `edits`: {e}"))?;
            to_json(edit::apply_edits(root, &ops, dry_run(a)))
        }
        "delete_symbol" => to_json(edit::delete_symbol(root, get_str(a, "path")?, get_str(a, "name")?, dry_run(a))),
        "rename" => to_json(edit::rename(root, get_str(a, "path")?, get_str(a, "name")?, get_str(a, "new_name")?, dry_run(a))),
        "move_symbol" => to_json(edit::move_symbol(
            root,
            get_str(a, "path")?,
            get_str(a, "name")?,
            a.get("to_path").and_then(Value::as_str),
            a.get("after").and_then(Value::as_str),
            a.get("update_imports").and_then(Value::as_bool).unwrap_or(true),
            dry_run(a),
        )),
        "extract_function" => {
            let line = |k: &str| get_usize(a, k)?.ok_or_else(|| anyhow!("missing integer argument `{k}`"));
            to_json(edit::extract_function(root, get_str(a, "path")?, line("start_line")?, line("end_line")?, get_str(a, "name")?, dry_run(a)))
        }
        other => Err(anyhow!("unknown tool `{other}`")),
    }
}

fn root_arg(m: &ArgMatches) -> Result<Root> {
    let dir = m.get_one::<String>("root").map(PathBuf::from);
    Root::detect(dir.as_deref()).map_err(|e| anyhow!(e))
}

/// Handle one JSON-RPC message; `None` for notifications.
fn handle(root: &Root, index: &mut SymbolIndex, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    // Responses to server-initiated requests (id + result/error, no method): ignore.
    if method.is_empty() && id.is_some() && (msg.get("result").is_some() || msg.get("error").is_some()) {
        return None;
    }
    let reply = |result: Value| id.clone().map(|id| json!({"jsonrpc": "2.0", "id": id, "result": result}));
    let error = |code: i64, message: String| id.clone().map(|id| json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
    if id.is_none() {
        return None; // notifications (notifications/initialized, cancelled, ...) get no reply
    }
    match method {
        "initialize" => {
            index.warm();
            let asked = msg.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL);
            reply(json!({
                "protocolVersion": SUPPORTED.iter().copied().find(|v| *v == asked).unwrap_or(PROTOCOL),
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "nimt", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS
            }))
        }
        "ping" => reply(json!({})),
        "tools/list" => reply(json!({"tools": tool_list()})),
        "tools/call" => {
            let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
            if !tool_names().contains(name) {
                return error(-32602, format!("unknown tool `{name}`"));
            }
            let args = msg.pointer("/params/arguments").cloned().unwrap_or_else(|| json!({}));
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call_tool(root, index, name, &args)));
            let (text, is_error) = match caught {
                Ok(Ok(v)) => (v.to_string(), false),
                Ok(Err(e)) => (e.to_string(), true),
                Err(p) => {
                    let msg = p
                        .downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| p.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "unknown panic".into());
                    // The index may be half-updated; drop cached state.
                    *index = SymbolIndex::new(root.clone());
                    (format!("internal error in `{name}`: {msg}"), true)
                }
            };
            let text = cap_text(text);
            reply(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
        }
        other => error(-32601, format!("method not found: {other}")),
    }
}

const INSTRUCTIONS: &str = "nimt: declaration-level tools for TypeScript, TSX, JavaScript/JSX and Rust. \
1. Use outline (skeleton=true) and symbol to read code instead of whole files; find_symbol when you only know part of a name; context/references for stack traces and call sites. \
2. Change code with edit_in_symbol (small changes), apply_edits (several edits, atomic), replace_symbol/insert/delete_symbol/rename/move_symbol/extract_function rather than rewriting files; they refuse edits that would not parse. Use dry_run=true to preview. \
3. Names are dotted (Cart.checkout); on a miss the error lists close names; name#LINE disambiguates. \
4. In a nimt repository, history/blame explain why code changed and changes lists uncommitted declaration-level edits.";

pub fn run_mcp(m: &ArgMatches) -> Result<()> {
    if m.get_flag("check") {
        let n = tool_list().as_array().map_or(0, |a| a.len());
        println!("{}", json!({"name": "nimt", "version": env!("CARGO_PKG_VERSION"), "tools": n}));
        return Ok(());
    }
    let root = root_arg(m)?;
    let mut index = SymbolIndex::new(root.clone());
    eprintln!("nimt mcp: serving {}", root.dir().display());
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(_)) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": "batches are not supported"}})),
            Ok(msg) => handle(&root, &mut index, &msg),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {e}")}})),
        };
        if let Some(r) = resp {
            writeln!(out, "{r}")?;
            out.flush()?;
        }
    }
    Ok(())
}

pub fn run_code(m: &ArgMatches) -> Result<()> {
    let root = root_arg(m)?;
    let mut index = SymbolIndex::new(root.clone());
    let (tool, sub) = m.subcommand().expect("required");
    let mut a = serde_json::Map::new();
    for key in ["path", "name", "query", "new_name", "to_path", "after", "before", "inside", "position", "text", "new_text", "contains", "old", "new"] {
        if let Ok(Some(v)) = sub.try_get_one::<String>(key) {
            a.insert(key.into(), json!(v));
        }
    }
    for key in ["line", "col", "max_lines", "start_line", "end_line", "occurrence"] {
        if let Ok(Some(v)) = sub.try_get_one::<usize>(key) {
            a.insert(key.into(), json!(v));
        }
    }
    if let Ok(Some(v)) = sub.try_get_one::<usize>("max") {
        a.insert(if tool == "history" { "max_entries" } else { "max_results" }.into(), json!(v));
    }
    if let Ok(Some(true)) = sub.try_get_one::<bool>("skeleton").map(|v| v.copied()) {
        a.insert("skeleton".into(), json!(true));
    }
    for key in ["dry_run"] {
        if let Ok(Some(true)) = sub.try_get_one::<bool>(key).map(|v| v.copied()) {
            a.insert(key.into(), json!(true));
        }
    }
    if tool == "apply-edits" {
        let s = match sub.get_one::<String>("edits") {
            Some(s) => s.clone(),
            None => {
                let mut s = String::new();
                std::io::Read::read_to_string(&mut std::io::stdin(), &mut s)?;
                s
            }
        };
        a.insert("edits".into(), serde_json::from_str(&s).map_err(|e| anyhow!("invalid edits JSON: {e}"))?);
    }
    if let Ok(Some(true)) = sub.try_get_one::<bool>("stdin").map(|v| v.copied()) {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s)?;
        a.insert(if tool == "replace-symbol" { "new_text" } else { "text" }.into(), json!(s));
    }
    let tool = match tool {
        "find" => "find_symbol",
        "refs" => "references",
        t => &t.replace('-', "_"),
    };
    let v = call_tool(&root, &mut index, tool, &Value::Object(a))?;
    let pretty = m.get_flag("pretty");
    println!("{}", if pretty { serde_json::to_string_pretty(&v)? } else { v.to_string() });
    Ok(())
}
