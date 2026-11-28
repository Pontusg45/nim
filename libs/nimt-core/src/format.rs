use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use xxhash_rust::xxh3::xxh3_64;

pub const MAGIC: [u8; 4] = *b"AST\x01";
pub const FORMAT_VERSION: u16 = 3;

pub const NULL_INDEX: u32 = u32::MAX;

/// `Node.flags`: the node is named (always set; `nodes` is named-only).
pub const FLAG_NAMED: u8 = 1 << 0;
/// The node is an ERROR/MISSING node or contains one.
pub const FLAG_ERROR: u8 = 1 << 1;
/// The node is an anchor per its `LanguageSpec`.
pub const FLAG_ANCHOR: u8 = 1 << 2;
/// The node is a tree-sitter extra (a comment). Extras are never anchors and
/// do not contribute to `shape_hash`.
pub const FLAG_EXTRA: u8 = 1 << 3;

#[derive(Debug, Clone)]
pub struct AstFile {
    pub language: u16,
    pub source_hash: [u8; 32],
    pub nodes: Vec<Node>,
    pub strings: StringTable,
    pub kind_table: KindTable,
    /// All leaf tokens (named and anonymous) in document order.
    pub tokens: Vec<Token>,
    /// String id of the bytes after the last token, or `NULL_INDEX`.
    pub trailing: u32,
    /// True when `tokens` + `trailing` reproduce the source exactly.
    pub lossless: bool,
}

/// A leaf token with the whitespace/trivia that precedes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// Index into `AstFile.nodes` of the nearest named node (itself for a named leaf).
    pub owner: u32,
    pub kind: u16,
    pub named: bool,
    pub leading: u32,
    pub text: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Node {
    pub kind: u16,
    pub flags: u8,
    pub identity: u32,
    pub parent: u32,
    pub first_child: u32,
    pub next_sibling: u32,
    pub shape_hash: u64,
    pub span_start: u32,
    pub span_end: u32,
}

impl Node {
    pub fn parent_idx(&self) -> Option<u32> {
        if self.parent == NULL_INDEX { None } else { Some(self.parent) }
    }
    pub fn first_child_idx(&self) -> Option<u32> {
        if self.first_child == NULL_INDEX { None } else { Some(self.first_child) }
    }
    pub fn next_sibling_idx(&self) -> Option<u32> {
        if self.next_sibling == NULL_INDEX { None } else { Some(self.next_sibling) }
    }
    pub fn identity_idx(&self) -> Option<u32> {
        if self.identity == NULL_INDEX { None } else { Some(self.identity) }
    }

    pub fn write_to<W: Write>(&self, w: &mut W) -> std::io::Result<()> {
        w.write_all(&self.kind.to_le_bytes())?;
        w.write_all(&[self.flags])?;
        w.write_all(&self.identity.to_le_bytes())?;
        w.write_all(&self.parent.to_le_bytes())?;
        w.write_all(&self.first_child.to_le_bytes())?;
        w.write_all(&self.next_sibling.to_le_bytes())?;
        w.write_all(&self.shape_hash.to_le_bytes())?;
        w.write_all(&self.span_start.to_le_bytes())?;
        w.write_all(&self.span_end.to_le_bytes())?;
        Ok(())
    }

    pub fn read_from<R: Read>(r: &mut R) -> std::io::Result<Self> {
        let mut buf2 = [0u8; 2];
        let mut buf4 = [0u8; 4];
        let mut buf8 = [0u8; 8];

        r.read_exact(&mut buf2)?;
        let kind = u16::from_le_bytes(buf2);

        let mut buf1 = [0u8; 1];
        r.read_exact(&mut buf1)?;
        let flags = buf1[0];

        r.read_exact(&mut buf4)?;
        let identity = u32::from_le_bytes(buf4);
        r.read_exact(&mut buf4)?;
        let parent = u32::from_le_bytes(buf4);
        r.read_exact(&mut buf4)?;
        let first_child = u32::from_le_bytes(buf4);
        r.read_exact(&mut buf4)?;
        let next_sibling = u32::from_le_bytes(buf4);
        r.read_exact(&mut buf8)?;
        let shape_hash = u64::from_le_bytes(buf8);
        r.read_exact(&mut buf4)?;
        let span_start = u32::from_le_bytes(buf4);
        r.read_exact(&mut buf4)?;
        let span_end = u32::from_le_bytes(buf4);

        Ok(Node {
            kind,
            flags,
            identity,
            parent,
            first_child,
            next_sibling,
            shape_hash,
            span_start,
            span_end,
        })
    }
}

