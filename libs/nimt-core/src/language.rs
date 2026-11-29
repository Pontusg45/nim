use std::fmt;
use std::path::Path;
use std::str::FromStr;

/// Supported source languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    TypeScript,
    Tsx,
    Rust,
    JavaScript,
}

impl Language {
    /// Numeric ID stored in the binary `.ast` format.
    pub fn id(self) -> u16 {
        match self {
            Language::TypeScript => 1,
            Language::Tsx => 2,
            Language::Rust => 3,
            Language::JavaScript => 4,
        }
    }

    /// Reconstruct a `Language` from its binary ID.
    pub fn from_id(id: u16) -> crate::Result<Self> {
        match id {
            1 => Ok(Language::TypeScript),
            2 => Ok(Language::Tsx),
            3 => Ok(Language::Rust),
            4 => Ok(Language::JavaScript),
            _ => Err(crate::Error::UnsupportedLanguage(format!(
                "language id {id}"
            ))),
        }
    }

    /// Strictly detect a language from a path's extension.
    pub fn detect(path: &Path) -> Option<Language> {
        match path.extension()?.to_str()? {
            "ts" | "mts" | "cts" => Some(Language::TypeScript),
            "tsx" => Some(Language::Tsx),
            "rs" => Some(Language::Rust),
            "js" | "jsx" | "mjs" | "cjs" => Some(Language::JavaScript),
            _ => None,
        }
    }

    /// Detect language from a file extension.
    ///
    /// Files with a `.tsx` extension map to `Tsx`, `.rs` to `Rust`; everything
    /// else (including no extension) defaults to `TypeScript`.
    pub fn from_extension(path: &Path) -> Self {
        match path.extension().and_then(|e| e.to_str()) {
            Some("tsx") => Language::Tsx,
            Some("rs") => Language::Rust,
            Some("js" | "jsx" | "mjs" | "cjs") => Language::JavaScript,
            _ => Language::TypeScript,
        }
    }
}

impl FromStr for Language {
    type Err = crate::Error;

    fn from_str(s: &str) -> crate::Result<Self> {
        match s {
            "ts" | "typescript" => Ok(Language::TypeScript),
            "tsx" => Ok(Language::Tsx),
            "rs" | "rust" => Ok(Language::Rust),
            "js" | "jsx" | "javascript" => Ok(Language::JavaScript),
            _ => Err(crate::Error::UnsupportedLanguage(format!(
                "unknown language: {s}"
            ))),
        }
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Language::TypeScript => write!(f, "ts"),
            Language::Tsx => write!(f, "tsx"),
            Language::Rust => write!(f, "rs"),
            Language::JavaScript => write!(f, "js"),
        }
    }
}
