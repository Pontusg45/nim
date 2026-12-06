//! A language server process: JSON-RPC over stdio. No gpui here; the reader
//! thread routes responses to the awaiting `oneshot` and everything else to
//! an `mpsc` channel the UI drains.

use super::framing::{encode, Decoder};
use super::nav::path_to_uri;
use futures::channel::{mpsc, oneshot};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

pub type Reply = Result<Value, RpcError>;

/// What the server sent that is not an answer to one of our requests.
#[derive(Debug)]
pub enum Incoming {
    Notification { method: String, params: Value },
    Request { id: Value, method: String, params: Value },
    /// The server's stdout closed.
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpawnError {
    NotFound(String),
    Io(String),
}

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Reply>>>>;

pub struct Client {
    out: std::sync::mpsc::Sender<Vec<u8>>,
    next_id: AtomicI64,
    pending: Pending,
    child: Mutex<Child>,
}

/// Route one decoded message.
fn route(msg: Value, pending: &Pending, tx: &mpsc::UnboundedSender<Incoming>) {
    let method = msg.get("method").and_then(Value::as_str).map(str::to_string);
    let id = msg.get("id").cloned().filter(|v| !v.is_null());
    match (method, id) {
        (Some(method), Some(id)) => {
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            let _ = tx.unbounded_send(Incoming::Request { id, method, params });
        }
        (Some(method), None) => {
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            let _ = tx.unbounded_send(Incoming::Notification { method, params });
        }
        (None, Some(id)) => {
            let Some(id) = id.as_i64() else { return };
            let waiter = pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
            if let Some(w) = waiter {
                let reply = match msg.get("error") {
                    Some(e) => Err(RpcError {
                        code: e.get("code").and_then(Value::as_i64).unwrap_or(0),
                        message: e.get("message").and_then(Value::as_str).unwrap_or("").to_string(),
                    }),
                    None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = w.send(reply);
            }
        }
        (None, None) => {}
    }
}

/// Find `program` on PATH, else ask a login shell (a GUI app's PATH is
/// short).
pub fn find_program(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        return Path::new(program).is_file().then(|| PathBuf::from(program));
    }
    if let Some(paths) = std::env::var_os("PATH") {
        if let Some(p) = std::env::split_paths(&paths).map(|d| d.join(program)).find(|p| p.is_file()) {
            return Some(p);
        }
    }
    // A login shell can hang on a broken profile: give it a few seconds.
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    let mut child = Command::new(shell)
        .arg("-lc")
        .arg(format!("command -v {program}"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let deadline = Instant::now() + LOOKUP_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let out = reader.join().ok()?;
    let line = out.lines().last()?.trim().to_string();
    (status.success() && line.starts_with('/')).then(|| PathBuf::from(line))
}

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

impl Client {
    /// Start `command` (program plus arguments, whitespace separated) in `cwd`.
    pub fn spawn(command: &str, cwd: &Path) -> Result<(Client, mpsc::UnboundedReceiver<Incoming>), SpawnError> {
        let mut parts = command.split_whitespace();
        let program = parts.next().ok_or_else(|| SpawnError::NotFound(command.to_string()))?;
        let path = find_program(program).ok_or_else(|| SpawnError::NotFound(program.to_string()))?;
        let mut child = Command::new(&path)
            .args(parts)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| SpawnError::Io(format!("{}: {e}", path.display())))?;
        let mut stdin = child.stdin.take().ok_or_else(|| SpawnError::Io("no stdin".into()))?;
        let mut stdout = child.stdout.take().ok_or_else(|| SpawnError::Io("no stdout".into()))?;
        let pending: Pending = Arc::default();
        let (tx, rx) = mpsc::unbounded();

        let (out, out_rx) = std::sync::mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            while let Ok(bytes) = out_rx.recv() {
                if stdin.write_all(&bytes).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        let pending2 = pending.clone();
        std::thread::spawn(move || {
            let mut dec = Decoder::new();
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                match stdout.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        dec.feed(&buf[..n]);
                        loop {
                            match dec.next_message() {
                                Ok(Some(m)) => route(m, &pending2, &tx),
                                Ok(None) => break,
                                Err(e) => eprintln!("nimt-editor: lsp: bad frame: {e:?}"),
                            }
                        }
                    }
                }
            }
            pending2.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
            let _ = tx.unbounded_send(Incoming::Closed);
        });
        Ok((Client { out, next_id: AtomicI64::new(1), pending, child: Mutex::new(child) }, rx))
    }

