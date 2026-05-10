use nimt_core::Error;

#[test]
fn parse_error_code() {
    let err = Error::Parse("bad syntax".into());
    assert_eq!(err.error_code(), "PARSE_ERROR");
}

#[test]
fn invalid_format_error_code() {
    let err = Error::InvalidFormat("bad magic".into());
    assert_eq!(err.error_code(), "INVALID_FORMAT");
}

#[test]
fn unsupported_language_error_code() {
    let err = Error::UnsupportedLanguage("python".into());
    assert_eq!(err.error_code(), "UNSUPPORTED_LANGUAGE");
}

#[test]
fn validation_error_code() {
    let err = Error::Validation("out of bounds".into());
    assert_eq!(err.error_code(), "VALIDATION_ERROR");
}

#[test]
fn io_error_code() {
    let err = Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, "missing"));
    assert_eq!(err.error_code(), "IO_ERROR");
}
