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
    /// extension -> shell command (stdin -> stdout); `{path}` is replaced by `"$NIMT_PATH"`.
    pub format_on_save: BTreeMap<String, String>,
    /// extension -> language server command.
    pub lsp: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        let lsp = [
            ("ts", "typescript-language-server --stdio"),
            ("tsx", "typescript-language-server --stdio"),
            ("js", "typescript-language-server --stdio"),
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

/// Set `font_size` in the settings file, keeping every other key. An
/// existing file that cannot be read or parsed is left untouched (error).
/// The write is atomic (temp file + rename).
pub fn save_font_size(path: &Path, size: f32) -> std::io::Result<()> {
    // One decimal: 14.1f32 must not be stored as 14.100000190734863.
    let rounded = (size as f64 * 10.0).round() / 10.0;
    save_key(path, "font_size", Value::from(rounded))
}

/// Set one key in the settings file, keeping every other key (same safety
/// rules as `save_font_size`).
pub fn save_key(path: &Path, key: &str, value: Value) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let mut obj = match std::fs::read_to_string(path) {
        Ok(t) => match serde_json::from_str::<Value>(&t) {
            Ok(Value::Object(o)) => o,
            _ => return Err(Error::new(ErrorKind::InvalidData, "existing settings.json is not a valid JSON object")),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Map::new(),
        Err(e) => return Err(e),
    };
    obj.insert(key.into(), value);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(&Value::Object(obj)).unwrap_or_default() + "\n";
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let res = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Persist `size`; returns whether the file's stamp before the write was
/// the one we last loaded (so the post-write stamp may be adopted).
pub fn write_back(path: &Path, size: f32, loaded: Option<FileStamp>) -> std::io::Result<bool> {
    let matched = FileStamp::of(path) == loaded;
    save_font_size(path, size)?;
    Ok(matched)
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

pub fn soft_wrap() -> bool {
    with_global(|g| g.settings.soft_wrap)
}

/// Turn soft wrap on or off and persist it (same write-back path as the
/// font size: a file edited meanwhile is re-read instead of overwritten).
pub fn set_soft_wrap(on: bool) {
    with_global(|g| {
        g.settings.soft_wrap = on;
        if let Some(path) = settings_path() {
            let matched = FileStamp::of(&path) == g.stamp;
            match save_key(&path, "soft_wrap", Value::from(on)) {
                Ok(()) if matched => g.stamp = FileStamp::of(&path),
                Ok(()) => apply_file(g),
                Err(e) => g.note = Some(format!("cannot save settings.json: {e}")),
            }
        }
    });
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
            // save_font_size re-reads the file, so other keys are the latest.
            match write_back(&path, size, g.stamp) {
                Ok(true) => g.stamp = FileStamp::of(&path),
                // The user edited the file meanwhile: pick up their edits.
                Ok(false) => apply_file(g),
                Err(e) => g.note = Some(format!("cannot save settings.json: {e}")),
            }
        }
    });
}

// ---- format on save ----

/// The command for `path`'s extension. `{path}` becomes `"$NIMT_PATH"`
/// (a double-quoted variable reference, safe inside user quotes too); the
/// runner passes the real path in the `NIMT_PATH` environment variable.
pub fn format_command(map: &BTreeMap<String, String>, path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?;
    let cmd = map.get(ext)?.trim();
    if cmd.is_empty() {
        return None;
    }
    Some(substitute_path(cmd))
}