    fn send(&self, msg: Value) {
        let _ = self.out.send(encode(&msg));
    }

    /// Send a request; the receiver resolves with the reply (or is cancelled
    /// when the server goes away).
    pub fn request(&self, method: &str, params: Value) -> oneshot::Receiver<Reply> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, tx);
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        rx
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    /// Answer a request the server made.
    pub fn respond(&self, id: Value, result: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    pub fn respond_error(&self, id: Value, code: i64, message: &str) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
    }

    /// `shutdown` then `exit`, waiting at most `timeout`; kills the process
    /// if it lingers.
    pub fn shutdown_blocking(&self, timeout: Duration) {
        let mut rx = self.request("shutdown", Value::Null);
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            match rx.try_recv() {
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                _ => break,
            }
        }
        self.notify("exit", Value::Null);
        let mut child = self.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while Instant::now() < deadline + Duration::from_millis(500) {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Client {
    /// Kill the process now (no `shutdown` handshake).
    pub fn kill(&self) {
        if let Ok(mut c) = self.child.lock() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Ok(mut c) = self.child.lock() {
            if matches!(c.try_wait(), Ok(None)) {
                let _ = c.kill();
            }
        }
    }
}

/// `initialize` parameters for a client rooted at `root`.
pub fn initialize_params(root: &Path) -> Value {
    let uri = path_to_uri(root);
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    json!({
        "processId": std::process::id(),
        "clientInfo": {"name": "nimt-editor"},
        "rootUri": uri,
        "workspaceFolders": [{"uri": uri, "name": name}],
        "capabilities": {
            "general": {"positionEncodings": ["utf-8", "utf-16"]},
            "textDocument": {
                "synchronization": {"dynamicRegistration": false, "didSave": true},
                "publishDiagnostics": {"relatedInformation": false},
                "hover": {"contentFormat": ["plaintext", "markdown"]},
                "definition": {"linkSupport": true},
                "completion": {
                    "completionItem": {"snippetSupport": false, "insertReplaceSupport": false},
                },
            },
        },
    })
}

/// A tiny pure-Rust fake server would need a process; the routing is the
/// part worth unit testing.
#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    #[test]
    fn routes_responses_requests_and_notifications() {
        let pending: Pending = Arc::default();
        let (tx, mut rx) = mpsc::unbounded();
        let (a, mut a_rx) = oneshot::channel();
        let (b, mut b_rx) = oneshot::channel();
        pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(1, a);
        pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(2, b);
        route(json!({"jsonrpc": "2.0", "id": 1, "result": {"ok": true}}), &pending, &tx);
        route(json!({"jsonrpc": "2.0", "id": 2, "error": {"code": -32601, "message": "nope"}}), &pending, &tx);
        route(json!({"jsonrpc": "2.0", "id": 9, "result": 1}), &pending, &tx); // unknown: ignored
        route(json!({"jsonrpc": "2.0", "method": "window/logMessage", "params": {"x": 1}}), &pending, &tx);
        route(json!({"jsonrpc": "2.0", "id": "srv-1", "method": "client/registerCapability", "params": []}), &pending, &tx);
        assert_eq!(a_rx.try_recv().unwrap().unwrap().unwrap(), json!({"ok": true}));
        assert_eq!(b_rx.try_recv().unwrap().unwrap().unwrap_err(), RpcError { code: -32601, message: "nope".into() });
        drop(tx);
        let got: Vec<Incoming> = futures::executor::block_on(rx.by_ref().collect());
        assert_eq!(got.len(), 2);
        assert!(matches!(&got[0], Incoming::Notification { method, .. } if method == "window/logMessage"));
        assert!(matches!(&got[1], Incoming::Request { id, .. } if id == "srv-1"));
    }

    #[test]
    fn missing_server_is_not_found() {
        let err = Client::spawn("definitely-not-a-real-language-server --stdio", Path::new("/tmp")).err().unwrap();
        assert!(matches!(err, SpawnError::NotFound(_)));
    }

    #[test]
    fn init_params_offer_both_encodings() {
        let p = initialize_params(Path::new("/w/proj"));
        assert_eq!(p["rootUri"], "file:///w/proj");
        assert_eq!(p["capabilities"]["general"]["positionEncodings"], json!(["utf-8", "utf-16"]));
    }
}
