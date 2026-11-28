//! The editor-wide language server manager (a gpui entity): one server per
//! (workspace root, command), open documents, diagnostics.

use super::client::{initialize_params, Client, Incoming, Reply, SpawnError};
use super::diag::{parse_publish, Diagnostic};
use super::nav::{path_to_uri, uri_to_path};
use super::pos::Encoding;
use super::sync::{completion_triggers, full_params, incremental_params, ChangeEvent, SyncCaps, SyncKind};
use crate::settings;
use futures::channel::oneshot;
use futures::StreamExt;
use gpui::{App, AppContext, Context, Entity, EntityId, EventEmitter, Global};
use nimt_core::Language;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspStatus {
    Starting,
    Ready,
    /// The program is not installed.
    Missing(String),
    Failed(String),
}

impl LspStatus {
    /// Status bar text; `label` is the language key (`ts`, `rs`).
    pub fn text(&self, label: &str) -> String {
        match self {
            LspStatus::Starting => format!("{label}: language server starting"),
            LspStatus::Ready => format!("{label}: language server"),
            LspStatus::Missing(_) => format!("{label}: language server not found"),
            LspStatus::Failed(why) => format!("{label}: language server failed ({why})"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspEvent {
    Diagnostics(PathBuf),
    Status,
}

/// (settings key, LSP languageId)
pub fn language_ids(lang: Language) -> (&'static str, &'static str) {
    match lang {
        Language::TypeScript => ("ts", "typescript"),
        Language::Tsx => ("tsx", "typescriptreact"),
        Language::Rust => ("rs", "rust"),
    }
}

/// How the view changed a document since the last sync.
pub enum Edit {
    Incremental(Vec<ChangeEvent>),
    /// Undo, reload, ...: resend everything.
    Full,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct ServerKey {
    root: PathBuf,
    command: String,
}

#[derive(Clone)]
struct Ready {
    client: Arc<Client>,
    enc: Encoding,
    sync: SyncCaps,
    triggers: Vec<char>,
}

enum State {
    Starting,
    Ready(Ready),
    Missing(String),
    Failed(String),
}

struct Doc {
    server: ServerKey,
    label: &'static str,
    language_id: &'static str,
    uri: String,
    version: i32,
    opened: bool,
    /// Latest text while the server is still starting.
    pending_text: Option<String>,
    last_view: EntityId,
    views: usize,
}

#[derive(Default)]
pub struct LspManager {
    servers: HashMap<ServerKey, State>,
    docs: HashMap<PathBuf, Doc>,
    diags: HashMap<PathBuf, Vec<Diagnostic>>,
}

impl EventEmitter<LspEvent> for LspManager {}

struct GlobalLsp(Entity<LspManager>);
impl Global for GlobalLsp {}

/// The process-wide manager.
pub fn manager(cx: &mut App) -> Entity<LspManager> {
    if let Some(g) = cx.try_global::<GlobalLsp>() {
        return g.0.clone();
    }
    let e = cx.new(|_| LspManager::default());
    cx.set_global(GlobalLsp(e.clone()));
    e
}

/// `shutdown` / `exit` every server (called when the app quits).
pub fn shutdown_all(cx: &mut App) {
    if let Some(g) = cx.try_global::<GlobalLsp>() {
        let e = g.0.clone();
        e.update(cx, |m, _| m.shutdown());
    }
}

/// Canonical absolute path (the manager's document key).
pub fn doc_key(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().map(|d| d.join(path)).unwrap_or_else(|_| path.to_path_buf())
        }
    })
}

impl LspManager {
    fn ready_for(&self, path: &Path) -> Option<(&Doc, &Ready)> {
        let doc = self.docs.get(path)?;
        match self.servers.get(&doc.server)? {
            State::Ready(r) => Some((doc, r)),
            _ => None,
        }
    }

    /// Register an open document and start its server if needed. `path` is
    /// canonical (`doc_key`). Does nothing when no server is configured.
    pub fn attach(&mut self, path: &Path, lang: Language, root: &Path, view: EntityId, text: String, cx: &mut Context<Self>) {
        let (label, language_id) = language_ids(lang);
        let Some(command) = settings::current().lsp.get(label).cloned() else { return };
        let key = ServerKey { root: root.to_path_buf(), command };
        if let Some(d) = self.docs.get_mut(path) {
            d.views += 1;
            return;
        }
        let doc = Doc {
            server: key.clone(),
            label,
            language_id,
            uri: path_to_uri(path),
            version: 1,
            opened: false,
            pending_text: Some(text),
            last_view: view,
            views: 1,
        };
        self.docs.insert(path.to_path_buf(), doc);
        if !self.servers.contains_key(&key) {
            self.start(key.clone(), cx);
        }
        let ready = match self.servers.get(&key) {
            Some(State::Ready(r)) => Some(r.clone()),
            _ => None,
        };
        if let Some(r) = ready {
            self.open_doc(path, &r);
        }
    }

    fn open_doc(&mut self, path: &Path, r: &Ready) {
        let Some(d) = self.docs.get_mut(path) else { return };
        if d.opened {
            return;
        }
        let Some(text) = d.pending_text.take() else { return };
        d.opened = true;
        r.client.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": d.uri, "languageId": d.language_id, "version": d.version, "text": text}}),
        );
    }

    fn start(&mut self, key: ServerKey, cx: &mut Context<Self>) {
        self.servers.insert(key.clone(), State::Starting);
        let (command, root) = (key.command.clone(), key.root.clone());
        cx.spawn(async move |this, cx| {
            let (c2, r2) = (command.clone(), root.clone());
            let spawned = cx.background_executor().spawn(async move { Client::spawn(&c2, &r2) }).await;
            let fail = |state: State| {
                let key = key.clone();
                move |m: &mut LspManager, cx: &mut Context<LspManager>| {
                    m.servers.insert(key, state);
                    cx.emit(LspEvent::Status);
                    cx.notify();
                }
            };
            match spawned {
                Err(SpawnError::NotFound(p)) => {
                    eprintln!("nimt-editor: lsp: `{p}` not found; language features off");
                    let _ = this.update(cx, fail(State::Missing(p)));
                }
                Err(SpawnError::Io(e)) => {
                    eprintln!("nimt-editor: lsp: cannot start `{command}`: {e}");
                    let _ = this.update(cx, fail(State::Failed(e)));
                }
                Ok((client, mut rx)) => {
                    eprintln!("nimt-editor: lsp: started `{command}` in {}", root.display());
                    let client = Arc::new(client);
                    let init = client.request("initialize", initialize_params(&root));
                    let (key2, this2, client2) = (key.clone(), this.clone(), client.clone());
                    cx.spawn(async move |cx| {
                        while let Some(msg) = rx.next().await {
                            let (k, c) = (key2.clone(), client2.clone());
                            if this2.update(cx, |m, cx| m.on_incoming(&k, &c, msg, cx)).is_err() {
                                break;
                            }
                        }
                    })
                    .detach();
                    match init.await {
                        Ok(Ok(result)) => {
                            let caps = result.get("capabilities").cloned().unwrap_or(Value::Null);
                            let ready = Ready {
                                client: client.clone(),
                                enc: Encoding::from_capabilities(&caps),
                                sync: SyncCaps::from_capabilities(&caps),
                                triggers: completion_triggers(&caps),
                            };
                            client.notify("initialized", json!({}));
                            let _ = this.update(cx, |m, cx| {
                                eprintln!("nimt-editor: lsp: `{}` ready ({:?}, {:?})", key.command, ready.enc, ready.sync.kind);
                                m.servers.insert(key.clone(), State::Ready(ready.clone()));
                                let paths: Vec<PathBuf> =
                                    m.docs.iter().filter(|(_, d)| d.server == key).map(|(p, _)| p.clone()).collect();
                                for p in paths {
                                    m.open_doc(&p, &ready);
                                }
                                cx.emit(LspEvent::Status);
                                cx.notify();
                            });
                        }
                        other => {
                            let why = match other {
                                Ok(Err(e)) => e.message,
                                _ => "exited".to_string(),
                            };
                            eprintln!("nimt-editor: lsp: initialize failed: {why}");
                            let _ = this.update(cx, fail(State::Failed(why)));
                        }
                    }
                }
            }
        })
        .detach();
    }

    fn on_incoming(&mut self, key: &ServerKey, client: &Client, msg: Incoming, cx: &mut Context<Self>) {
        match msg {
            Incoming::Notification { method, params } => {
                if method == "textDocument/publishDiagnostics" {
                    let Some((uri, ds)) = parse_publish(&params) else { return };
                    let Some(path) = uri_to_path(&uri) else { return };
                    let path = if self.docs.contains_key(&path) { path } else { doc_key(&path) };
                    if ds.is_empty() {
                        self.diags.remove(&path);
                    } else {
                        self.diags.insert(path.clone(), ds);
                    }
                    cx.emit(LspEvent::Diagnostics(path));
                    cx.notify();
                }
            }
            Incoming::Request { id, method, params } => {
                // Nothing is configured or registered client-side: answer
                // every server request with an empty result.
                let result = match method.as_str() {
                    "workspace/configuration" => {
                        let n = params.get("items").and_then(Value::as_array).map_or(0, Vec::len);
                        Value::Array(vec![Value::Null; n])
                    }
                    _ => Value::Null,
                };
                client.respond(id, result);
            }
            Incoming::Closed => {
                if matches!(self.servers.get(key), Some(State::Ready(_)) | Some(State::Starting)) {
                    eprintln!("nimt-editor: lsp: `{}` exited", key.command);
                    self.servers.insert(key.clone(), State::Failed("exited".into()));
                    for d in self.docs.values_mut().filter(|d| &d.server == key) {
                        d.opened = false;
                    }
                    cx.emit(LspEvent::Status);
                    cx.notify();
                }
            }
        }
    }

    pub fn status(&self, path: &Path) -> Option<(&'static str, LspStatus)> {
        let d = self.docs.get(path)?;
        let st = match self.servers.get(&d.server)? {
            State::Starting => LspStatus::Starting,
            State::Ready(_) => LspStatus::Ready,
            State::Missing(m) => LspStatus::Missing(m.clone()),
            State::Failed(f) => LspStatus::Failed(f.clone()),
        };
        Some((d.label, st))
    }

    pub fn encoding(&self, path: &Path) -> Encoding {
        self.ready_for(path).map_or(Encoding::Utf16, |(_, r)| r.enc)
    }

    pub fn triggers(&self, path: &Path) -> Vec<char> {
        self.ready_for(path).map(|(_, r)| r.triggers.clone()).unwrap_or_default()
    }

    pub fn diagnostics(&self, path: &Path) -> &[Diagnostic] {
        self.diags.get(path).map_or(&[], Vec::as_slice)
    }

    /// The document changed. `text` is only called when the whole text is
    /// needed (full sync, another view's edits, or while starting).
    pub fn change(&mut self, path: &Path, view: EntityId, edit: Edit, text: impl FnOnce() -> String) {
        let Some(doc) = self.docs.get_mut(path) else { return };
        let ready = match self.servers.get(&doc.server) {
            Some(State::Ready(r)) if doc.opened => r.clone(),
            Some(State::Starting) | Some(State::Ready(_)) => {
                doc.pending_text = Some(text());
                doc.last_view = view;
                return;
            }
            _ => return,
        };
        doc.version += 1;
        let resync = !matches!(edit, Edit::Incremental(_)) || doc.last_view != view;
        doc.last_view = view;
        let changes = match (ready.sync.kind, edit) {
            (SyncKind::None, _) => return,
            (SyncKind::Incremental, Edit::Incremental(c)) if !resync => incremental_params(&c, ready.enc),
            _ => full_params(&text()),
        };
        ready.client.notify(
            "textDocument/didChange",
            json!({"textDocument": {"uri": doc.uri, "version": doc.version}, "contentChanges": changes}),
        );
    }

    pub fn did_save(&mut self, path: &Path, text: impl FnOnce() -> String) {
        let Some((doc, r)) = self.ready_for(path) else { return };
        if !doc.opened || !r.sync.save {
            return;
        }
        r.client.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": doc.uri}, "text": text()}),
        );
    }

