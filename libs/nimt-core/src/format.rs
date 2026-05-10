use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use xxhash_rust::xxh3::xxh3_64;

pub const MAGIC: [u8; 4] = *b"AST\x01";
pub const FORMAT_VERSION: u16 = 1;

pub const NULL_INDEX: u32 = u32::MAX;

#[derive(Debug, Clone)]
pub struct AstFile {
    pub language: u16,
    pub source_hash: [u8; 32],
    pub nodes: Vec<Node>,
    pub strings: StringTable,
    pub kind_table: KindTable,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Node {
    pub kind: u16,
    pub flags: u8,
    pub identity: u32,
    pub parent: u32,
    pub first_child: u32,
    pub next_sibling: u32,
    pub subtree_hash: u64,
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
        w.write_all(&self.subtree_hash.to_le_bytes())?;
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
        let subtree_hash = u64::from_le_bytes(buf8);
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
            subtree_hash,
            span_start,
            span_end,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct StringTable {
    entries: Vec<String>,
    index: HashMap<String, u32>,
}

impl StringTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn intern(&mut self, s: &str) -> u32 {
        if let Some(&id) = self.index.get(s) {
            return id;
        }
        let id = self.entries.len() as u32;
        self.index.insert(s.to_string(), id);
        self.entries.push(s.to_string());
        id
    }

    pub fn get(&self, id: u32) -> Option<&str> {
        self.entries.get(id as usize).map(|s| s.as_str())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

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

        let mut table = StringTable::new();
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

#[derive(Debug, Clone, Default)]
pub struct KindTable {
    pub(crate) entries: Vec<String>,
    index: HashMap<String, u16>,
}

impl KindTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn intern(&mut self, kind: &str) -> u16 {
        if let Some(&id) = self.index.get(kind) {
            return id;
        }
        let id = self.entries.len() as u16;
        self.index.insert(kind.to_string(), id);
        self.entries.push(kind.to_string());
        id
    }

    pub fn get(&self, id: u16) -> Option<&str> {
        self.entries.get(id as usize).map(|s| s.as_str())
    }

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

        let mut table = KindTable::new();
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

pub fn compute_subtree_hash(kind: u16, identity_bytes: &[u8], children_hashes: &[u64]) -> u64 {
    let mut data = Vec::new();
    data.extend_from_slice(&kind.to_le_bytes());
    data.extend_from_slice(&(identity_bytes.len() as u32).to_le_bytes());
    data.extend_from_slice(identity_bytes);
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
        if version != FORMAT_VERSION {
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

        let ast = AstFile {
            language,
            source_hash,
            nodes,
            strings,
            kind_table,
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
        let kind_count = self.kind_table.entries.len() as u16;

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
        Ok(())
    }
}