/// Replace each `{path}` with a reference to `$NIMT_PATH` that is safe in
/// its quoting context: `"$NIMT_PATH"` bare, `$NIMT_PATH` inside user double
/// quotes, `'"$NIMT_PATH"'` inside user single quotes.
fn substitute_path(cmd: &str) -> String {
    let (mut out, mut single, mut double) = (String::new(), false, false);
    let mut rest = cmd;
    while let Some(c) = rest.chars().next() {
        if let Some(r) = rest.strip_prefix("{path}") {
            out.push_str(if single {
                "'\"$NIMT_PATH\"'"
            } else if double {
                "$NIMT_PATH"
            } else {
                "\"$NIMT_PATH\""
            });
            rest = r;
            continue;
        }
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '\\' if !single => {
                out.push(c);
                rest = &rest[1..];
                if let Some(n) = rest.chars().next() {
                    out.push(n);
                    rest = &rest[n.len_utf8()..];
                }
                continue;
            }
            _ => {}
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Pipe `text` through `cmd` (run by `sh -c` in its own process group, with
/// `NIMT_PATH` set to `path`): stdout on success; an error message on a
/// non-zero exit, spawn failure or timeout (the whole group is killed).
pub fn run_format(cmd: &str, text: &str, timeout: Duration, path: Option<&Path>) -> Result<String, String> {
    let mut command = Command::new("sh");
    command.arg("-c").arg(cmd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(p) = path {
        command.env("NIMT_PATH", p);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(|e| format!("format: cannot run `{cmd}`: {e}"))?;
    let pgid = child.id() as i32;
    let mut stdin = child.stdin.take();
    let input = text.to_string();
    std::thread::spawn(move || {
        if let Some(si) = stdin.as_mut() {
            let _ = si.write_all(input.as_bytes());
        }
        drop(stdin);
    });
    let (otx, orx) = std::sync::mpsc::channel();
    let (etx, erx) = std::sync::mpsc::channel();
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_end(&mut s);
        }
        let _ = otx.send(s);
    });
    std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(o) = err.as_mut() {
            let _ = o.read_to_end(&mut s);
        }
        let _ = etx.send(s);
    });
    let start = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) if start.elapsed() >= timeout => {
                timed_out = true;
                kill_group(pgid);
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("format: `{cmd}` timed out after {}s", timeout.as_secs().max(1)));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => break Err(format!("format: {e}")),
        }
    };
    // After a kill never wait long on the readers (an escaped grandchild may
    // hold the pipes open); otherwise they finish as the process exits.
    let wait = if timed_out { Duration::from_millis(200) } else { Duration::from_secs(5) };
    let stdout = orx.recv_timeout(wait).unwrap_or_default();
    let stderr = erx.recv_timeout(if timed_out { Duration::ZERO } else { wait }).unwrap_or_default();
    let st = status?;
    if !st.success() {
        let msg = String::from_utf8_lossy(&stderr);
        let msg = msg.lines().next().unwrap_or("").trim();
        return Err(format!("format: `{cmd}` failed ({}){}", st.code().map_or("signal".into(), |c| c.to_string()), if msg.is_empty() { String::new() } else { format!(": {msg}") }));
    }
    String::from_utf8(stdout).map_err(|_| format!("format: `{cmd}` produced non-UTF-8 output"))
}

#[cfg(unix)]
fn kill_group(pgid: i32) {
    // SAFETY: plain syscall; negative pid targets the process group.
    unsafe {
        libc::kill(-pgid, libc::SIGKILL);
    }
}

