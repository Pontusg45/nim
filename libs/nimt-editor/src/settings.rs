//! User settings from `~/.config/nimt/settings.json`, the process-wide
//! current copy, and the format-on-save runner.

use crate::reload::FileStamp;
use crate::theme::ThemeKind;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::RwLock;
use std::time::{Duration, Instant};

pub const DEFAULT_FONT_SIZE: f32 = 14.;
pub const MIN_FONT_SIZE: f32 = 8.;
pub const MAX_FONT_SIZE: f32 = 32.;
pub const FORMAT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub font_size: f32,
    pub theme: ThemeKind,
    pub soft_wrap: bool,
    pub tab_size: Option<usize>,
    /// extension -> shell command (stdin -> stdout); `{path}` is substituted.
    pub format_on_save: BTreeMap<String, String>,
    /// extension -> language server command.
    pub lsp: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        let lsp = [
            ("ts", "typescript-language-server --stdio"),
            ("tsx", "typescript-language-server --stdio"),
            ("rs", "rust-analyzer"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        Settings {
            font_size: DEFAULT_FONT_SIZE,
            theme: ThemeKind::Dark,
            soft_wrap: false,
            tab_size: None,
            format_on_save: BTreeMap::new(),
            lsp,
        }
    }
}

pub fn clamp_font(size: f32) -> f32 {
    if size.is_nan() {
        return DEFAULT_FONT_SIZE;
    }
    size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
}

fn str_map(v: &Value) -> Option<BTreeMap<String, String>> {
    let o = v.as_object()?;
    Some(o.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
}

/// Parse settings text. Unknown keys are ignored; a bad value keeps the
/// default and adds to the returned note. Invalid JSON gives all defaults.
pub fn parse(text: &str) -> (Settings, Option<String>) {
    let mut s = Settings::default();
    let v: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return (s, Some(format!("settings.json invalid ({e}); using defaults"))),
    };
    let Some(o) = v.as_object() else {
        return (s, Some("settings.json is not an object; using defaults".into()));
    };
    let mut bad: Vec<&str> = Vec::new();
    if let Some(v) = o.get("font_size") {
        match v.as_f64() {
            Some(n) => s.font_size = clamp_font(n as f32),
            None => bad.push("font_size"),
        }
    }
    if let Some(v) = o.get("theme") {
        match v.as_str().map(str::to_ascii_lowercase).as_deref() {
            Some("dark") => s.theme = ThemeKind::Dark,
            Some("light") => s.theme = ThemeKind::Light,
            _ => bad.push("theme"),
        }
    }
    if let Some(v) = o.get("soft_wrap") {
        match v.as_bool() {
            Some(b) => s.soft_wrap = b,
            None => bad.push("soft_wrap"),
        }
    }
    if let Some(v) = o.get("tab_size") {
        match v.as_u64() {
            Some(n) if (1..=16).contains(&n) => s.tab_size = Some(n as usize),
            _ => bad.push("tab_size"),
        }
    }
    if let Some(v) = o.get("format_on_save") {
        match str_map(v) {
            Some(m) => s.format_on_save = m,
            None => bad.push("format_on_save"),
        }
    }
    if let Some(v) = o.get("lsp") {
        match str_map(v) {
            Some(m) => s.lsp.extend(m),
            None => bad.push("lsp"),
        }
    }
    let note = (!bad.is_empty()).then(|| format!("settings.json: ignored invalid {}", bad.join(", ")));
    (s, note)
}

pub fn settings_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/nimt/settings.json"))
}

/// Load from `path`: a missing file is plain defaults, an unreadable one
/// defaults plus a note.
pub fn load_from(path: &Path) -> (Settings, Option<String>) {
    match std::fs::read_to_string(path) {
        Ok(t) => parse(&t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Settings::default(), None),
        Err(e) => (Settings::default(), Some(format!("cannot read settings.json: {e}"))),
    }
}

/// Set `font_size` in the settings file, keeping every other key.
pub fn save_font_size(path: &Path, size: f32) -> std::io::Result<()> {
    let mut obj = match std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        Some(Value::Object(o)) => o,
        _ => Map::new(),
    };
    obj.insert("font_size".into(), Value::from(size as f64));
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(&Value::Object(obj)).unwrap_or_default();
    std::fs::write(path, text + "\n")
}

// ---- process-wide current settings ----

struct Global {
    settings: Settings,
    stamp: Option<FileStamp>,
    note: Option<String>,
}

static GLOBAL: RwLock<Option<Global>> = RwLock::new(None);

fn with_global<R>(f: impl FnOnce(&mut Global) -> R) -> R {
    let mut g = GLOBAL.write().unwrap_or_else(|e| e.into_inner());
    let g = g.get_or_insert_with(|| {
        let mut gl = Global { settings: Settings::default(), stamp: None, note: None };
        apply_file(&mut gl);
        gl
    });
    f(g)
}

