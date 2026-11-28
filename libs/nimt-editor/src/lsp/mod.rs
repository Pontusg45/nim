//! Language server client: JSON-RPC over stdio (hand-rolled protocol types
//! on `serde_json::Value`; the `lsp-types` crate is not vendored offline and
//! only a few messages are needed), plus the editor-side glue.

pub mod client;
pub mod completion;
pub mod diag;
pub mod framing;
pub mod manager;
pub mod nav;
pub mod pos;
pub mod sync;

pub use manager::{manager, shutdown_all, LspEvent, LspManager, LspStatus};
