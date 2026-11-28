use crate::editing::{classify, detect_indent, CharClass, IndentUnit};
use ropey::Rope;
use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// One replacement inside a record; `start` is in the coordinates of the
/// text before the whole record was applied.
#[derive(Debug, Clone)]
struct Edit {
    start: usize,
    removed: String,
    inserted: String,
}

/// One undo step: one or more edits applied together (multi-cursor).
#[derive(Debug, Clone)]
struct Record {
    edits: Vec<Edit>,
}

impl Record {
    /// Start of edit `i` in the text after the record is applied.
    fn new_starts(&self) -> Vec<usize> {
        let mut delta: isize = 0;
        self.edits
            .iter()
            .map(|e| {
                let s = (e.start as isize + delta) as usize;
                delta += e.inserted.len() as isize - e.removed.len() as isize;
                s
            })
            .collect()
    }
}

/// Line ending of the file on disk. The rope always holds `\n`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eol {
    Lf,
    Crlf,
}

pub struct Buffer {
    rope: Rope,
    eol: Eol,
    indent: IndentUnit,
    tab_size: Option<usize>,
    path: Option<PathBuf>,
    dirty: bool,
    undo: Vec<Record>,
    redo: Vec<Record>,
    /// True when the next empty-range insert may merge into the last undo record.
    group_open: bool,
    read_only: bool,
}

impl Buffer {
    pub fn from_text(text: &str) -> Buffer {
        Buffer {
            rope: Rope::from_str(text),
            eol: Eol::Lf,
            indent: detect_indent(text),
            tab_size: None,
            path: None,
            dirty: false,
            undo: Vec::new(),
            redo: Vec::new(),
            group_open: false,
            read_only: false,
        }
    }