    /// A view of `path` went away; the last one closes the document.
    pub fn detach(&mut self, path: &Path) {
        let Some(d) = self.docs.get_mut(path) else { return };
        d.views = d.views.saturating_sub(1);
        if d.views > 0 {
            return;
        }
        let d = self.docs.remove(path).unwrap();
        self.diags.remove(path);
        if let Some(State::Ready(r)) = self.servers.get(&d.server) {
            if d.opened {
                r.client.notify("textDocument/didClose", json!({"textDocument": {"uri": d.uri}}));
            }
        }
    }

    /// Send a request about `path`; `None` when its server is not ready.
    pub fn request(&self, path: &Path, method: &str, params: Value) -> Option<(oneshot::Receiver<Reply>, Encoding)> {
        let (doc, r) = self.ready_for(path)?;
        doc.opened.then(|| (r.client.request(method, params), r.enc))
    }

    pub fn uri(&self, path: &Path) -> Option<String> {
        self.docs.get(path).map(|d| d.uri.clone())
    }

    pub fn shutdown(&mut self) {
        for (key, state) in self.servers.drain() {
            if let State::Ready(r) = state {
                eprintln!("nimt-editor: lsp: shutting down `{}`", key.command);
                r.client.shutdown_blocking(Duration::from_millis(1500));
            }
        }
        self.docs.clear();
    }
}
