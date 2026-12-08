//! Text rendering of structural diffs (shared by the CLI and code tools).

use crate::{FileDiff, FileStatus};
use nimt_diff::anchor::{Edit, NodeId};
use std::io::Write;

pub fn short(id: NodeId) -> String {
    id.to_string()[..8].to_string()
}

pub fn label(fd: &FileDiff, id: NodeId) -> String {
    label_of(fd.labels.get(&id).map(|l| (l.kind.as_str(), l.name.as_deref())))
}

pub fn label_of(l: Option<(&str, Option<&str>)>) -> String {
    match l {
        Some((kind, Some(n))) => format!("{kind} {n}"),
        Some((kind, None)) => kind.to_string(),
        None => "anchor".to_string(),
    }
}

pub fn clip(s: &str) -> String {
    const MAX: usize = 40;
    if s.chars().count() <= MAX {
        format!("{s:?}")
    } else {
        format!("{:?}…", s.chars().take(MAX).collect::<String>())
    }
}

pub fn write_file_diff(out: &mut impl Write, fd: &FileDiff) -> std::io::Result<()> {
    writeln!(out, "{} {}", status_char(fd.status), fd.path)?;
    if !fd.structural {
        return writeln!(out, "  (text change)");
    }
    for e in &fd.edits {
        write_edit(out, e, &|id| label(fd, id), &|id| fd.labels.get(&id).map(|l| l.kind.clone()))?;
    }
    Ok(())
}

pub fn write_edit(
    out: &mut impl Write,
    e: &Edit,
    label: &dyn Fn(NodeId) -> String,
    kind: &dyn Fn(NodeId) -> Option<String>,
) -> std::io::Result<()> {
    let id = e.id();
    let tag = format!("#{}", short(id));
    match e {
        Edit::Insert { .. } => writeln!(out, "  + {} {tag}", label(id))?,
        Edit::Delete { .. } => writeln!(out, "  - {} {tag}", label(id))?,
        Edit::Rename { old, new, .. } => {
            let kind = kind(id).unwrap_or_else(|| "anchor".to_string());
            writeln!(out, "  R {kind} {old} → {new} {tag}")?
        }
        Edit::Update { tokens, trivia_only: true, .. } => {
            debug_assert!(tokens.is_empty());
            writeln!(out, "  ~ {} {tag} (format)", label(id))?
        }
        Edit::Update { tokens, .. } => {
            let changes: Vec<String> =
                tokens.iter().map(|t| format!("{} → {}", clip(&t.old_text), clip(&t.new_text))).collect();
            writeln!(out, "  ~ {} {tag} {}", label(id), changes.join(", "))?
        }
        Edit::Move { new_parent, new_path, .. } => {
            let to = match new_parent {
                Some(p) => format!("into {} #{}", label(*p), short(*p)),
                None => "to top level".to_string(),
            };
            let path = new_path.as_ref().map(|p| format!(" in {p}")).unwrap_or_default();
            writeln!(out, "  > {} {tag} {to}{path}", label(id))?
        }
        Edit::Opaque { text_hunks, .. } => {
            writeln!(out, "  ? {} {tag} ({} text hunks)", label(id), text_hunks.len())?
        }
    }
    Ok(())
}

pub fn status_char(s: FileStatus) -> char {
    match s {
        FileStatus::Added => 'A',
        FileStatus::Deleted => 'D',
        FileStatus::Modified => 'M',
    }
}

/// One line describing a change: file count, then its changed declarations
/// (`+` added, `-` deleted, `~` modified, `>` moved, `old→new` renamed), then
/// files without declaration-level changes. At most `max` items are listed.
///
/// `3 files · +fn getUser, ~fn parse, -const OLD, M README.md`
pub fn summary_line(s: &crate::ChangeSummary, max: usize) -> String {
    use crate::DeclChange;
    let n = s.files.len();
    let mut line = format!("{n} file{}", if n == 1 { "" } else { "s" });
    let mut items: Vec<String> = s
        .decls()
        .map(|d| match &d.change {
            DeclChange::Added => format!("+{} {}", d.kind, d.name),
            DeclChange::Deleted => format!("-{} {}", d.kind, d.name),
            DeclChange::Modified => format!("~{} {}", d.kind, d.name),
            DeclChange::Format => format!("~{} {} (format)", d.kind, d.name),
            DeclChange::Moved => format!(">{} {}", d.kind, d.name),
            DeclChange::Renamed { old } => format!("{} {old}→{}", d.kind, d.name),
        })
        .collect();
    items.extend(s.files.iter().filter(|f| f.decls.is_empty()).map(|f| format!("{} {}", status_char(f.status), f.path)));
    if items.is_empty() {
        return line;
    }
    let extra = items.len().saturating_sub(max);
    items.truncate(max);
    line.push_str(" · ");
    line.push_str(&items.join(", "));
    if extra > 0 {
        line.push_str(&format!(" (+{extra} more)"));
    }
    line
}