    /// A buffer that rejects every edit (a past version of a file).
    pub fn read_only(mut self) -> Buffer {
        self.read_only = true;
        self
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn open(path: &Path) -> io::Result<Buffer> {
        let text = std::fs::read_to_string(path)?;
        let crlf = text.matches("\r\n").count();
        let lf = text.matches('\n').count();
        // CRLF mode only for pure-CRLF files: mixed files keep their bytes.
        let mut b = if crlf > 0 && crlf == lf {
            let mut b = Buffer::from_text(&text.replace("\r\n", "\n"));
            b.eol = Eol::Crlf;
            b
        } else {
            Buffer::from_text(&text)
        };
        b.path = Some(path.to_path_buf());
        Ok(b)
    }

    /// Attach a save path (used for files that do not exist yet).
    pub fn with_path(mut self, path: &Path) -> Buffer {
        self.path = Some(path.to_path_buf());
        self
    }

    pub fn eol(&self) -> Eol {
        self.eol
    }

    pub fn indent_unit(&self) -> IndentUnit {
        crate::editing::apply_tab_size(self.indent, self.tab_size)
    }

    /// The `tab_size` setting (None: use what the file uses).
    pub fn set_tab_size(&mut self, n: Option<usize>) {
        self.tab_size = n;
    }

    /// The text as written to disk (line endings converted back).
    pub fn disk_text(&self) -> String {
        let t = self.text();
        match self.eol {
            Eol::Lf => t,
            Eol::Crlf => t.replace("\r\n", "\n").replace('\n', "\r\n"),
        }
    }

    /// Write to a temp file next to the target, fsync, then rename over it,
    /// keeping the original permissions.
    pub fn save(&mut self) -> io::Result<()> {
        let path = self.path.as_ref().expect("Buffer::save without a path");
        let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let tmp = target.with_file_name(format!(".{name}.nimt-save"));
        let write = || -> io::Result<()> {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(self.disk_text().as_bytes())?;
            f.sync_all()?;
            if let Ok(meta) = std::fs::metadata(&target) {
                std::fs::set_permissions(&tmp, meta.permissions())?;
            }
            std::fs::rename(&tmp, &target)
        };
        if let Err(e) = write() {
            let _ = std::fs::remove_file(&tmp);
            // No temp file possible (read-only directory, ...): write in place.
            if e.kind() == io::ErrorKind::PermissionDenied || !tmp.parent().is_some_and(|d| d.exists()) {
                std::fs::write(&target, self.disk_text())?;
            } else {
                return Err(e);
            }
        }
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
    /// Characters in the byte `range` (clamped).
    pub fn char_count(&self, range: Range<usize>) -> usize {
        let end = range.end.min(self.len());
        let start = range.start.min(end);
        self.rope.byte_to_char(end) - self.rope.byte_to_char(start)
    }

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
        self.replace_many(&[(range, text.to_string())]);
    }

    /// Apply several replacements (ascending, non-overlapping ranges of the
    /// current text) as ONE undo record.
    pub fn replace_many(&mut self, edits: &[(Range<usize>, String)]) {
        if edits.is_empty() || self.read_only {
            return;
        }
        debug_assert!(edits.windows(2).all(|w| w[0].0.end <= w[1].0.start));
        let removed: Vec<String> =
            edits.iter().map(|(r, _)| self.rope.byte_slice(r.start..r.end).to_string()).collect();
        self.redo.clear();
        let all_inserts = edits.iter().all(|(r, _)| r.is_empty());
        // Typing coalesces when every edit continues the previous record's
        // insert at the same place.
        let merge = all_inserts
            && self.group_open
            && self.undo.last().is_some_and(|last| {
                last.edits.len() == edits.len()
                    && last
                        .new_starts()
                        .iter()
                        .zip(&last.edits)
                        .zip(edits)
                        .all(|((ns, le), (r, _))| ns + le.inserted.len() == r.start)
            });
        for ((r, text), removed) in edits.iter().zip(&removed).rev() {
            self.apply(r.start, removed.len(), text);
        }
        if merge {
            let last = self.undo.last_mut().unwrap();
            for (e, (_, text)) in last.edits.iter_mut().zip(edits) {
                e.inserted.push_str(text);
            }
        } else {
            self.undo.push(Record {
                edits: edits
                    .iter()
                    .zip(removed)
                    .map(|((r, text), removed)| Edit { start: r.start, removed, inserted: text.clone() })
                    .collect(),
            });
        }
        // Only pure inserts keep the group open for coalescing.
        self.group_open = all_inserts;
    }

    pub fn break_undo_group(&mut self) {
        self.group_open = false;
    }

    /// Undo the last record; the caret position after each of its edits.
    pub fn undo_all(&mut self) -> Option<Vec<usize>> {
        let r = self.undo.pop()?;
        let news = r.new_starts();
        for (e, ns) in r.edits.iter().zip(&news).rev() {
            self.apply(*ns, e.inserted.len(), &e.removed);
        }
        let cursors = r.edits.iter().map(|e| e.start + e.removed.len()).collect();
        self.redo.push(r);
        self.group_open = false;
        Some(cursors)
    }

    pub fn redo_all(&mut self) -> Option<Vec<usize>> {
        let r = self.redo.pop()?;
        for e in r.edits.iter().rev() {
            self.apply(e.start, e.removed.len(), &e.inserted);
        }
        let cursors = r.new_starts().iter().zip(&r.edits).map(|(ns, e)| ns + e.inserted.len()).collect();
        self.undo.push(r);
        self.group_open = false;
        Some(cursors)
    }

    pub fn undo(&mut self) -> Option<usize> {
        self.undo_all().and_then(|v| v.last().copied())
    }

    pub fn redo(&mut self) -> Option<usize> {
        self.redo_all().and_then(|v| v.last().copied())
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

    fn char_at(&self, c: usize) -> char {
        self.rope.char(c)
    }

    /// Start of the previous word (or line start / previous line end).
    pub fn word_left(&self, offset: usize) -> usize {
        let mut c = self.rope.byte_to_char(offset.min(self.len()));
        if c > 0 && self.char_at(c - 1) == '\n' {
            return self.rope.char_to_byte(c - 1);
        }
        while c > 0 && classify(self.char_at(c - 1)) == CharClass::Space {
            c -= 1;
        }
        if c > 0 {
            let k = classify(self.char_at(c - 1));
            if k != CharClass::Newline {
                while c > 0 && classify(self.char_at(c - 1)) == k {
                    c -= 1;
                }
            }
        }
        self.rope.char_to_byte(c)
    }

    /// End of the next word (or line end / next line start).
    pub fn word_right(&self, offset: usize) -> usize {
        let n = self.rope.len_chars();
        let mut c = self.rope.byte_to_char(offset.min(self.len()));
        if c < n && self.char_at(c) == '\n' {
            return self.rope.char_to_byte(c + 1);
        }
        while c < n && classify(self.char_at(c)) == CharClass::Space {
            c += 1;
        }
        if c < n {
            let k = classify(self.char_at(c));
            if k != CharClass::Newline {
                while c < n && classify(self.char_at(c)) == k {
                    c += 1;
                }
            }
        }
        self.rope.char_to_byte(c)
    }

    /// The word (or punctuation / whitespace run) around `offset`, within
    /// its line. Empty on an empty line.
    pub fn word_at(&self, offset: usize) -> Range<usize> {
        let n = self.rope.len_chars();
        let c = self.rope.byte_to_char(offset.min(self.len()));
        let at = if c < n && self.char_at(c) != '\n' {
            Some(c)
        } else if c > 0 && self.char_at(c - 1) != '\n' {
            Some(c - 1)
        } else {
            None
        };
        let Some(i) = at else {
            let b = self.rope.char_to_byte(c);
            return b..b;
        };
        let k = classify(self.char_at(i));
        let (mut s, mut e) = (i, i + 1);
        while s > 0 && classify(self.char_at(s - 1)) == k {
            s -= 1;
        }
        while e < n && classify(self.char_at(e)) == k {
            e += 1;
        }
        self.rope.char_to_byte(s)..self.rope.char_to_byte(e)
    }

    /// The whole line containing `offset`, including its newline.
    pub fn line_range(&self, offset: usize) -> Range<usize> {
        let l = self.rope.byte_to_line(offset.min(self.len()));
        let s = self.rope.line_to_byte(l);
        let e = if l + 1 < self.rope.len_lines() { self.rope.line_to_byte(l + 1) } else { self.len() };
        s..e
    }

    /// Start of the line containing `offset`.
    pub fn line_start(&self, offset: usize) -> usize {
        self.line_range(offset).start
    }

    /// Smart home: the first non-blank column, or column 0 when already there.
    pub fn smart_line_start(&self, offset: usize) -> usize {
        let ls = self.line_start(offset);
        let line = self.line(self.rope.byte_to_line(offset.min(self.len())));
        let indent = crate::editing::leading_ws(&line).len();
        if offset == ls + indent { ls } else { ls + indent }
    }

    /// End of the line containing `offset`, before its newline.
    pub fn line_end(&self, offset: usize) -> usize {
        let l = self.rope.byte_to_line(offset.min(self.len()));
        self.rope.line_to_byte(l) + self.line(l).len()
    }
}
