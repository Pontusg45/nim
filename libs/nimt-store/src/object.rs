use crate::hash::Hash;
use nimt_diff::anchor::{Edit, NodeId};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum Object {
    Node(NodeObject),
    File(FileObject),
    Tree(TreeObject),
    Change(ChangeObject),
    Identities(IdentityObject),
    Edits(EditsObject),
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
    /// `Open` with the grammar's kind id instead of its name (written since
    /// the store learned grammar ids; older objects keep `Open`).
    OpenId(u16),
    /// `Token` with the grammar's kind id (which also tells named from
    /// anonymous).
    TokenId { kind: u16, leading: String, text: String },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum FileObject {
    Cst { language: u16, root: Hash, trailing: String },
    Opaque { bytes: Vec<u8> },
    /// A merge result with unresolved conflicts (jj-style, stored in the
    /// change). `view` is the file with ours' side in every conflict region;
    /// identities and matching use it. On disk the regions get markers.
    Conflicted { view: Hash, conflicts: Vec<Conflict> },
}

/// One conflict region of a `Conflicted` file.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Conflict {
    /// The anchor in conflict (`None`: the whole file).
    pub id: Option<NodeId>,
    /// Byte range of ours' side in the view (empty when ours deleted it).
    pub start: u32,
    pub end: u32,
    /// Each side's text of the region; `None` = absent (deleted) there.
    pub base: Option<Vec<u8>>,
    pub ours: Option<Vec<u8>>,
    pub theirs: Option<Vec<u8>>,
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
    /// `IdentityObject` for this change's tree.
    pub identities: Hash,
    /// `EditsObject`: structural changes vs the first parent (empty for a root).
    pub edits: Hash,
}

/// Structural changeset of one change vs its first parent (spec §3.1).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct EditsObject {
    /// Changed CST files, sorted by path.
    pub files: Vec<FileEdits>,
}

/// Edits of one file. Unlike `nimt_diff::anchor::edits`, every new anchor has
/// its own `Insert` (including ones nested in an inserted subtree), so each
/// NodeId has a creating change.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct FileEdits {
    pub path: String,
    pub edits: Vec<Edit>,
}

/// A full identity map is written when a delta chain would reach this depth.
pub const CHECKPOINT_INTERVAL: u32 = 64;

/// Anchor identity map of one tree (spec §3.3).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum IdentityObject {
    /// Every CST file's anchors, sorted by path. Depth 0 of a chain.
    Full { files: Vec<FileIdentities> },
    /// Changes against `base` (the parent change's `IdentityObject`).
    /// `depth` counts deltas back to the last `Full`; it stays below
    /// `CHECKPOINT_INTERVAL`.
    Delta { base: Hash, depth: u32, files: Vec<FileDelta> },
}

impl IdentityObject {
    pub fn depth(&self) -> u32 {
        match self {
            IdentityObject::Full { .. } => 0,
            IdentityObject::Delta { depth, .. } => *depth,
        }
    }
}

/// Per-file change in a delta identity map.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum FileDelta {
    /// The file has no identities any more (deleted or no longer a CST file).
    Removed(String),
    /// Edits to the file's entry list (an absent file starts empty).
    /// `at` indexes the base list; splices are sorted and do not overlap.
    Splice { path: String, ops: Vec<Splice> },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Splice {
    pub at: u32,
    pub remove: u32,
    pub insert: Vec<AnchorEntry>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct FileIdentities {
    pub path: String,
    /// One entry per anchor, in document (pre)order.
    pub anchors: Vec<AnchorEntry>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AnchorEntry {
    pub id: NodeId,
    /// The anchor's `NodeObject`.
    pub object: Hash,
    pub shape_hash: u64,
    /// Enclosing anchor.
    pub parent: Option<NodeId>,
}
