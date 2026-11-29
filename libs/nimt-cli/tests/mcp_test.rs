use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

const TS: &str = "export class Cart {\n  checkout(total: number): number {\n    return total + 1;\n  }\n}\n";

fn project() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("cart.ts"), TS).unwrap();
    d
}

#[test]
fn mcp_session_initialize_list_call() {
    let d = project();
    let mut child = Command::new(env!("CARGO_BIN_EXE_nimt"))
        .args(["mcp", "--root", d.path().to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut rpc = |msg: Value| -> Option<Value> {
        let is_request = msg.get("id").is_some();
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        is_request.then(|| {
            let mut line = String::new();
            out.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap_or_else(|e| panic!("non-JSON stdout {line:?}: {e}"))
        })
    };

    let init = rpc(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"t","version":"0"}}})).unwrap();
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["serverInfo"]["name"], "nimt");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    assert!(init["result"]["instructions"].as_str().unwrap().contains("replace_symbol"));
    assert!(rpc(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());

    assert_eq!(rpc(json!({"jsonrpc":"2.0","id":2,"method":"ping"})).unwrap()["result"], json!({}));

    let list = rpc(json!({"jsonrpc":"2.0","id":3,"method":"tools/list"})).unwrap();
    let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["outline", "symbol", "find_symbol", "context", "references", "replace_symbol", "edit_in_symbol", "apply_edits", "insert", "delete_symbol", "rename", "move_symbol", "extract_function", "history", "blame", "changes"]);
    for t in list["result"]["tools"].as_array().unwrap() {
        assert_eq!(t["inputSchema"]["type"], "object");
        assert!(t["description"].as_str().unwrap().len() > 40);
    }

    let call = rpc(json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"symbol","arguments":{"path":"cart.ts","name":"Cart.checkout"}}})).unwrap();
    assert_eq!(call["result"]["isError"], false);
    let text = call["result"]["content"][0]["text"].as_str().unwrap();
    assert!(!text.contains('\n'), "compact JSON");
    let v: Value = serde_json::from_str(text).unwrap();
    assert_eq!(v["name"], "Cart.checkout");
    assert_eq!((v["start_line"].as_u64(), v["end_line"].as_u64()), (Some(2), Some(4)));
    assert!(v["text"].as_str().unwrap().contains("return total + 1"));

    let find = rpc(json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"find_symbol","arguments":{"query":"checkout"}}})).unwrap();
    let v: Value = serde_json::from_str(find["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(v["results"][0]["path"], "cart.ts");

    let bad = rpc(json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"symbol","arguments":{"path":"../x.ts","name":"a"}}})).unwrap();
    assert_eq!(bad["result"]["isError"], true);
    let unknown = rpc(json!({"jsonrpc":"2.0","id":7,"method":"nope"})).unwrap();
    assert_eq!(unknown["error"]["code"], -32601);

    let call = |id: u64, name: &str, args: Value| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}});
    // Edit tool: dry run, refusal, then a real replace.
    let new = "checkout(total: number): number {\n  return total * 2;\n}";
    let dry = rpc(call(8, "replace_symbol", json!({"path":"cart.ts","name":"Cart.checkout","new_text":new,"dry_run":true}))).unwrap();
    assert_eq!(dry["result"]["isError"], false);
    let v: Value = serde_json::from_str(dry["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!((v["changed"].clone(), v["dry_run"].clone()), (json!(false), json!(true)));
    assert_eq!(std::fs::read_to_string(d.path().join("cart.ts")).unwrap(), TS);
    let bad = rpc(call(9, "replace_symbol", json!({"path":"cart.ts","name":"Cart.checkout","new_text":"checkout( {"}))).unwrap();
    assert_eq!(bad["result"]["isError"], true);
    assert!(bad["result"]["content"][0]["text"].as_str().unwrap().contains("refused"));
    assert_eq!(std::fs::read_to_string(d.path().join("cart.ts")).unwrap(), TS);
    let ok = rpc(call(10, "replace_symbol", json!({"path":"cart.ts","name":"Cart.checkout","new_text":new}))).unwrap();
    assert_eq!(ok["result"]["isError"], false);
    let v: Value = serde_json::from_str(ok["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!((v["changed"].clone(), v["start_line"].clone(), v["end_line"].clone()), (json!(true), json!(2), json!(4)));
    assert!(std::fs::read_to_string(d.path().join("cart.ts")).unwrap().contains("return total * 2;"));

    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[test]
fn code_cli_mirrors_tools() {
    let d = project();
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_nimt")).arg("code").args(["--root", d.path().to_str().unwrap()]).args(args).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice::<Value>(&o.stdout).unwrap()
    };
    let o = run(&["outline", ".", "--skeleton"]);
    assert_eq!(o["files"][0]["declarations"][0]["signature"], "export class Cart { … }");
    assert_eq!(run(&["symbol", "cart.ts", "checkout"])["name"], "Cart.checkout");
    assert_eq!(run(&["find", "cart"])["results"][0]["name"], "Cart");
    assert_eq!(run(&["context", "cart.ts", "3"])["chain"][1]["name"], "Cart.checkout");
    assert!(run(&["refs", "cart.ts", "total"])["references"].as_array().unwrap().len() >= 2);
    let o = Command::new(env!("CARGO_BIN_EXE_nimt")).args(["code", "--root", d.path().to_str().unwrap(), "symbol", "nope.ts", "x"]).output().unwrap();
    assert!(!o.status.success());
}

#[test]
fn code_cli_edit_tools() {
    let d = project();
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_nimt")).arg("code").args(["--root", d.path().to_str().unwrap()]).args(args).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice::<Value>(&o.stdout).unwrap()
    };
    let v = run(&["rename", "cart.ts", "Cart.checkout", "pay", "--dry-run"]);
    assert_eq!(v["changed"], false);
    assert_eq!(std::fs::read_to_string(d.path().join("cart.ts")).unwrap(), TS);
    run(&["rename", "cart.ts", "Cart.checkout", "pay"]);
    run(&["insert", "cart.ts", "--inside", "Cart", "--position", "start", "--text", "n = 1;"]);
    let t = std::fs::read_to_string(d.path().join("cart.ts")).unwrap();
    assert!(t.contains("class Cart {\n  n = 1;\n\n  pay(total"), "{t}");
    run(&["delete-symbol", "cart.ts", "Cart.pay"]);
    assert!(!std::fs::read_to_string(d.path().join("cart.ts")).unwrap().contains("pay"));
}

#[test]
fn mcp_protocol_version_responses_ignored_and_truncation_hint() {
    let d = project();
    std::fs::write(d.path().join("many.ts"), "export function a() {}\nexport function b() {}\nexport function c() {}\n").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_nimt"))
        .args(["mcp", "--root", d.path().to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let stdin = std::cell::RefCell::new(stdin);
    let send_only = |msg: Value| {
        let mut s = stdin.borrow_mut();
        writeln!(s, "{msg}").unwrap();
        s.flush().unwrap();
    };
    let mut rpc = |msg: Value| -> Value {
        send_only(msg);
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    // Unsupported (newer) version: answer with ours; supported one: echo.
    let init = rpc(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2099-01-01"}}));
    assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
    let init = rpc(json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}));
    assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
    // A client response to a server request gets no reply: the next line is the ping's.
    send_only(json!({"jsonrpc":"2.0","id":3,"result":{}}));
    send_only(json!({"jsonrpc":"2.0","id":"x","error":{"code":-1,"message":"no"}}));
    let pong = rpc(json!({"jsonrpc":"2.0","id":4,"method":"ping"}));
    assert_eq!(pong["id"], 4);
    let call = rpc(json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"outline","arguments":{"path":"many.ts","max_results":1}}}));
    let v: Value = serde_json::from_str(call["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(v["truncated"], true);
    assert!(v["hint"].as_str().unwrap().contains("narrow"));
    let huge = rpc(json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"outline","arguments":{"path":"many.ts","max_results":4000000000u64}}}));
    assert_eq!(huge["result"]["isError"], false);
}

