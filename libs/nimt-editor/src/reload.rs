//! External-change detection for open files: (mtime, size) stamps and the
//! decision of what to do when the file on disk differs from what we read.

use std::path::Path;
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub mtime: Option<SystemTime>,
    pub size: u64,
}

impl FileStamp {
    /// `None` when the file does not exist (or cannot be stat'ed).
    pub fn of(path: &Path) -> Option<FileStamp> {
        let m = std::fs::metadata(path).ok()?;
        Some(FileStamp { mtime: m.modified().ok(), size: m.len() })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reaction {
    /// Disk matches what we know (or the file is gone: the buffer stays).
    Nothing,
    /// Clean buffer: load the new content.
    Reload,
    /// Unsaved edits: ask. Only for a stamp not already asked about.
    Prompt,
}

/// The file on disk changed since we read or wrote it.
pub fn changed(known: Option<FileStamp>, now: Option<FileStamp>) -> bool {
    now.is_some() && known != now
}

/// What to do about the file's current stamp. `asked` is the stamp the user
/// was last prompted about (the prompt stays up and is not repeated).
pub fn decide(known: Option<FileStamp>, now: Option<FileStamp>, dirty: bool, asked: Option<FileStamp>) -> Reaction {
    if !changed(known, now) {
        return Reaction::Nothing;
    }
    if !dirty {
        Reaction::Reload
    } else if asked == now {
        Reaction::Nothing
    } else {
        Reaction::Prompt
    }
}

/// Saving would overwrite content we have not seen.
pub fn save_blocked(known: Option<FileStamp>, now: Option<FileStamp>) -> bool {
    changed(known, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn st(secs: u64, size: u64) -> Option<FileStamp> {
        Some(FileStamp { mtime: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)), size })
    }

    #[test]
    fn decisions() {
        assert_eq!(decide(st(1, 5), st(1, 5), false, None), Reaction::Nothing);
        assert_eq!(decide(st(1, 5), st(2, 5), false, None), Reaction::Reload);
        assert_eq!(decide(st(1, 5), st(1, 6), false, None), Reaction::Reload);
        assert_eq!(decide(st(1, 5), st(2, 5), true, None), Reaction::Prompt);
        assert_eq!(decide(st(1, 5), st(2, 5), true, st(2, 5)), Reaction::Nothing);
        assert_eq!(decide(st(1, 5), st(3, 5), true, st(2, 5)), Reaction::Prompt);
        assert_eq!(decide(st(1, 5), None, false, None), Reaction::Nothing); // deleted
        assert_eq!(decide(None, st(1, 1), false, None), Reaction::Reload); // appeared
    }

    #[test]
    fn save_guard() {
        assert!(!save_blocked(st(1, 5), st(1, 5)));
        assert!(save_blocked(st(1, 5), st(2, 5)));
        assert!(!save_blocked(None, None)); // new file
        assert!(!save_blocked(st(1, 5), None)); // deleted: recreate
    }

    #[test]
    fn stamps_a_file() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a");
        assert_eq!(FileStamp::of(&f), None);
        std::fs::write(&f, "abc").unwrap();
        assert_eq!(FileStamp::of(&f).unwrap().size, 3);
    }
}
