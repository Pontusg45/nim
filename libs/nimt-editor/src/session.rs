//! Session persistence (open tabs per pane, active tab/pane, expanded tree
//! dirs) plus the pure pane-layout helpers.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The most panes shown side by side.
pub const MAX_PANES: usize = 3;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TabState {
    pub path: PathBuf,
    #[serde(default)]
    pub cursor: usize,
    #[serde(default)]
    pub scroll_line: usize,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PaneState {
    #[serde(default)]
    pub tabs: Vec<TabState>,
    #[serde(default)]
    pub active: usize,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Session {
    #[serde(default)]
    pub panes: Vec<PaneState>,
    #[serde(default)]
    pub active_pane: usize,
    #[serde(default)]
    pub expanded: Vec<PathBuf>,
}

impl Session {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Lenient: garbage gives `None`.
    pub fn from_json(s: &str) -> Option<Session> {
        serde_json::from_str(s).ok()
    }

    /// Drop tabs whose file is gone, empty panes and surplus panes, and
    /// clamp the active indices. Returns the tab count left.
    pub fn prune(&mut self, exists: impl Fn(&Path) -> bool) -> usize {
        for p in &mut self.panes {
            // Remember the active tab's path so removal keeps it active.
            let active_path = p.tabs.get(p.active).map(|t| t.path.clone());
            p.tabs.retain(|t| exists(&t.path));
            p.active = active_path
                .and_then(|a| p.tabs.iter().position(|t| t.path == a))
                .unwrap_or(0)
                .min(p.tabs.len().saturating_sub(1));
        }
        let active_pane_tabs = self.panes.get(self.active_pane).map(|p| p.tabs.len());
        let before = self.active_pane;
        let keep_active = active_pane_tabs.filter(|n| *n > 0).is_some();
        // New index of the active pane after dropping empty ones.
        let new_active = if keep_active {
            self.panes[..before].iter().filter(|p| !p.tabs.is_empty()).count()
        } else {
            0
        };
        self.panes.retain(|p| !p.tabs.is_empty());
        self.panes.truncate(MAX_PANES);
        self.active_pane = new_active.min(self.panes.len().saturating_sub(1));
        self.expanded.retain(|d| exists(d));
        self.panes.iter().map(|p| p.tabs.len()).sum()
    }
}

/// Where a root's session lives: `<root>/.nimt/editor-session.json` for a
/// nimt repo, else `<home>/.config/nimt/sessions/<hash of root>.json`.
pub fn session_file(root: &Path, home: Option<&Path>) -> Option<PathBuf> {
    if root.join(".nimt").is_dir() {
        return Some(root.join(".nimt").join("editor-session.json"));
    }
    // Stable across Rust versions and symlinked spellings of the root.
    let canon = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let digest = blake3::hash(canon.to_string_lossy().as_bytes());
    let name: String = digest.as_bytes()[..8].iter().map(|b| format!("{b:02x}")).collect();
    Some(home?.join(".config/nimt/sessions").join(format!("{name}.json")))
}

/// New index of pane `active` after dropping the panes where `kept` is
/// false: the same pane if kept, else the nearest kept one (earlier wins a tie).
pub fn map_active_pane(active: usize, kept: &[bool]) -> usize {
    let new_ix = |i: usize| kept[..i].iter().filter(|k| **k).count();
    let n = kept.len();
    if n == 0 {
        return 0;
    }
    let active = active.min(n - 1);
    for d in 0..n {
        if active >= d && kept[active - d] {
            return new_ix(active - d);
        }
        if active + d < n && kept[active + d] {
            return new_ix(active + d);
        }
    }
    0
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

pub fn load(file: &Path) -> Option<Session> {
    Session::from_json(&std::fs::read_to_string(file).ok()?)
}

pub fn save(file: &Path, s: &Session) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, s.to_json())?;
    std::fs::rename(&tmp, file)
}

// ---- layout helpers ----

/// Pane that receives a split: a new pane right after `active`, if room.
pub fn split_index(active: usize, len: usize) -> Option<usize> {
    (len < MAX_PANES).then_some(active + 1)
}

/// The neighbouring pane `delta` away, without wrapping.
pub fn neighbour(active: usize, len: usize, delta: isize) -> Option<usize> {
    let t = active as isize + delta;
    (t >= 0 && (t as usize) < len).then_some(t as usize)
}

/// Pane to focus after removing pane `removed` (length before removal).
pub fn focus_after_pane_removal(focused: usize, removed: usize, len: usize) -> usize {
    let new_len = len.saturating_sub(1);
    if new_len == 0 {
        return 0;
    }
    let f = if removed < focused { focused - 1 } else { focused };
    f.min(new_len - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(p: &str) -> TabState {
        TabState { path: PathBuf::from(p), cursor: 3, scroll_line: 7 }
    }

    #[test]
    fn json_round_trip() {
        let s = Session {
            panes: vec![PaneState { tabs: vec![tab("/a"), tab("/b")], active: 1 }],
            active_pane: 0,
            expanded: vec![PathBuf::from("/d")],
        };
        assert_eq!(Session::from_json(&s.to_json()), Some(s));
        assert_eq!(Session::from_json("not json"), None);
        // Missing fields default.
        assert_eq!(Session::from_json("{}"), Some(Session::default()));
    }

    #[test]
    fn prune_skips_missing_and_fixes_indices() {
        let mut s = Session {
            panes: vec![
                PaneState { tabs: vec![tab("/gone"), tab("/a")], active: 0 },
                PaneState { tabs: vec![tab("/gone2")], active: 0 },
                PaneState { tabs: vec![tab("/b"), tab("/c")], active: 1 },
            ],
            active_pane: 2,
            expanded: vec![PathBuf::from("/d"), PathBuf::from("/nodir")],
        };
        let n = s.prune(|p| !p.to_string_lossy().contains("gone") && !p.starts_with("/nodir"));
        assert_eq!(n, 3);
        assert_eq!(s.panes.len(), 2);
        assert_eq!(s.panes[0].tabs, vec![tab("/a")]);
        assert_eq!(s.panes[0].active, 0);
        assert_eq!(s.panes[1].active, 1);
        assert_eq!(s.active_pane, 1); // the third pane is now second
        assert_eq!(s.expanded, vec![PathBuf::from("/d")]);
    }

    #[test]
    fn prune_active_pane_emptied_and_all_missing() {
        let mut s = Session {
            panes: vec![
                PaneState { tabs: vec![tab("/a")], active: 0 },
                PaneState { tabs: vec![tab("/gone")], active: 0 },
            ],
            active_pane: 1,
            expanded: vec![],
        };
        s.prune(|p| p == Path::new("/a"));
        assert_eq!((s.panes.len(), s.active_pane), (1, 0));
        let mut s = Session { panes: vec![PaneState { tabs: vec![tab("/x")], active: 0 }], ..Default::default() };
        assert_eq!(s.prune(|_| false), 0);
        assert!(s.panes.is_empty());
        assert_eq!(s.active_pane, 0);
    }

    #[test]
    fn prune_caps_panes() {
        let panes = (0..5).map(|_| PaneState { tabs: vec![tab("/a")], active: 0 }).collect();
        let mut s = Session { panes, active_pane: 4, expanded: vec![] };
        s.prune(|_| true);
        assert_eq!(s.panes.len(), MAX_PANES);
        assert_eq!(s.active_pane, MAX_PANES - 1);
    }

    #[test]
    fn active_pane_maps_through_dropped_panes() {
        assert_eq!(map_active_pane(2, &[true, false, true]), 1);
        assert_eq!(map_active_pane(1, &[true, false, true]), 0); // dropped: nearest, earlier wins
        assert_eq!(map_active_pane(0, &[false, false, true]), 0);
        assert_eq!(map_active_pane(1, &[false, false, true]), 0);
        assert_eq!(map_active_pane(5, &[true, true]), 1);
        assert_eq!(map_active_pane(0, &[]), 0);
    }

    #[test]
    fn session_file_name_is_stable_hash() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("h");
        let f = session_file(Path::new("/no/such/root"), Some(&home)).unwrap();
        let name = blake3::hash(b"/no/such/root");
        let want: String = name.as_bytes()[..8].iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(f.file_name().unwrap().to_string_lossy(), format!("{want}.json"));
    }

    #[test]
    fn session_file_location() {
        let d = tempfile::tempdir().unwrap();
        let home = PathBuf::from("/home/u");
        let f = session_file(d.path(), Some(&home)).unwrap();
        assert!(f.starts_with(home.join(".config/nimt/sessions")));
        assert_eq!(f, session_file(d.path(), Some(&home)).unwrap()); // stable
        assert_ne!(f, session_file(&d.path().join("x"), Some(&home)).unwrap());
        std::fs::create_dir(d.path().join(".nimt")).unwrap();
        assert_eq!(session_file(d.path(), None).unwrap(), d.path().join(".nimt/editor-session.json"));
        assert_eq!(session_file(&d.path().join("x"), None), None);
    }

    #[test]
    fn save_and_load() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("s/x.json");
        let s = Session { panes: vec![PaneState { tabs: vec![tab("/a")], active: 0 }], active_pane: 0, expanded: vec![] };
        save(&f, &s).unwrap();
        assert_eq!(load(&f), Some(s));
    }

    #[test]
    fn layout_helpers() {
        assert_eq!(split_index(0, 1), Some(1));
        assert_eq!(split_index(1, 2), Some(2));
        assert_eq!(split_index(2, 3), None);
        assert_eq!(neighbour(0, 2, 1), Some(1));
        assert_eq!(neighbour(0, 2, -1), None);
        assert_eq!(neighbour(1, 2, 1), None);
        assert_eq!(focus_after_pane_removal(1, 1, 2), 0);
        assert_eq!(focus_after_pane_removal(2, 0, 3), 1);
        assert_eq!(focus_after_pane_removal(0, 1, 3), 0);
        assert_eq!(focus_after_pane_removal(0, 0, 1), 0);
    }
}
