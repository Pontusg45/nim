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

    /// Detect a language from a path's extension, using the spec registry
    /// as the single source of truth. Returns `None` for unknown files.
    pub fn detect(path: &Path) -> Option<Language> {
        let spec = crate::spec::detect(path)?;
        Language::from_id(spec.id).ok()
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
