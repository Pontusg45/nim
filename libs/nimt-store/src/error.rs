use crate::hash::Hash;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("encoding error: {0}")]
    Encode(String),
    #[error("missing object: {0}")]
    MissingObject(Hash),
    #[error("ast is not lossless")]
    NotLossless,
    #[error("not a nimt repository (or any parent): {}", .0.display())]
    NotARepo(PathBuf),
    #[error("already a nimt repository: {}", .0.display())]
    AlreadyARepo(PathBuf),
    #[error("path is not valid UTF-8: {}", .0.display())]
    NonUtf8Path(PathBuf),
    #[error("path is outside the repository: {}", .0.display())]
    OutsideRepo(PathBuf),
    #[error("corrupt object: {0}")]
    CorruptObject(Hash),
    #[error("nothing to commit")]
    NothingToCommit,
    #[error("unknown revision: {0}")]
    UnknownRevision(String),
    #[error("ambiguous revision: {0}")]
    AmbiguousRevision(String),
    #[error("unsupported repository format {found} (expected {expected}); re-create it with `nimt vcs init`")]
    UnsupportedFormat { found: String, expected: u32 },
    #[error("path not found: {0}")]
    PathNotFound(String),
    #[error("{0} is not a structural (CST) file")]
    NotStructural(String),
    #[error("{0}: stored identities do not match the file")]
    IdentityMismatch(String),
    #[error("no anchor named {0}")]
    UnknownSymbol(String),
    #[error("ambiguous symbol {symbol}: {candidates}")]
    AmbiguousSymbol { symbol: String, candidates: String },
    #[error("the working copy has uncommitted changes; commit them first")]
    DirtyWorkingCopy,
    #[error("{0} still has conflict markers; resolve them, or restore the file exactly to keep the conflict")]
    UnresolvedConflicts(String),
    #[error("invalid bookmark name: {0}")]
    InvalidBookmark(String),
    #[error("object {hash} is not a {expected}")]
    WrongObjectType { hash: Hash, expected: &'static str },
}

pub type Result<T> = std::result::Result<T, Error>;
