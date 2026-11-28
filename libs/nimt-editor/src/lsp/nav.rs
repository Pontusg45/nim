//! URIs, definition locations and hover text.

use serde_json::Value;
use std::path::{Path, PathBuf};

/// `file:///...` URI of an absolute path.
pub fn path_to_uri(p: &Path) -> String {
    let mut out = String::from("file://");
    for &b in p.to_string_lossy().as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Path of a `file://` URI (`None` for other schemes).
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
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
    String::from_utf8(out).ok().map(PathBuf::from)
}

/// A definition target (character in the server's encoding).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    pub line: u32,
    pub character: u32,
}

fn one(v: &Value) -> Option<Location> {
    // Location, or LocationLink (prefer the selection range).
    let (uri, range) = match v.get("targetUri") {
        Some(u) => (u.as_str()?, v.get("targetSelectionRange").or_else(|| v.get("targetRange"))?),
        None => (v.get("uri")?.as_str()?, v.get("range")?),
    };
    let s = range.get("start")?;
    Some(Location {
        path: uri_to_path(uri)?,
        line: s.get("line")?.as_u64()? as u32,
        character: s.get("character")?.as_u64()? as u32,
    })
}

/// Locations of a definition result (`Location | Location[] | LocationLink[] | null`).
pub fn parse_locations(v: &Value) -> Vec<Location> {
    match v {
        Value::Array(a) => a.iter().filter_map(one).collect(),
        Value::Null => Vec::new(),
        v => one(v).into_iter().collect(),
    }
}

/// Plain text of a hover result (markdown is shown as is, code fences
/// dropped).
pub fn hover_text(v: &Value) -> Option<String> {
    fn part(v: &Value) -> Option<String> {
        match v {
            Value::String(s) => Some(s.clone()),
            Value::Object(o) => o.get("value").and_then(Value::as_str).map(str::to_string),
            _ => None,
        }
    }
    let c = v.get("contents")?;
    let raw = match c {
        Value::Array(a) => a.iter().filter_map(part).collect::<Vec<_>>().join("\n\n"),
        c => part(c)?,
    };
    let text: Vec<&str> = raw.lines().filter(|l| !l.trim_start().starts_with("```")).collect();
    let text = text.join("\n").trim().to_string();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn uri_round_trip() {
        let p = Path::new("/tmp/a b/é日.rs");
        let u = path_to_uri(p);
        assert_eq!(u, "file:///tmp/a%20b/%C3%A9%E6%97%A5.rs");
        assert_eq!(uri_to_path(&u).unwrap(), p);
        assert_eq!(uri_to_path("file:///x/y.rs").unwrap(), Path::new("/x/y.rs"));
        assert_eq!(uri_to_path("untitled:Foo"), None);
        // A stray percent at the end is kept.
        assert_eq!(uri_to_path("file:///a%2").unwrap(), Path::new("/a%2"));
    }

    #[test]
    fn locations() {
        let r = json!({"start": {"line": 4, "character": 3}, "end": {"line": 4, "character": 9}});
        let loc = json!({"uri": "file:///a.rs", "range": r});
        let link = json!({"targetUri": "file:///b.rs", "targetRange": {"start": {"line": 0, "character": 0}, "end": {"line": 9, "character": 0}},
            "targetSelectionRange": r});
        assert_eq!(parse_locations(&loc), vec![Location { path: "/a.rs".into(), line: 4, character: 3 }]);
        let both = parse_locations(&json!([loc, link]));
        assert_eq!(both.len(), 2);
        assert_eq!(both[1], Location { path: "/b.rs".into(), line: 4, character: 3 });
        assert!(parse_locations(&json!(null)).is_empty());
    }

    #[test]
    fn hover_forms() {
        let md = json!({"contents": {"kind": "markdown", "value": "```rust\nfn foo()\n```\n\nDoes foo."}});
        assert_eq!(hover_text(&md).unwrap(), "fn foo()\n\nDoes foo.");
        assert_eq!(hover_text(&json!({"contents": "plain"})).unwrap(), "plain");
        assert_eq!(
            hover_text(&json!({"contents": [{"language": "rust", "value": "x: i32"}, "note"]})).unwrap(),
            "x: i32\n\nnote"
        );
        assert_eq!(hover_text(&json!({"contents": ""})), None);
        assert_eq!(hover_text(&json!(null)), None);
    }
}
