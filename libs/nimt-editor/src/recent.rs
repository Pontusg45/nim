//! Most-recently-opened files, stored one path per line, newest first.

use std::path::{Path, PathBuf};

pub const MAX_RECENT: usize = 20;

/// `~/.config/nimt/recent`.
pub fn recent_file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".config").join("nimt").join("recent"))
}

/// Read the list (missing file or unreadable: empty).
pub fn read_recent(file: &Path) -> Vec<PathBuf> {
    std::fs::read_to_string(file)
        .map(|s| s.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect())
        .unwrap_or_default()
}

/// Move `path` to the front of `list`, dropping duplicates and the tail past `max`.
pub fn updated(list: &[PathBuf], path: &Path, max: usize) -> Vec<PathBuf> {
    let mut out = vec![path.to_path_buf()];
    out.extend(list.iter().filter(|p| p.as_path() != path).cloned());
    out.truncate(max);
    out
}

/// Record `path` as most recent in `file` (creating parent dirs).
pub fn record(file: &Path, path: &Path) -> std::io::Result<()> {
    let list = updated(&read_recent(file), path, MAX_RECENT);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text: String = list.iter().map(|p| format!("{}\n", p.display())).collect();
    std::fs::write(file, text)
}

/// The newest recent entry that still exists.
pub fn most_recent_existing(file: &Path) -> Option<PathBuf> {
    read_recent(file).into_iter().find(|p| p.exists())
}

/// A `file://` URL (as delivered by Finder) to a path; plain paths pass through.
pub fn url_to_path(url: &str) -> PathBuf {
    let Some(rest) = url.strip_prefix("file://") else {
        return PathBuf::from(url);
    };
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    PathBuf::from(String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updated_moves_to_front_dedups_and_caps() {
        let l: Vec<PathBuf> = ["/a", "/b", "/c"].iter().map(PathBuf::from).collect();
        let u = updated(&l, Path::new("/b"), 20);
        assert_eq!(u, ["/b", "/a", "/c"].iter().map(PathBuf::from).collect::<Vec<_>>());
        assert_eq!(updated(&l, Path::new("/z"), 3).len(), 3);
        assert_eq!(updated(&l, Path::new("/z"), 3)[0], PathBuf::from("/z"));
    }

    #[test]
    fn record_and_read_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("cfg/nimt/recent");
        assert!(read_recent(&f).is_empty());
        let real = d.path().join("real.rs");
        std::fs::write(&real, "x").unwrap();
        record(&f, &real).unwrap();
        record(&f, Path::new("/gone/nope.rs")).unwrap();
        assert_eq!(read_recent(&f)[0], PathBuf::from("/gone/nope.rs"));
        assert_eq!(most_recent_existing(&f), Some(real.clone()));
        for i in 0..30 {
            record(&f, Path::new(&format!("/x/{i}"))).unwrap();
        }
        assert_eq!(read_recent(&f).len(), MAX_RECENT);
    }

    #[test]
    fn urls() {
        assert_eq!(url_to_path("file:///a/b%20c.rs"), PathBuf::from("/a/b c.rs"));
        assert_eq!(url_to_path("/a/b"), PathBuf::from("/a/b"));
        assert_eq!(url_to_path("file:///a/100%"), PathBuf::from("/a/100%"));
    }
}
