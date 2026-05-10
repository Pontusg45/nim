use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("parse error: {0}")]
    Parse(String),

    #[error("invalid .ast file: {0}")]
    InvalidFormat(String),

    #[error("unsupported language: {0}")]
    UnsupportedLanguage(String),

    #[error("validation error: {0}")]
    Validation(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl Error {
    pub fn error_code(&self) -> &'static str {
        match self {
            Error::Parse(_) => "PARSE_ERROR",
            Error::InvalidFormat(_) => "INVALID_FORMAT",
            Error::UnsupportedLanguage(_) => "UNSUPPORTED_LANGUAGE",
            Error::Validation(_) => "VALIDATION_ERROR",
            Error::Io(_) => "IO_ERROR",
        }
    }

    pub fn is_server_error(&self) -> bool {
        matches!(self, Error::Io(_))
    }
}