/// Trait for intern table ID types (u32 for strings, u16 for node kinds).
pub trait InternId: Copy + Eq + std::hash::Hash + std::fmt::Debug {
    fn from_index(n: usize) -> Self;
    fn to_index(self) -> usize;
}

impl InternId for u32 {
    fn from_index(n: usize) -> Self {
        n as u32
    }
    fn to_index(self) -> usize {
        self as usize
    }
}

impl InternId for u16 {
    fn from_index(n: usize) -> Self {
        n as u16
    }
    fn to_index(self) -> usize {
        self as usize
    }
}

/// Generic intern table that deduplicates strings and assigns sequential IDs.
#[derive(Debug, Clone)]
pub struct InternTable<ID: InternId> {
    entries: Vec<String>,
    index: HashMap<String, ID>,
}

impl<ID: InternId> Default for InternTable<ID> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            index: HashMap::new(),
        }
    }
}

impl<ID: InternId> InternTable<ID> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn intern(&mut self, s: &str) -> ID {
        if let Some(&id) = self.index.get(s) {
            return id;
        }
        let id = ID::from_index(self.entries.len());
        self.index.insert(s.to_string(), id);
        self.entries.push(s.to_string());
        id
    }

    pub fn get(&self, id: ID) -> Option<&str> {
        self.entries.get(id.to_index()).map(|s| s.as_str())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Type alias preserving backward compatibility.
pub type StringTable = InternTable<u32>;
/// Type alias preserving backward compatibility.
pub type KindTable = InternTable<u16>;

// I/O for StringTable: u32 length prefixes on the wire.
impl InternTable<u32> {
    pub fn write_to<W: Write>(&self, w: &mut W) -> std::io::Result<()> {
        w.write_all(&(self.entries.len() as u32).to_le_bytes())?;
        for s in &self.entries {
            let bytes = s.as_bytes();
            w.write_all(&(bytes.len() as u32).to_le_bytes())?;
            w.write_all(bytes)?;
        }
        Ok(())
    }

    pub fn read_from<R: Read>(r: &mut R) -> std::io::Result<Self> {
        let mut buf4 = [0u8; 4];
        r.read_exact(&mut buf4)?;
        let count = u32::from_le_bytes(buf4) as usize;

        let mut table = Self::new();
        for _ in 0..count {
            r.read_exact(&mut buf4)?;
            let len = u32::from_le_bytes(buf4) as usize;
            let mut buf = vec![0u8; len];
            r.read_exact(&mut buf)?;
            let s = String::from_utf8(buf)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            table.intern(&s);
        }
        Ok(table)
    }
}

// I/O for KindTable: u16 length prefixes on the wire.
impl InternTable<u16> {
    pub fn write_to<W: Write>(&self, w: &mut W) -> std::io::Result<()> {
        w.write_all(&(self.entries.len() as u16).to_le_bytes())?;
        for s in &self.entries {
            let bytes = s.as_bytes();
            w.write_all(&(bytes.len() as u16).to_le_bytes())?;
            w.write_all(bytes)?;
        }
        Ok(())
    }

    pub fn read_from<R: Read>(r: &mut R) -> std::io::Result<Self> {
        let mut buf2 = [0u8; 2];
        r.read_exact(&mut buf2)?;
        let count = u16::from_le_bytes(buf2) as usize;

        let mut table = Self::new();
        for _ in 0..count {
            r.read_exact(&mut buf2)?;
            let len = u16::from_le_bytes(buf2) as usize;
            let mut buf = vec![0u8; len];
            r.read_exact(&mut buf)?;
            let s = String::from_utf8(buf)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            table.intern(&s);
        }
        Ok(table)
    }
}

pub fn compute_source_hash(source: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(source);
    hasher.finalize().into()
}

/// Token-aware structural hash: kind name (not the file-local kind id), identity, own token texts (named and
/// anonymous, in order) and child shape hashes. Trivia never enters it.
pub fn compute_shape_hash(
    kind: &str,
    identity_bytes: &[u8],
    own_tokens: &[&str],
    children_hashes: &[u64],
) -> u64 {
    let mut data = Vec::new();
    data.extend_from_slice(&(kind.len() as u32).to_le_bytes());
    data.extend_from_slice(kind.as_bytes());
    data.extend_from_slice(&(identity_bytes.len() as u32).to_le_bytes());
    data.extend_from_slice(identity_bytes);
    data.extend_from_slice(&(own_tokens.len() as u32).to_le_bytes());
    for t in own_tokens {
        data.extend_from_slice(&(t.len() as u32).to_le_bytes());
        data.extend_from_slice(t.as_bytes());
    }
    for &h in children_hashes {
        data.extend_from_slice(&h.to_le_bytes());
    }
    xxh3_64(&data)
}

pub struct ChildIter<'a> {
    ast: &'a AstFile,
    next: Option<u32>,
}

