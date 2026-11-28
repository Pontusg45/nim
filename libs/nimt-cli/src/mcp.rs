//! `nimt mcp` (MCP server over stdio) and `nimt code` (the same tools as JSON CLI).

use std::io::{BufRead, Write};
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use clap::{Arg, ArgAction, ArgMatches, Command};
use nimt_code::tools::{self, RefTarget, Root, SymbolIndex};
use serde_json::{json, Value};

const PROTOCOL: &str = "2024-11-05";

pub fn mcp_command() -> Command {
    Command::new("mcp")
        .about("Run the nimt code-intelligence MCP server on stdio (newline-delimited JSON-RPC)")
        .arg(Arg::new("root").long("root").help("Project root (default: nimt repo root or working directory)"))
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
}

/// Tool descriptors for `tools/list`.
fn tool_list() -> Value {
    json!([
        {
            "name": "outline",
            "description": "Declaration tree (classes, functions, methods, structs, impls, ...) of a TypeScript/TSX/Rust file or of every such file under a directory, with start/end lines. Prefer this over reading a file or running ls/grep when you need to learn what a file or module contains. Set skeleton=true to also get each declaration's signature with bodies elided (`{ … }`): a compact API overview of a whole directory.",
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
    ])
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

fn to_json<T: serde::Serialize>(r: Result<T, String>) -> Result<Value> {
    Ok(serde_json::to_value(r.map_err(|e| anyhow!(e))?)?)
}

/// Run one tool; the same entry point serves MCP and the CLI.
fn call_tool(root: &Root, index: &mut SymbolIndex, name: &str, a: &Value) -> Result<Value> {
    match name {
        "outline" => to_json(tools::outline(
            root,
            get_str(a, "path")?,
            a.get("skeleton").and_then(Value::as_bool).unwrap_or(false),
            get_usize(a, "max_results")?.unwrap_or(200),
        )),
        "symbol" => to_json(tools::symbol(root, get_str(a, "path")?, get_str(a, "name")?, get_usize(a, "max_lines")?.unwrap_or(200))),
        "find_symbol" => Ok(serde_json::to_value(index.find(get_str(a, "query")?, get_usize(a, "max_results")?.unwrap_or(20)))?),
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
            to_json(tools::references(root, get_str(a, "path")?, target, get_usize(a, "max_results")?.unwrap_or(100)))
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
    let reply = |result: Value| id.clone().map(|id| json!({"jsonrpc": "2.0", "id": id, "result": result}));
    let error = |code: i64, message: String| id.clone().map(|id| json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
    if id.is_none() {
        return None; // notifications (notifications/initialized, cancelled, ...) get no reply
    }
    match method {
        "initialize" => {
            let asked = msg.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL);
            reply(json!({
                "protocolVersion": if asked >= PROTOCOL { asked } else { PROTOCOL },
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "nimt", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Declaration-level code navigation for TypeScript, TSX and Rust. Prefer outline/symbol/find_symbol/context/references over reading whole files."
            }))
        }
        "ping" => reply(json!({})),
        "tools/list" => reply(json!({"tools": tool_list()})),
        "tools/call" => {
            let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
            if !tool_list().as_array().unwrap().iter().any(|t| t["name"] == name) {
                return error(-32602, format!("unknown tool `{name}`"));
            }
            let args = msg.pointer("/params/arguments").cloned().unwrap_or_else(|| json!({}));
            let (text, is_error) = match call_tool(root, index, name, &args) {
                Ok(v) => (v.to_string(), false),
                Err(e) => (e.to_string(), true),
            };
            reply(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
        }
        other => error(-32601, format!("method not found: {other}")),
    }
}

pub fn run_mcp(m: &ArgMatches) -> Result<()> {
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
    for key in ["path", "name", "query"] {
        if let Ok(Some(v)) = sub.try_get_one::<String>(key) {
            a.insert(key.into(), json!(v));
        }
    }
    for key in ["line", "col", "max_lines"] {
        if let Ok(Some(v)) = sub.try_get_one::<usize>(key) {
            a.insert(key.into(), json!(v));
        }
    }
    if let Ok(Some(v)) = sub.try_get_one::<usize>("max") {
        a.insert("max_results".into(), json!(v));
    }
    if let Ok(Some(true)) = sub.try_get_one::<bool>("skeleton").map(|v| v.copied()) {
        a.insert("skeleton".into(), json!(true));
    }
    let tool = match tool {
        "find" => "find_symbol",
        "refs" => "references",
        t => t,
    };
    let v = call_tool(&root, &mut index, tool, &Value::Object(a))?;
    let pretty = m.get_flag("pretty");
    println!("{}", if pretty { serde_json::to_string_pretty(&v)? } else { v.to_string() });
    Ok(())
}