#[cfg(not(unix))]
fn kill_group(_pgid: i32) {}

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
        assert_eq!(c, r#"fmt --stdin-filepath "$NIMT_PATH""#);
        assert!(format_command(&m, Path::new("/a/b.ts")).is_none());
        assert!(format_command(&m, Path::new("/a/Makefile")).is_none());
    }

    #[test]
    fn format_pipes_through_cat() {
        assert_eq!(run_format("cat", "hello\nworld\n", FORMAT_TIMEOUT, None).unwrap(), "hello\nworld\n");
        assert_eq!(run_format("tr a-z A-Z", "abc", FORMAT_TIMEOUT, None).unwrap(), "ABC");
    }

    #[test]
    fn format_failure_and_timeout() {
        let e = run_format("echo boom >&2; exit 3", "x", FORMAT_TIMEOUT, None).unwrap_err();
        assert!(e.contains("failed (3)") && e.contains("boom"), "{e}");
        let t = Instant::now();
        let e = run_format("sleep 5", "x", Duration::from_millis(200), None).unwrap_err();
        assert!(e.contains("timed out"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(3));
        assert!(run_format("definitely-not-a-command-xyz", "x", FORMAT_TIMEOUT, None).is_err());
    }

    #[test]
    fn format_path_via_env_is_quote_safe() {
        let mut m = BTreeMap::new();
        m.insert("rs".to_string(), "echo {path} | tr -d '\\n'; cat >/dev/null".to_string());
        let p = Path::new("/a/it's $x.rs");
        let c = format_command(&m, p).unwrap();
        assert_eq!(run_format(&c, "x", FORMAT_TIMEOUT, Some(p)).unwrap(), "/a/it's $x.rs");
    }

    #[test]
    fn path_substitution_follows_quote_context() {
        assert_eq!(substitute_path("f {path}"), r#"f "$NIMT_PATH""#);
        assert_eq!(substitute_path(r#"f "{path}""#), r#"f "$NIMT_PATH""#);
        assert_eq!(substitute_path("f '{path}'"), r#"f ''"$NIMT_PATH"''"#);
        let p = Path::new("/a/it's $x \"q\".rs");
        for (tpl, want) in [("echo '{path}'", 1), (r#"echo "{path}""#, 1), ("echo {path}", 1)] {
            let mut m = BTreeMap::new();
            m.insert("rs".to_string(), format!("{tpl} | tr -d '\\n'; cat >/dev/null"));
            let c = format_command(&m, p).unwrap();
            let out = run_format(&c, "x", FORMAT_TIMEOUT, Some(p)).unwrap();
            assert!(out.contains("$x") || want == 0, "{tpl} -> {out}");
        }
    }

    #[test]
    fn timeout_kills_process_group() {
        let d = tempfile::tempdir().unwrap();
        let marker = d.path().join("m");
        let cmd = format!("(sleep 1; touch '{}') & sleep 5", marker.display());
        let t = Instant::now();
        assert!(run_format(&cmd, "", Duration::from_millis(200), None).is_err());
        assert!(t.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!marker.exists(), "grandchild survived the kill");
    }

    #[test]
    fn save_font_size_refuses_bad_file_rounds_and_is_atomic() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(&p, "{not json").unwrap();
        assert!(save_font_size(&p, 15.0).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{not json");
        std::fs::write(&p, "{}").unwrap();
        save_font_size(&p, 14.1).unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().contains("14.1\n") );
        let names: Vec<_> = std::fs::read_dir(d.path()).unwrap().collect();
        assert_eq!(names.len(), 1, "temp file left behind");
    }

    #[test]
    fn write_back_reports_stamp_match() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        std::fs::write(&p, r#"{"theme":"light"}"#).unwrap();
        let stamp = FileStamp::of(&p);
        assert!(write_back(&p, 16.0, stamp).unwrap());
        // The file changed since `stamp`: not adoptable, other keys survive.
        std::fs::write(&p, r#"{"theme":"dark","soft_wrap":true}"#).unwrap();
        assert!(!write_back(&p, 17.0, stamp).unwrap());
        let (s, _) = load_from(&p);
        assert_eq!((s.font_size, s.theme, s.soft_wrap), (17.0, ThemeKind::Dark, true));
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

    #[test]
    fn save_key_sets_soft_wrap_keeping_others() {
        let d = std::env::temp_dir().join(format!("nimt-sw-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("settings.json");
        std::fs::write(&p, r#"{"font_size":17,"theme":"light"}"#).unwrap();
        save_key(&p, "soft_wrap", Value::from(true)).unwrap();
        let (s, _) = load_from(&p);
        assert!(s.soft_wrap);
        assert_eq!((s.font_size, s.theme), (17.0, ThemeKind::Light));
        std::fs::write(&p, "not json").unwrap();
        assert!(save_key(&p, "soft_wrap", Value::from(false)).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
