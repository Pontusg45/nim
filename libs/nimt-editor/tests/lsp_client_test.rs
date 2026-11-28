//! Client round trips against a scripted fake server (needs `python3`) and
//! against rust-analyzer (skipped unless it actually runs).

use futures::channel::mpsc::UnboundedReceiver;
use futures::channel::oneshot::Receiver;
use nimt_editor::lsp::client::{initialize_params, Client, Incoming, Reply};
use nimt_editor::lsp::completion;
use nimt_editor::lsp::diag::{self, Severity};
use nimt_editor::lsp::nav::{self, path_to_uri};
use nimt_editor::lsp::pos::{Encoding, LineIndex};
use nimt_editor::lsp::sync::{ChangeEvent, Pt, SyncCaps, SyncKind};
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Session {
    client: Client,
    rx: UnboundedReceiver<Incoming>,
    enc: Encoding,
    caps: Value,
}

fn wait_reply(mut r: Receiver<Reply>, secs: u64) -> Value {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        match r.try_recv() {
            Ok(Some(reply)) => return reply.expect("rpc error"),
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => panic!("server went away"),
        }
    }
    panic!("no reply in {secs}s");
}

impl Session {
    fn start(command: &str, root: &Path, init_secs: u64) -> Session {
        let (client, rx) = Client::spawn(command, root).expect("spawn");
        let result = wait_reply(client.request("initialize", initialize_params(root)), init_secs);
        client.notify("initialized", json!({}));
        let caps = result["capabilities"].clone();
        Session { client, rx, enc: Encoding::from_capabilities(&caps), caps }
    }

