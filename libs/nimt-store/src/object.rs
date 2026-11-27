use crate::hash::Hash;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum Object {
    Node(NodeObject),
    File(FileObject),
    Tree(TreeObject),
    Change(ChangeObject),
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct NodeObject {
    pub items: Vec<CstItem>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum CstItem {
    /// Named node start.
    Open { kind: String },
    Close,
    Token { kind: String, named: bool, leading: String, text: String },
    /// Child `NodeObject`.
    Anchor(Hash),
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum FileObject {
    Cst { language: u16, root: Hash, trailing: String },
    Opaque { bytes: Vec<u8> },
}

/// Entries sorted by name.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct TreeObject {
    pub entries: Vec<TreeEntry>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct TreeEntry {
    pub name: String,
    pub kind: EntryKind,
    pub executable: bool,
    pub hash: Hash,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Tree,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ChangeObject {
    pub parents: Vec<Hash>,
    pub root_tree: Hash,
    pub change_id: [u8; 16],
    pub author: String,
    pub timestamp: i64,
    pub message: String,
}