impl<'a> Iterator for ChildIter<'a> {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        let idx = self.next?;
        self.next = self.ast.nodes.get(idx as usize).and_then(|n| n.next_sibling_idx());
        Some(idx)
    }
}

impl AstFile {
    pub fn new(language: u16, source_hash: [u8; 32]) -> Self {
        Self {
            language,
            source_hash,
            nodes: Vec::new(),
            strings: StringTable::new(),
            kind_table: KindTable::new(),
            tokens: Vec::new(),
            trailing: NULL_INDEX,
            lossless: false,
        }
    }

    pub fn write_to<W: Write>(&self, w: &mut W) -> crate::Result<()> {
        w.write_all(&MAGIC)?;
        w.write_all(&FORMAT_VERSION.to_le_bytes())?;
        w.write_all(&self.language.to_le_bytes())?;
        w.write_all(&self.source_hash)?;
        w.write_all(&(self.nodes.len() as u32).to_le_bytes())?;

        for node in &self.nodes {
            node.write_to(w)?;
        }

        self.kind_table.write_to(w)?;
        self.strings.write_to(w)?;

        w.write_all(&[self.lossless as u8])?;
        w.write_all(&(self.tokens.len() as u32).to_le_bytes())?;
        for t in &self.tokens {
            w.write_all(&t.owner.to_le_bytes())?;
            w.write_all(&t.kind.to_le_bytes())?;
            w.write_all(&[t.named as u8])?;
            w.write_all(&t.leading.to_le_bytes())?;
            w.write_all(&t.text.to_le_bytes())?;
        }
        w.write_all(&self.trailing.to_le_bytes())?;

        Ok(())
    }

    pub fn read_from<R: Read>(r: &mut R) -> crate::Result<Self> {
        let mut magic = [0u8; 4];
        r.read_exact(&mut magic)?;
        if magic != MAGIC {
            return Err(crate::Error::InvalidFormat("bad magic bytes".into()));
        }

        let mut buf2 = [0u8; 2];
        r.read_exact(&mut buf2)?;
        let version = u16::from_le_bytes(buf2);
        if !(1..=FORMAT_VERSION).contains(&version) {
            return Err(crate::Error::InvalidFormat(format!(
                "unsupported version {version}"
            )));
        }

        r.read_exact(&mut buf2)?;
        let language = u16::from_le_bytes(buf2);

        let mut source_hash = [0u8; 32];
        r.read_exact(&mut source_hash)?;

        let mut buf4 = [0u8; 4];
        r.read_exact(&mut buf4)?;
        let node_count = u32::from_le_bytes(buf4) as usize;

        let mut nodes = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            nodes.push(Node::read_from(r)?);
        }

        let kind_table = KindTable::read_from(r)?;
        let strings = StringTable::read_from(r)?;

