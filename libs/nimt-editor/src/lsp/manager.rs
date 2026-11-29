//! The editor-wide language server manager (a gpui entity): one server per
//! (workspace root, command), open documents, diagnostics.

use super::client::{initialize_params, Client, Incoming, Reply, SpawnError};
use super::diag::{is_stale, parse_publish, Diagnostic};
use super::nav::{path_to_uri, uri_to_path};
use super::pos::Encoding;
use super::sync::{completion_triggers, full_params, incremental_params, ChangeEvent, SyncCaps, SyncKind};
use crate::settings;
use futures::channel::oneshot;
use futures::StreamExt;
use gpui::{App, AppContext, Context, Entity, EntityId, EventEmitter, Global};
use nimt_core::Language;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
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
    /// The document's owner view changed: the new owner resends the text.
    Resync(PathBuf),
    /// Server commands changed: every linked view attaches again.
    SettingsChanged,
}

/// The views showing one document, in attach order; the first owns the
/// server-side document (sends changes), the others only show diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owners<T: PartialEq + Copy> {
    ids: Vec<T>,
}

impl<T: PartialEq + Copy> Owners<T> {
    pub fn new(first: T) -> Self {
        Owners { ids: vec![first] }
    }
    pub fn add(&mut self, id: T) {
        if !self.ids.contains(&id) {
            self.ids.push(id);
        }
    }
    pub fn owner(&self) -> Option<T> {
        self.ids.first().copied()
    }
    pub fn is_owner(&self, id: T) -> bool {
        self.owner() == Some(id)
    }
    /// Remove `id`; true when the owner changed (and someone is left).
    pub fn remove(&mut self, id: T) -> bool {
        let was_owner = self.is_owner(id);
        self.ids.retain(|x| *x != id);
        was_owner && !self.ids.is_empty()
    }
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
}

/// (settings key, LSP languageId)
pub fn language_ids(lang: Language) -> (&'static str, &'static str) {
    match lang {
        Language::TypeScript => ("ts", "typescript"),
        Language::Tsx => ("tsx", "typescriptreact"),
        Language::JavaScript => ("js", "javascript"),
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
    /// The process, once spawned (so it can be killed while initializing).
    Starting(Option<Arc<Client>>),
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
    views: Owners<EntityId>,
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
        e.update(cx, |m, _| m.shutdown(SHUTDOWN_BOUND));
    }
}

