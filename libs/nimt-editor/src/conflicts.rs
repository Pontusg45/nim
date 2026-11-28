//! Conflict regions in the buffer, from the markers `nimt vcs merge` writes
//! (`<<<<<<< ours` / `||||||| base` / `=======` / `>>>>>>> theirs`), and their
//! resolutions. Works on the buffer text, so it follows the user's edits.

use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictBlock {
    /// Byte range of the whole block, from the `<<<<<<<` line through the
    /// `>>>>>>>` line and its newline.
    pub range: Range<usize>,
    /// 0-based line of the `<<<<<<<` marker.
    pub line: usize,
    /// Each side's lines, newline-terminated.
    pub ours: String,
    pub base: Option<String>,
    pub theirs: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Ours,
    Theirs,
    /// Ours, then theirs.
    Both,
    Base,
}

fn is_marker(line: &str, m: &str) -> bool {
    let l = line.trim_end_matches(['\n', '\r']);
    l.strip_prefix(m).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

/// Every complete conflict block in `text`, in order.
pub fn conflict_blocks(text: &str) -> Vec<ConflictBlock> {
    #[derive(PartialEq)]
    enum At {
        Ours,
        Base,
        Theirs,
    }
    let mut out = Vec::new();
    let mut cur: Option<(usize, usize, At, String, Option<String>, String)> = None;
    let mut pos = 0;
    for (n, line) in text.split_inclusive('\n').enumerate() {
        let start = pos;
        pos += line.len();
        if is_marker(line, "<<<<<<<") {
            cur = Some((start, n, At::Ours, String::new(), None, String::new()));
            continue;
        }
        let Some((_, _, at, ours, base, theirs)) = &mut cur else { continue };
        if *at == At::Ours && is_marker(line, "|||||||") {
            *at = At::Base;
            *base = Some(String::new());
        } else if *at != At::Theirs && is_marker(line, "=======") {
            *at = At::Theirs;
        } else if *at == At::Theirs && is_marker(line, ">>>>>>>") {
            let (s, l, _, ours, base, theirs) = cur.take().expect("in a block");
            out.push(ConflictBlock { range: s..pos, line: l, ours, base, theirs });
        } else {
            let buf = match at {
                At::Ours => ours,
                At::Base => base.as_mut().expect("base section"),
                At::Theirs => theirs,
            };
            buf.push_str(line);
        }
    }
    out
}

/// Text that replaces `block.range` for `choice`.
pub fn resolution(block: &ConflictBlock, text: &str, choice: Choice) -> String {
    let mut r = match choice {
        Choice::Ours => block.ours.clone(),
        Choice::Theirs => block.theirs.clone(),
        Choice::Both => {
            let mut s = block.ours.clone();
            if !s.is_empty() && !s.ends_with('\n') {
                s.push('\n');
            }
            s.push_str(&block.theirs);
            s
        }
        Choice::Base => block.base.clone().unwrap_or_default(),
    };
    // The block's last line had no newline (end of file): neither does its replacement.
    if !text[block.range.clone()].ends_with('\n') && r.ends_with('\n') {
        r.pop();
    }
    r
}

/// The block containing byte `offset`, if any.
pub fn block_at(blocks: &[ConflictBlock], offset: usize) -> Option<usize> {
    blocks.iter().position(|b| b.range.contains(&offset))
}
