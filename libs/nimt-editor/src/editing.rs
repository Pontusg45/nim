//! Pure editing logic: indentation, word classes, line comments, bracket
//! pairs. Everything works on plain text and byte offsets so it can be unit
//! tested without a window.

use std::ops::Range;
use tree_sitter::Tree;

/// One replacement plus the selection (absolute offsets in the new text)
/// that should follow it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range<usize>,
    pub text: String,
    pub anchor: usize,
    pub cursor: usize,
}

// ---- character classes ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharClass {
    Word,
    Punct,
    Space,
    Newline,
}

pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub fn classify(c: char) -> CharClass {
    if c == '\n' {
        CharClass::Newline
    } else if c.is_whitespace() {
        CharClass::Space
    } else if is_word_char(c) {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

/// Selection after dragging from a word/line selection `origin` to the unit
/// `target`: (anchor, cursor).
pub fn extend_by_unit(origin: &Range<usize>, target: &Range<usize>) -> (usize, usize) {
    if target.start < origin.start {
        (origin.end, target.start)
    } else {
        (origin.start, target.end.max(origin.end))
    }
}

// ---- indentation ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndentUnit {
    Tab,
    Spaces(usize),
}

impl IndentUnit {
    pub fn text(self) -> String {
        match self {
            IndentUnit::Tab => "\t".to_string(),
            IndentUnit::Spaces(n) => " ".repeat(n),
        }
    }

    pub fn width(self) -> usize {
        match self {
            IndentUnit::Tab => 1,
            IndentUnit::Spaces(n) => n,
        }
    }
}

/// The tab-size setting overrides the width of space indentation; a file
/// that indents with tabs keeps tabs.
pub fn apply_tab_size(detected: IndentUnit, tab_size: Option<usize>) -> IndentUnit {
    match (detected, tab_size) {
        (IndentUnit::Spaces(_), Some(n)) if n >= 1 => IndentUnit::Spaces(n),
        (u, _) => u,
    }
}

/// Tabs versus the most common indentation step (2, 4 or 8 spaces) among
/// the first lines. Defaults to two spaces.
pub fn detect_indent(text: &str) -> IndentUnit {
    let mut tabs = 0usize;
    let mut votes = [0usize; 9];
    let mut prev = 0usize;
    for line in text.lines().take(4000) {
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let w = line.len() - line.trim_start_matches(' ').len();
        if w > prev && matches!(w - prev, 2 | 4 | 8) {
            votes[w - prev] += 1;
        }
        prev = w;
    }
    let spaces: usize = votes.iter().sum();
    if tabs > spaces {
        return IndentUnit::Tab;
    }
    let mut best = (0usize, 2usize);
    for w in [2usize, 4, 8] {
        if votes[w] > best.0 {
            best = (votes[w], w);
        }
    }
    IndentUnit::Spaces(best.1)
}

pub fn leading_ws(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn closer_for(c: char) -> Option<char> {
    match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}

/// Text to insert for Enter and the cursor offset inside it. `prefix` is the
/// line text before the insertion point, `next` the char after it.
pub fn enter_insert(prefix: &str, next: Option<char>, unit: IndentUnit) -> (String, usize) {
    let indent = leading_ws(prefix);
    let trimmed = prefix.trim_end();
    let last = trimmed.chars().next_back();
    let code = !trimmed.trim_start().starts_with("//");
    let opens = last.is_some_and(|c| closer_for(c).is_some())
        || trimmed.ends_with("=>")
        || (trimmed.ends_with(':') && code && !trimmed.ends_with("::"));
    if let (Some(l), Some(n)) = (last, next) {
        if closer_for(l) == Some(n) {
            let u = unit.text();
            let mid = format!("\n{indent}{u}");
            let cursor = mid.len();
            return (format!("{mid}\n{indent}"), cursor);
        }
    }
    let s = if opens { format!("\n{indent}{}", unit.text()) } else { format!("\n{indent}") };
    let n = s.len();
    (s, n)
}

/// Remove one indent unit from the front of `ws`.
fn dedent_ws(ws: &str, unit: IndentUnit) -> &str {
    if let Some(r) = ws.strip_prefix('\t') {
        return r;
    }
    let mut n = 0;
    let max = match unit {
        IndentUnit::Tab => 4,
        IndentUnit::Spaces(w) => w,
    };
    for c in ws.chars() {
        if c == ' ' && n < max {
            n += 1;
        } else {
            break;
        }
    }
    &ws[n..]
}

/// Typing `}` on a whitespace-only line: the line's new indentation text
/// (one unit shallower), or None when the rule does not apply.
pub fn close_brace_indent(before: &str, unit: IndentUnit) -> Option<String> {
    if before.is_empty() || !before.chars().all(|c| c == ' ' || c == '\t') {
        return None;
    }
    Some(dedent_ws(before, unit).to_string())
}

/// What Tab inserts at a cursor with `prefix` before it on its line.
pub fn tab_insert(prefix: &str, unit: IndentUnit) -> String {
    match unit {
        IndentUnit::Tab => "\t".into(),
        IndentUnit::Spaces(w) => " ".repeat(w - prefix.chars().count() % w),
    }
}

// ---- line based edits ----

struct LineEdit {
    pos: usize,
    remove: usize,
    insert: String,
}

fn line_start(text: &str, off: usize) -> usize {
    text[..off].rfind('\n').map_or(0, |i| i + 1)
}

fn line_end(text: &str, off: usize) -> usize {
    text[off..].find('\n').map_or(text.len(), |i| off + i)
}

/// (start, end-without-newline) of every line touched by the selection. A
/// non-empty selection ending at column 0 does not include that last line.
fn selected_lines(text: &str, anchor: usize, cursor: usize) -> Vec<(usize, usize)> {
    let (a, b) = (anchor.min(cursor), anchor.max(cursor));
    let end_probe = if b > a && text.as_bytes()[b - 1] == b'\n' { b - 1 } else { b };
    let mut out = Vec::new();
    let mut ls = line_start(text, a);
    loop {
        let le = line_end(text, ls);
        out.push((ls, le));
        if le >= end_probe || le >= text.len() {
            break;
        }
        ls = le + 1;
    }
    out
}

fn map_offset(off: usize, edits: &[LineEdit], after: bool) -> usize {
    let mut delta: isize = 0;
    for e in edits {
        if e.remove == 0 {
            if e.pos < off || (e.pos == off && after) {
                delta += e.insert.len() as isize;
            } else {
                break;
            }
        } else if e.pos + e.remove <= off {
            delta += e.insert.len() as isize - e.remove as isize;
        } else if e.pos < off {
            return (e.pos as isize + delta + e.insert.len() as isize) as usize;
        } else {
            break;
        }
    }
    (off as isize + delta) as usize
}

fn apply_line_edits(
    text: &str,
    lines: &[(usize, usize)],
    edits: Vec<LineEdit>,
    anchor: usize,
    cursor: usize,
) -> Option<TextEdit> {
    if edits.is_empty() {
        return None;
    }
    let start = lines.first()?.0;
    let end = lines.last()?.1;
    let mut out = String::new();
    let mut at = start;
    for e in &edits {
        out.push_str(&text[at..e.pos]);
        out.push_str(&e.insert);
        at = e.pos + e.remove;
    }
    out.push_str(&text[at..end]);
    let (lo, hi) = (anchor.min(cursor), anchor.max(cursor));
    let empty = lo == hi;
    let nlo = map_offset(lo, &edits, empty);
    let nhi = map_offset(hi, &edits, true);
    let (na, nc) = if anchor <= cursor { (nlo, nhi) } else { (nhi, nlo) };
    Some(TextEdit { range: start..end, text: out, anchor: na, cursor: nc })
}

/// True when the selection spans more than one line (Tab then indents).
pub fn is_multiline(text: &str, anchor: usize, cursor: usize) -> bool {
    let (a, b) = (anchor.min(cursor), anchor.max(cursor));
    text[a..b].contains('\n')
}

/// Add one indent unit to every non-empty selected line.
pub fn indent_lines(text: &str, anchor: usize, cursor: usize, unit: IndentUnit) -> Option<TextEdit> {
    let lines = selected_lines(text, anchor, cursor);
    let u = unit.text();
    let edits = lines
        .iter()
        .filter(|(s, e)| e > s)
        .map(|&(s, _)| LineEdit { pos: s, remove: 0, insert: u.clone() })
        .collect();
    apply_line_edits(text, &lines, edits, anchor, cursor)
}

/// Remove one indent unit from every selected line (the cursor line when
/// nothing is selected).
pub fn dedent_lines(text: &str, anchor: usize, cursor: usize, unit: IndentUnit) -> Option<TextEdit> {
    let lines = selected_lines(text, anchor, cursor);
    let mut edits = Vec::new();
    for &(s, e) in &lines {
        let ws = leading_ws(&text[s..e]);
        let rest = dedent_ws(ws, unit);
        let removed = ws.len() - rest.len();
        if removed > 0 {
            edits.push(LineEdit { pos: s, remove: removed, insert: String::new() });
        }
    }
    apply_line_edits(text, &lines, edits, anchor, cursor)
}

/// Toggle `prefix` line comments over the selected lines.
pub fn toggle_comment(text: &str, anchor: usize, cursor: usize, prefix: &str) -> Option<TextEdit> {
    let lines = selected_lines(text, anchor, cursor);
    let body: Vec<(usize, usize)> =
        lines.iter().copied().filter(|&(s, e)| !text[s..e].trim().is_empty()).collect();
    if body.is_empty() {
        return None;
    }
    let all_commented =
        body.iter().all(|&(s, e)| text[s..e].trim_start_matches([' ', '\t']).starts_with(prefix));
    let mut edits = Vec::new();
    if all_commented {
        for &(s, e) in &body {
            let line = &text[s..e];
            let ind = leading_ws(line).len();
            let mut n = prefix.len();
            if line[ind + n..].starts_with(' ') {
                n += 1;
            }
            edits.push(LineEdit { pos: s + ind, remove: n, insert: String::new() });
        }
    } else {
        let mut common: &str = leading_ws(&text[body[0].0..body[0].1]);
        for &(s, e) in &body[1..] {
            let ws = leading_ws(&text[s..e]);
            let n = common.bytes().zip(ws.bytes()).take_while(|(a, b)| a == b).count();
            common = &common[..n];
        }
        let ins = format!("{prefix} ");
        for &(s, _) in &body {
            edits.push(LineEdit { pos: s + common.len(), remove: 0, insert: ins.clone() });
        }
    }
    apply_line_edits(text, &lines, edits, anchor, cursor)
}

// ---- auto-closing pairs ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairAction {
    /// Type the character normally.
    None,
    /// The same closer is next: move over it.
    StepOver,
    /// Insert the character plus this closer, cursor between.
    Insert(char),
}

/// Decide what typing `ch` with an empty selection does. `prev`/`next` are the
/// chars around the cursor; `single_quote` says whether `'` pairs (not in Rust).
pub fn pair_action(ch: char, prev: Option<char>, next: Option<char>, single_quote: bool) -> PairAction {
    let next_is_word = next.is_some_and(is_word_char);
    match ch {
        ')' | ']' | '}' => {
            if next == Some(ch) {
                PairAction::StepOver
            } else {
                PairAction::None
            }
        }
        '(' | '[' | '{' => {
            if next_is_word {
                PairAction::None
            } else {
                PairAction::Insert(closer_for(ch).unwrap())
            }
        }
        '"' | '\'' | '`' => {
            if next == Some(ch) {
                PairAction::StepOver
            } else if (ch == '\'' && !single_quote) || prev.is_some_and(is_word_char) || next_is_word {
                PairAction::None
            } else {
                PairAction::Insert(ch)
            }
        }
        _ => PairAction::None,
    }
}

/// Backspace between an empty pair: should both chars go?
pub fn is_empty_pair(prev: Option<char>, next: Option<char>) -> bool {
    match (prev, next) {
        (Some(p), Some(n)) => closer_for(p) == Some(n) || (p == n && matches!(p, '"' | '\'' | '`')),
        _ => false,
    }
}

// ---- bracket matching ----

fn bracket_kind(kind: &str) -> Option<(bool, &'static str)> {
    Some(match kind {
        "(" => (true, ")"),
        "[" => (true, "]"),
        "{" => (true, "}"),
        ")" => (false, "("),
        "]" => (false, "["),
        "}" => (false, "{"),
        _ => return None,
    })
}

fn match_at(tree: &Tree, p: usize) -> Option<(usize, usize)> {
    let leaf = tree.root_node().descendant_for_byte_range(p, p + 1)?;
    if leaf.is_named() || leaf.end_byte() - leaf.start_byte() != 1 {
        return None;
    }
    let kind = leaf.kind();
    let (is_open, partner) = bracket_kind(kind)?;
    let parent = leaf.parent()?;
    let n = parent.child_count();
    let idx = (0..n).find(|&i| parent.child(i).is_some_and(|c| c.id() == leaf.id()))?;
    let mut depth = 0usize;
    let order: Box<dyn Iterator<Item = usize>> =
        if is_open { Box::new(idx + 1..n) } else { Box::new((0..idx).rev()) };
    for i in order {
        let c = parent.child(i)?;
        if c.is_named() {
            continue;
        }
        if c.kind() == kind {
            depth += 1;
        } else if c.kind() == partner {
            if depth == 0 {
                let (a, b) = (leaf.start_byte(), c.start_byte());
                return Some(if is_open { (a, b) } else { (b, a) });
            }
            depth -= 1;
        }
    }
    None
}

/// Offsets of the bracket pair at the cursor (the bracket just after it, else
/// just before it), as (opener, closer) byte offsets.
pub fn matching_bracket(tree: &Tree, text_len: usize, cursor: usize) -> Option<(usize, usize)> {
    if cursor < text_len {
        if let Some(r) = match_at(tree, cursor) {
            return Some(r);
        }
    }
    if cursor > 0 && cursor - 1 < text_len {
        return match_at(tree, cursor - 1);
    }
    None
}

// ---- highlight overlay ----

/// Apply `over` on top of sorted, non-overlapping `runs`: the overlay range
/// is split out of the runs it crosses and styled by `f` (given the run's
/// style, if any).
pub fn overlay_runs<S: Clone>(
    runs: Vec<(Range<usize>, S)>,
    over: Range<usize>,
    f: impl Fn(Option<&S>) -> S,
) -> Vec<(Range<usize>, S)> {
    let mut out: Vec<(Range<usize>, S)> = Vec::new();
    let mut covered = over.start;
    for (r, s) in runs {
        if r.end <= over.start || r.start >= over.end {
            out.push((r, s));
            continue;
        }
        if r.start < over.start {
            out.push((r.start..over.start, s.clone()));
        }
        let (a, b) = (r.start.max(over.start), r.end.min(over.end));
        if a > covered {
            out.push((covered..a, f(None)));
        }
        out.push((a..b, f(Some(&s))));
        covered = covered.max(b);
        if r.end > over.end {
            out.push((over.end..r.end, s));
        }
    }
    if covered < over.end {
        out.push((covered..over.end, f(None)));
    }
    out.sort_by_key(|(r, _)| r.start);
    out
}

#[cfg(test)]
mod tab_size_tests {
    use super::*;

    #[test]
    fn tab_size_override() {
        assert_eq!(apply_tab_size(IndentUnit::Spaces(4), Some(2)), IndentUnit::Spaces(2));
        assert_eq!(apply_tab_size(IndentUnit::Spaces(4), None), IndentUnit::Spaces(4));
        assert_eq!(apply_tab_size(IndentUnit::Tab, Some(2)), IndentUnit::Tab);
    }
}
