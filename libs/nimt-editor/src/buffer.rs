use ropey::Rope;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
struct Record {
    start: usize,
    removed: String,
    inserted: String,
}

pub struct Buffer {
    rope: Rope,
    path: Option<PathBuf>,
    dirty: bool,
    undo: Vec<Record>,
    redo: Vec<Record>,
    /// True when the next empty-range insert may merge into the last undo record.
    group_open: bool,
}

impl Buffer {
    pub fn from_text(text: &str) -> Buffer {
        Buffer {
            rope: Rope::from_str(text),
            path: None,
            dirty: false,
            undo: Vec::new(),
            redo: Vec::new(),
            group_open: false,
        }
    }

    pub fn open(path: &Path) -> io::Result<Buffer> {
        let text = std::fs::read_to_string(path)?;
        let mut b = Buffer::from_text(&text);
        b.path = Some(path.to_path_buf());
        Ok(b)
    }

    /// Attach a save path (used for files that do not exist yet).
    pub fn with_path(mut self, path: &Path) -> Buffer {
        self.path = Some(path.to_path_buf());
        self
    }

    pub fn save(&mut self) -> io::Result<()> {
        let path = self.path.as_ref().expect("Buffer::save without a path");
        std::fs::write(path, self.text())?;
        self.dirty = false;
        Ok(())
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// The bytes from `byte` to the end of its rope chunk (empty at or past
    /// the end). Chunks end on character boundaries.
    pub fn chunk_from(&self, byte: usize) -> &[u8] {
        if byte >= self.len() {
            return &[];
        }
        let (chunk, start, _, _) = self.rope.chunk_at_byte(byte);
        &chunk.as_bytes()[byte - start..]
    }

    /// Chunks of the byte `range` (clamped), for tree-sitter text access.
    pub fn chunks(&self, range: Range<usize>) -> impl Iterator<Item = &[u8]> {
        let end = range.end.min(self.len());
        let start = range.start.min(end);
        self.rope.byte_slice(start..end).chunks().map(str::as_bytes)
    }

    /// Text of the byte `range` (clamped to the buffer), without building the
    /// whole buffer string.
    pub fn slice(&self, range: Range<usize>) -> String {
        let end = range.end.min(self.len());
        let start = range.start.min(end);
        self.rope.byte_slice(start..end).to_string()
    }

    /// (row, byte column) of `offset`, for incremental parsing. Rows follow
    /// ropey's line breaks (CRLF is one break), columns are bytes from the
    /// line start.
    pub fn point(&self, offset: usize) -> (usize, usize) {
        let offset = offset.min(self.len());
        let row = self.rope.byte_to_line(offset);
        (row, offset - self.rope.line_to_byte(row))
    }

    pub fn len(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_bytes() == 0
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn line(&self, i: usize) -> String {
        let mut s = self.rope.line(i).to_string();
        while s.ends_with('\n') || s.ends_with('\r') {
            s.pop();
        }
        s
    }

    fn line_len_chars(&self, i: usize) -> usize {
        self.line(i).chars().count()
    }

    pub fn line_col(&self, offset: usize) -> (usize, usize) {
        let c = self.rope.byte_to_char(offset.min(self.len()));
        let line = self.rope.char_to_line(c);
        (line, c - self.rope.line_to_char(line))
    }

    pub fn offset_at(&self, line: usize, col: usize) -> usize {
        let line = line.min(self.line_count().saturating_sub(1));
        let col = col.min(self.line_len_chars(line));
        self.rope.char_to_byte(self.rope.line_to_char(line) + col)
    }

    fn apply(&mut self, start: usize, removed_len: usize, text: &str) {
        let cs = self.rope.byte_to_char(start);
        let ce = self.rope.byte_to_char(start + removed_len);
        self.rope.remove(cs..ce);
        self.rope.insert(cs, text);
        self.dirty = true;
    }

    pub fn replace(&mut self, range: Range<usize>, text: &str) {
        let removed = self
            .rope
            .byte_slice(range.start..range.end)
            .to_string();
        self.redo.clear();
        let merge = range.is_empty()
            && self.group_open
            && self
                .undo
                .last()
                .is_some_and(|r| r.start + r.inserted.len() == range.start);
        self.apply(range.start, removed.len(), text);
        if merge {
            self.undo.last_mut().unwrap().inserted.push_str(text);
        } else {
            self.undo.push(Record {
                start: range.start,
                removed,
                inserted: text.to_string(),
            });
        }
        // Only pure inserts keep the group open for coalescing.
        self.group_open = range.is_empty();
    }

    pub fn break_undo_group(&mut self) {
        self.group_open = false;
    }

    pub fn undo(&mut self) -> Option<usize> {
        let r = self.undo.pop()?;
        self.apply(r.start, r.inserted.len(), &r.removed);
        let cursor = r.start + r.removed.len();
        self.redo.push(r);
        self.group_open = false;
        Some(cursor)
    }

    pub fn redo(&mut self) -> Option<usize> {
        let r = self.redo.pop()?;
        self.apply(r.start, r.removed.len(), &r.inserted);
        let cursor = r.start + r.inserted.len();
        self.undo.push(r);
        self.group_open = false;
        Some(cursor)
    }

    pub fn prev_boundary(&self, offset: usize) -> usize {
        let c = self.rope.byte_to_char(offset.min(self.len()));
        self.rope.char_to_byte(c.saturating_sub(1))
    }

    pub fn next_boundary(&self, offset: usize) -> usize {
        let c = self.rope.byte_to_char(offset.min(self.len()));
        self.rope.char_to_byte((c + 1).min(self.rope.len_chars()))
    }

    pub fn move_vertical(
        &self,
        offset: usize,
        delta: isize,
        goal_col: Option<usize>,
    ) -> (usize, usize) {
        let (line, col) = self.line_col(offset);
        let goal = goal_col.unwrap_or(col);
        let last = self.line_count().saturating_sub(1) as isize;
        let target = (line as isize + delta).clamp(0, last) as usize;
        (self.offset_at(target, goal), goal)
    }
}