/// Overall time quit may wait for all servers together.
const SHUTDOWN_BOUND: Duration = Duration::from_secs(2);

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
            d.views.add(view);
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
            views: Owners::new(view),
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
        self.servers.insert(key.clone(), State::Starting(None));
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
                    // Dropped meanwhile (settings change, quit): stop it.
                    let wanted = this
                        .update(cx, |m, _| match m.servers.get_mut(&key) {
                            Some(State::Starting(slot)) => {
                                *slot = Some(client.clone());
                                true
                            }
                            _ => false,
                        })
                        .unwrap_or(false);
                    if !wanted {
                        client.kill();
                        return;
                    }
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
                                if !matches!(m.servers.get(&key), Some(State::Starting(_))) {
                                    client.kill();
                                    return;
                                }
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
                            client.kill();
                            let _ = this.update(cx, |m, cx| {
                                if matches!(m.servers.get(&key), Some(State::Starting(_))) {
                                    fail(State::Failed(why))(m, cx);
                                }
                            });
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
                    let Some((uri, version, ds)) = parse_publish(&params) else { return };
                    let Some(path) = uri_to_path(&uri) else { return };
                    let path = if self.docs.contains_key(&path) { path } else { doc_key(&path) };
                    // Computed for an older text than the server has now.
                    if self.docs.get(&path).is_some_and(|d| is_stale(version, d.version)) {
                        return;
                    }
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
                if matches!(self.servers.get(key), Some(State::Ready(_)) | Some(State::Starting(_))) {
                    eprintln!("nimt-editor: lsp: `{}` exited", key.command);
                    self.servers.insert(key.clone(), State::Failed("exited".into()));
                    let mut cleared = Vec::new();
                    for (p, d) in self.docs.iter_mut().filter(|(_, d)| &d.server == key) {
                        d.opened = false;
                        cleared.push(p.clone());
                    }
                    for p in cleared {
                        if self.diags.remove(&p).is_some() {
                            cx.emit(LspEvent::Diagnostics(p));
                        }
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
            State::Starting(_) => LspStatus::Starting,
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
        // Only the owner view's edits reach the server.
        if !doc.views.is_owner(view) {
            return;
        }
        let ready = match self.servers.get(&doc.server) {
            Some(State::Ready(r)) if doc.opened => r.clone(),
            Some(State::Starting(_)) | Some(State::Ready(_)) => {
                doc.pending_text = Some(text());
                return;
            }
            _ => return,
        };
        doc.version += 1;
        let resync = !matches!(edit, Edit::Incremental(_));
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

    /// Does `view` own the server-side document of `path`?
    pub fn is_owner(&self, path: &Path, view: EntityId) -> bool {
        self.docs.get(path).is_some_and(|d| d.views.is_owner(view))
    }

    /// A view of `path` went away; the last one closes the document, and
    /// when the owner left the next view takes over.
    pub fn detach(&mut self, path: &Path, view: EntityId, cx: &mut Context<Self>) {
        let Some(d) = self.docs.get_mut(path) else { return };
        if d.views.remove(view) {
            cx.emit(LspEvent::Resync(path.to_path_buf()));
        }
        if !d.views.is_empty() {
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

    /// Stop every server in parallel, waiting at most `bound` in total;
    /// servers still starting are killed.
    pub fn shutdown(&mut self, bound: Duration) {
        let clients = self.drain_servers(|_| true);
        self.docs.clear();
        stop_all(clients, bound);
    }

    /// Remove the servers `pred` selects; the clients to stop.
    fn drain_servers(&mut self, pred: impl Fn(&ServerKey) -> bool) -> Vec<(String, Arc<Client>, bool)> {
        let keys: Vec<ServerKey> = self.servers.keys().filter(|k| pred(k)).cloned().collect();
        let mut out = Vec::new();
        for key in keys {
            match self.servers.remove(&key) {
                Some(State::Ready(r)) => out.push((key.command, r.client, true)),
                Some(State::Starting(Some(c))) => out.push((key.command, c, false)),
                _ => {}
            }
        }
        out
    }

    /// The settings changed: servers whose command is gone are stopped,
    /// `Failed` / `Missing` ones are tried again, and every linked view
    /// attaches its document again (to the new server where it changed).
    pub fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let lsp = settings::current().lsp;
        let current = |label: &str, key: &ServerKey| lsp.get(label).is_some_and(|c| *c == key.command);
        let mut drop_docs: Vec<PathBuf> = Vec::new();
        let mut live: HashSet<ServerKey> = HashSet::new();
        for (p, d) in &self.docs {
            let healthy = matches!(self.servers.get(&d.server), Some(State::Ready(_)) | Some(State::Starting(_)));
            if current(d.label, &d.server) && healthy {
                live.insert(d.server.clone());
            } else {
                drop_docs.push(p.clone());
            }
        }
        for p in drop_docs {
            if let Some(d) = self.docs.remove(&p) {
                if let Some(State::Ready(r)) = self.servers.get(&d.server) {
                    if d.opened {
                        r.client.notify("textDocument/didClose", json!({"textDocument": {"uri": d.uri}}));
                    }
                }
            }
            if self.diags.remove(&p).is_some() {
                cx.emit(LspEvent::Diagnostics(p));
            }
        }
        // Servers no document keeps alive: stop them (Failed / Missing are
        // forgotten so the next attach tries again).
        let stale: HashSet<ServerKey> = self.servers.keys().filter(|k| !live.contains(*k)).cloned().collect();
        let clients = self.drain_servers(|k| stale.contains(k));
        self.servers.retain(|k, _| !stale.contains(k));
        std::thread::spawn(move || stop_all(clients, SHUTDOWN_BOUND));
        cx.emit(LspEvent::SettingsChanged);
        cx.emit(LspEvent::Status);
        cx.notify();
    }
}

/// `shutdown` / `exit` all `clients` at once (the kill-only ones, still
/// starting, are killed right away); returns when all are done or `bound`
/// has passed.
fn stop_all(clients: Vec<(String, Arc<Client>, bool)>, bound: Duration) {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let n = clients.len();
    for (command, client, ready) in clients {
        let tx = tx.clone();
        std::thread::spawn(move || {
            eprintln!("nimt-editor: lsp: shutting down `{command}`");
            if ready {
                client.shutdown_blocking(bound.saturating_sub(Duration::from_millis(500)));
            } else {
                client.kill();
            }
            let _ = tx.send(());
        });
    }
    let deadline = std::time::Instant::now() + bound;
    for _ in 0..n {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if rx.recv_timeout(left).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_view_owns_and_ownership_moves_on_close() {
        let mut o = Owners::new(1u32);
        o.add(2);
        o.add(2);
        assert!(o.is_owner(1) && !o.is_owner(2));
        assert!(!o.remove(2), "a non-owner leaving changes nothing");
        o.add(3);
        assert!(o.remove(1), "owner left: handed over");
        assert!(o.is_owner(3));
        assert!(!o.remove(3), "last view: nobody to hand to");
        assert!(o.is_empty());
    }
}