fn apply_file(g: &mut Global) {
    let Some(path) = settings_path() else { return };
    g.stamp = FileStamp::of(&path);
    let (s, note) = load_from(&path);
    crate::theme::set(s.theme);
    g.settings = s;
    g.note = note;
}

pub fn current() -> Settings {
    with_global(|g| g.settings.clone())
}

pub fn font_size() -> f32 {
    with_global(|g| g.settings.font_size)
}

/// The note from the last load (invalid file, ...), for the status bar.
pub fn note() -> Option<String> {
    with_global(|g| g.note.clone())
}

/// Re-read the file when its stamp changed; true when settings changed.
pub fn reload_if_changed() -> bool {
    with_global(|g| {
        let Some(path) = settings_path() else { return false };
        let now = FileStamp::of(&path);
        if now == g.stamp {
            return false;
        }
        let before = g.settings.clone();
        apply_file(g);
        before != g.settings
    })
}

/// Change the font size by `delta` (or reset with `None`) and persist it.
pub fn adjust_font(delta: Option<f32>) {
    with_global(|g| {
        let size = match delta {
            Some(d) => clamp_font(g.settings.font_size + d),
            None => DEFAULT_FONT_SIZE,
        };
        g.settings.font_size = size;
        if let Some(path) = settings_path() {
            match save_font_size(&path, size) {
                Ok(()) => g.stamp = FileStamp::of(&path),
                Err(e) => g.note = Some(format!("cannot save settings.json: {e}")),
            }
        }
    });
}

// ---- format on save ----

/// The command for `path`'s extension, `{path}` replaced by the quoted path.
pub fn format_command(map: &BTreeMap<String, String>, path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?;
    let cmd = map.get(ext)?.trim();
    if cmd.is_empty() {
        return None;
    }
    let quoted = format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"));
    Some(cmd.replace("{path}", &quoted))
}

/// Pipe `text` through `cmd` (run by `sh -c`): stdout on success; an error
/// message on a non-zero exit, spawn failure or timeout.
pub fn run_format(cmd: &str, text: &str, timeout: Duration) -> Result<String, String> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("format: cannot run `{cmd}`: {e}"))?;
    let mut stdin = child.stdin.take();
    let input = text.to_string();
    let writer = std::thread::spawn(move || {
        if let Some(si) = stdin.as_mut() {
            let _ = si.write_all(input.as_bytes());
        }
        drop(stdin);
    });
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_end(&mut s);
        }
        s
    });
    let ereader = std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(o) = err.as_mut() {
            let _ = o.read_to_end(&mut s);
        }
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("format: `{cmd}` timed out after {}s", timeout.as_secs().max(1)));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => break Err(format!("format: {e}")),
        }
    };
    let _ = writer.join();
    let stdout = reader.join().unwrap_or_default();
    let stderr = ereader.join().unwrap_or_default();
    let st = status?;
    if !st.success() {
        let msg = String::from_utf8_lossy(&stderr);
        let msg = msg.lines().next().unwrap_or("").trim();
        return Err(format!("format: `{cmd}` failed ({}){}", st.code().map_or("signal".into(), |c| c.to_string()), if msg.is_empty() { String::new() } else { format!(": {msg}") }));
    }
    String::from_utf8(stdout).map_err(|_| format!("format: `{cmd}` produced non-UTF-8 output"))
}

/// The smallest single replacement turning `old` into `new`
/// (range in `old`, replacement text); None when equal.
pub fn minimal_edit(old: &str, new: &str) -> Option<(std::ops::Range<usize>, String)> {
    if old == new {
        return None;
    }
    let mut p = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(p) || !new.is_char_boundary(p) {
        p -= 1;
    }
    let max = old.len().min(new.len()) - p;
    let mut s = old.bytes().rev().zip(new.bytes().rev()).take_while(|(a, b)| a == b).count().min(max);
    while !old.is_char_boundary(old.len() - s) || !new.is_char_boundary(new.len() - s) {
        s -= 1;
    }
    Some((p..old.len() - s, new[p..new.len() - s].to_string()))
}