#[test]
fn mcp_check_prints_version_and_tool_count() {
    let out = Command::new(env!("CARGO_BIN_EXE_nimt")).args(["mcp", "--check"]).output().unwrap();
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["name"], "nimt");
    assert_eq!(v["tools"], 16);
    assert!(v["version"].is_string());
}

#[test]
fn code_cli_edit_in_symbol_and_apply_edits() {
    let d = project();
    let run = |args: &[&str], stdin: Option<&str>| {
        use std::io::Write;
        let mut c = Command::new(env!("CARGO_BIN_EXE_nimt"))
            .arg("code")
            .args(["--root", d.path().to_str().unwrap()])
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(stdin.unwrap_or("").as_bytes()).unwrap();
        let o = c.wait_with_output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice::<Value>(&o.stdout).unwrap()
    };
    let v = run(&["edit-in-symbol", "cart.ts", "Cart.checkout", "total + 1", "total + 2"], None);
    assert_eq!(v["changed"], true);
    let v = run(&["apply-edits"], Some(r#"[{"op":"edit_in_symbol","path":"cart.ts","name":"Cart.checkout","old":"total + 2","new":"total + 3"}]"#));
    assert_eq!(v["changed"], true);
    assert!(std::fs::read_to_string(d.path().join("cart.ts")).unwrap().contains("total + 3"));
}