    fn open(&self, path: &Path, lang: &str, text: &str) {
        self.client.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": path_to_uri(path), "languageId": lang, "version": 1, "text": text}}),
        );
    }

    /// Drain messages (answering the server's requests) until `pick` returns
    /// `Some` or the time is up.
    fn wait_for<T>(&mut self, secs: u64, mut pick: impl FnMut(&str, &Value) -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < deadline {
            match self.rx.try_recv() {
                Ok(Incoming::Notification { method, params }) => {
                    if let Some(t) = pick(&method, &params) {
                        return Some(t);
                    }
                }
                Ok(Incoming::Request { id, .. }) => self.client.respond(id, Value::Null),
                Ok(Incoming::Closed) => return None,
                Err(e) if e.is_closed() => return None,
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        None
    }

    fn diagnostics_for(&mut self, path: &Path, secs: u64, want: impl Fn(&[diag::Diagnostic]) -> bool) -> Option<Vec<diag::Diagnostic>> {
        let uri = path_to_uri(path);
        self.wait_for(secs, |m, p| {
            if m != "textDocument/publishDiagnostics" {
                return None;
            }
            let (u, _, ds) = diag::parse_publish(p)?;
            (u == uri && want(&ds)).then_some(ds)
        })
    }

    fn position(&self, text: &str, offset: usize) -> Value {
        let (line, character) = LineIndex::new(text).position(offset, self.enc);
        json!({"line": line, "character": character})
    }
}

fn python3() -> bool {
    Command::new("python3").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

#[test]
fn fake_server_round_trip() {
    if !python3() {
        eprintln!("skipped: python3 not available");
        return;
    }
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_lsp.py");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = root.join("a.rs");
    let text = "fn target() {}\nlet é = target(); // ERROR\n";
    let mut s = Session::start(&format!("python3 {}", fixture.display()), &root, 20);
    assert_eq!(s.enc, Encoding::Utf8);
    assert_eq!(SyncCaps::from_capabilities(&s.caps).kind, SyncKind::Incremental);
    s.open(&file, "rust", text);

    // Diagnostics arrive and map onto the right bytes.
    let ds = s.diagnostics_for(&file, 20, |d| !d.is_empty()).expect("diagnostics");
    let marks = diag::to_marks(&ds, text, s.enc);
    assert_eq!(marks.len(), 1);
    assert_eq!(&text[marks[0].range.clone()], "ERROR");
    assert_eq!(marks[0].severity, Severity::Error);

    // Definition of `target` at its call site.
    let call = text.rfind("target").unwrap();
    let params = json!({"textDocument": {"uri": path_to_uri(&file)}, "position": s.position(text, call + 1)});
    let locs = nav::parse_locations(&wait_reply(s.client.request("textDocument/definition", params.clone()), 10));
    assert_eq!(locs.len(), 1);
    assert_eq!((locs[0].path.clone(), locs[0].line, locs[0].character), (file.clone(), 0, 3));

    // Hover and completion.
    let hover = nav::hover_text(&wait_reply(s.client.request("textDocument/hover", params.clone()), 10));
    assert_eq!(hover.as_deref(), Some("hover:target"));
    let items = completion::parse_response(&wait_reply(s.client.request("textDocument/completion", params), 10));
    let hits: Vec<&str> = completion::filter(&items, "al", 10).iter().map(|&i| items[i].label.as_str()).collect();
    assert_eq!(hits, vec!["alpha", "alpine"]);
    assert_eq!(items[2].insert, "beta()");

    // An incremental edit built like the view builds it (multi-byte line):
    // replace `ERROR` with `ok`; the diagnostic goes away.
    let from = text.find("ERROR").unwrap();
    let pt = |off: usize| {
        let line = text[..off].matches('\n').count();
        Pt::new(line, &text[text[..off].rfind('\n').map_or(0, |i| i + 1)..off])
    };
    let change = ChangeEvent { start: pt(from), end: pt(from + 5), text: "ok".into() };
    s.client.notify(
        "textDocument/didChange",
        json!({"textDocument": {"uri": path_to_uri(&file), "version": 2}, "contentChanges": [change.json(s.enc)]}),
    );
    assert!(s.diagnostics_for(&file, 20, |d| d.is_empty()).is_some(), "diagnostics cleared");

    s.client.shutdown_blocking(Duration::from_secs(5));
}

/// A rust-analyzer that actually runs (the rustup shim may exist without
/// the component).
fn rust_analyzer_works() -> bool {
    let out = Command::new("rust-analyzer").arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output();
    out.is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).starts_with("rust-analyzer"))
}

#[test]
fn rust_analyzer_diagnostics_and_definition() {
    if !rust_analyzer_works() {
        eprintln!("skipped: rust-analyzer is not installed (or not runnable)");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"tiny\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    let text = "fn helper() -> i32 {\n    1\n}\n\nfn main() {\n    let x: i32 = \"text\";\n    helper();\n}\n";
    let file = root.join("src/main.rs");
    std::fs::write(&file, text).unwrap();

    let mut s = Session::start("rust-analyzer", &root, 60);
    s.open(&file, "rust", text);
    let ds = s.diagnostics_for(&file, 60, |d| d.iter().any(|d| d.severity == Severity::Error)).expect("an error diagnostic within 60 s");
    let marks = diag::to_marks(&ds, text, s.enc);
    assert!(marks.iter().any(|m| m.severity == Severity::Error && text[m.range.clone()].contains("text")), "{marks:?}");

    let call = text.rfind("helper").unwrap();
    let params = json!({"textDocument": {"uri": path_to_uri(&file)}, "position": s.position(text, call + 2)});
    // The first requests can race workspace loading: retry briefly.
    let mut locs = Vec::new();
    for _ in 0..20 {
        locs = nav::parse_locations(&wait_reply(s.client.request("textDocument/definition", params.clone()), 30));
        if !locs.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    assert_eq!(locs.len(), 1, "{locs:?}");
    assert_eq!(locs[0].path.canonicalize().unwrap(), file);
    assert_eq!(locs[0].line, 0);
    s.client.shutdown_blocking(Duration::from_secs(10));
}