/// Where `offset` lands after replacing `range` with `new_len` bytes.
pub fn map_offset(offset: usize, range: &std::ops::Range<usize>, new_len: usize) -> usize {
    if offset <= range.start {
        offset
    } else if offset >= range.end {
        offset - range.len() + new_len
    } else {
        range.start
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let s = Settings::default();
        assert_eq!(s.font_size, 14.0);
        assert_eq!(s.theme, ThemeKind::Dark);
        assert!(!s.soft_wrap && s.tab_size.is_none() && s.format_on_save.is_empty());
        assert_eq!(s.lsp["rs"], "rust-analyzer");
        assert_eq!(s.lsp["ts"], "typescript-language-server --stdio");
        assert_eq!(s.lsp["tsx"], "typescript-language-server --stdio");
    }

    #[test]
    fn parses_known_and_ignores_unknown() {
        let (s, note) = parse(
            r#"{"font_size": 18, "theme": "Light", "soft_wrap": true, "tab_size": 2,
                "format_on_save": {"rs": "rustfmt"}, "lsp": {"py": "pylsp"}, "mystery": 1}"#,
        );
        assert!(note.is_none());
        assert_eq!(s.font_size, 18.0);
        assert_eq!(s.theme, ThemeKind::Light);
        assert!(s.soft_wrap);
        assert_eq!(s.tab_size, Some(2));
        assert_eq!(s.format_on_save["rs"], "rustfmt");
        assert_eq!(s.lsp["py"], "pylsp");
        assert_eq!(s.lsp["rs"], "rust-analyzer");
    }

    #[test]
    fn invalid_gives_defaults_and_note() {
        let (s, note) = parse("{not json");
        assert_eq!(s, Settings::default());
        assert!(note.unwrap().contains("invalid"));
        let (s, note) = parse(r#"{"font_size": "big", "theme": "neon", "tab_size": 0, "soft_wrap": true}"#);
        assert_eq!(s.font_size, 14.0);
        assert!(s.soft_wrap);
        assert!(s.tab_size.is_none());
        let n = note.unwrap();
        assert!(n.contains("font_size") && n.contains("theme") && n.contains("tab_size"));
        assert!(parse("[1]").1.is_some());
    }

    #[test]
    fn missing_file_is_silent_defaults() {
        let d = tempfile::tempdir().unwrap();
        let (s, note) = load_from(&d.path().join("nope.json"));
        assert_eq!(s, Settings::default());
        assert!(note.is_none());
    }

    #[test]
    fn font_clamp() {
        assert_eq!(clamp_font(2.0), MIN_FONT_SIZE);
        assert_eq!(clamp_font(99.0), MAX_FONT_SIZE);
        assert_eq!(clamp_font(15.0), 15.0);
        assert_eq!(clamp_font(f32::NAN), DEFAULT_FONT_SIZE);
        assert_eq!(parse(r#"{"font_size": 100}"#).0.font_size, MAX_FONT_SIZE);
    }

    #[test]
    fn save_font_size_keeps_other_keys() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub/settings.json");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"theme":"light","extra":true}"#).unwrap();
        save_font_size(&p, 17.0).unwrap();
        let (s, _) = load_from(&p);
        assert_eq!((s.font_size, s.theme), (17.0, ThemeKind::Light));
        assert!(std::fs::read_to_string(&p).unwrap().contains("extra"));
    }

    #[test]
    fn format_command_substitutes_path() {
        let mut m = BTreeMap::new();
        m.insert("rs".to_string(), "fmt --stdin-filepath {path}".to_string());
        let c = format_command(&m, Path::new("/a/it's.rs")).unwrap();
        assert_eq!(c, r"fmt --stdin-filepath '/a/it'\''s.rs'");
        assert!(format_command(&m, Path::new("/a/b.ts")).is_none());
        assert!(format_command(&m, Path::new("/a/Makefile")).is_none());
    }

    #[test]
    fn format_pipes_through_cat() {
        assert_eq!(run_format("cat", "hello\nworld\n", FORMAT_TIMEOUT).unwrap(), "hello\nworld\n");
        assert_eq!(run_format("tr a-z A-Z", "abc", FORMAT_TIMEOUT).unwrap(), "ABC");
    }

    #[test]
    fn format_failure_and_timeout() {
        let e = run_format("echo boom >&2; exit 3", "x", FORMAT_TIMEOUT).unwrap_err();
        assert!(e.contains("failed (3)") && e.contains("boom"), "{e}");
        let t = Instant::now();
        let e = run_format("sleep 5", "x", Duration::from_millis(200)).unwrap_err();
        assert!(e.contains("timed out"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(3));
        assert!(run_format("definitely-not-a-command-xyz", "x", FORMAT_TIMEOUT).is_err());
    }

    #[test]
    fn minimal_edit_and_map() {
        assert_eq!(minimal_edit("abc", "abc"), None);
        let (r, t) = minimal_edit("fn a(){}", "fn a() {}").unwrap();
        assert_eq!((r.clone(), t.as_str()), (6..6, " "));
        assert_eq!(map_offset(7, &r, 1), 8);
        assert_eq!(map_offset(2, &r, 1), 2);
        let (r, t) = minimal_edit("héllo", "hello").unwrap();
        assert_eq!(&"héllo"[r], "é");
        assert_eq!(t, "e");
        assert_eq!(minimal_edit("", "x").unwrap().1, "x");
    }

    #[test]
    fn font_metrics_scale() {
        use crate::view::{line_height_for, num_w_for};
        assert_eq!((line_height_for(14.), num_w_for(14.)), (20., 56.));
        assert!(line_height_for(20.) > line_height_for(14.));
        assert!(num_w_for(MAX_FONT_SIZE) > num_w_for(MIN_FONT_SIZE));
    }
}