        let mut tokens = Vec::new();
        let mut trailing = NULL_INDEX;
        let mut lossless = false;
        if version >= 2 {
            let mut b1 = [0u8; 1];
            r.read_exact(&mut b1)?;
            lossless = b1[0] != 0;
            r.read_exact(&mut buf4)?;
            let count = u32::from_le_bytes(buf4) as usize;
            for _ in 0..count {
                r.read_exact(&mut buf4)?;
                let owner = u32::from_le_bytes(buf4);
                r.read_exact(&mut buf2)?;
                let kind = u16::from_le_bytes(buf2);
                r.read_exact(&mut b1)?;
                let named = b1[0] != 0;
                r.read_exact(&mut buf4)?;
                let leading = u32::from_le_bytes(buf4);
                r.read_exact(&mut buf4)?;
                let text = u32::from_le_bytes(buf4);
                tokens.push(Token { owner, kind, named, leading, text });
            }
            r.read_exact(&mut buf4)?;
            trailing = u32::from_le_bytes(buf4);
        }

        let ast = AstFile {
            language,
            source_hash,
            nodes,
            strings,
            kind_table,
            tokens,
            trailing,
            lossless,
        };
        ast.validate()?;
        Ok(ast)
    }

    pub fn node(&self, idx: u32) -> Option<&Node> {
        self.nodes.get(idx as usize)
    }

    pub fn children(&self, idx: u32) -> ChildIter<'_> {
        let first = self.nodes.get(idx as usize).and_then(|n| n.first_child_idx());
        ChildIter { ast: self, next: first }
    }

    pub fn identity_str(&self, node: &Node) -> Option<&str> {
        node.identity_idx().and_then(|id| self.strings.get(id))
    }

    pub fn kind_str(&self, node: &Node) -> Option<&str> {
        self.kind_table.get(node.kind)
    }

    pub fn validate(&self) -> crate::Result<()> {
        let node_count = self.nodes.len() as u32;
        let string_count = self.strings.len() as u32;
        let kind_count = self.kind_table.len() as u16;

        for (i, node) in self.nodes.iter().enumerate() {
            if node.kind >= kind_count {
                return Err(crate::Error::Validation(format!(
                    "node {i}: kind index {} out of bounds (max {})",
                    node.kind,
                    kind_count.saturating_sub(1)
                )));
            }
            if let Some(id) = node.identity_idx() {
                if id >= string_count {
                    return Err(crate::Error::Validation(format!(
                        "node {i}: identity index {id} out of bounds (max {})",
                        string_count.saturating_sub(1)
                    )));
                }
            }
            if let Some(p) = node.parent_idx() {
                if p >= node_count {
                    return Err(crate::Error::Validation(format!(
                        "node {i}: parent index {p} out of bounds (max {})",
                        node_count.saturating_sub(1)
                    )));
                }
            }
            if let Some(fc) = node.first_child_idx() {
                if fc >= node_count {
                    return Err(crate::Error::Validation(format!(
                        "node {i}: first_child index {fc} out of bounds (max {})",
                        node_count.saturating_sub(1)
                    )));
                }
            }
            if let Some(ns) = node.next_sibling_idx() {
                if ns >= node_count {
                    return Err(crate::Error::Validation(format!(
                        "node {i}: next_sibling index {ns} out of bounds (max {})",
                        node_count.saturating_sub(1)
                    )));
                }
            }
        }
        for (i, t) in self.tokens.iter().enumerate() {
            if t.owner >= node_count {
                return Err(crate::Error::Validation(format!(
                    "token {i}: owner index {} out of bounds",
                    t.owner
                )));
            }
            if t.kind >= kind_count || t.leading >= string_count || t.text >= string_count {
                return Err(crate::Error::Validation(format!(
                    "token {i}: kind or string index out of bounds"
                )));
            }
        }
        if self.trailing != NULL_INDEX && self.trailing >= string_count {
            return Err(crate::Error::Validation(format!(
                "trailing string index {} out of bounds",
                self.trailing
            )));
        }
        Ok(())
    }
}
