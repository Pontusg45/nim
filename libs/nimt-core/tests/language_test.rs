use std::path::Path;

use nimt_core::Language;

#[test]
fn from_str_ts() {
    let lang: Language = "ts".parse().unwrap();
    assert!(matches!(lang, Language::TypeScript));
}

#[test]
fn from_str_typescript() {
    let lang: Language = "typescript".parse().unwrap();
    assert!(matches!(lang, Language::TypeScript));
}

#[test]
fn from_str_tsx() {
    let lang: Language = "tsx".parse().unwrap();
    assert!(matches!(lang, Language::Tsx));
}

#[test]
fn from_str_invalid() {
    let result = "java".parse::<Language>();
    assert!(result.is_err());
}

#[test]
fn detect_extensions() {
    assert_eq!(Language::detect(Path::new("component.tsx")), Some(Language::Tsx));
    assert_eq!(Language::detect(Path::new("module.ts")), Some(Language::TypeScript));
    assert_eq!(Language::detect(Path::new("module.mts")), Some(Language::TypeScript));
    assert_eq!(Language::detect(Path::new("lib.rs")), Some(Language::Rust));
    assert_eq!(Language::detect(Path::new("Makefile")), None);
    assert_eq!(Language::detect(Path::new("foo.py")), None);
}

#[test]
fn id_round_trip_typescript() {
    let lang = Language::TypeScript;
    let id = lang.id();
    let restored = Language::from_id(id).unwrap();
    assert!(matches!(restored, Language::TypeScript));
}

#[test]
fn id_round_trip_tsx() {
    let lang = Language::Tsx;
    let id = lang.id();
    let restored = Language::from_id(id).unwrap();
    assert!(matches!(restored, Language::Tsx));
}

#[test]
fn from_id_invalid() {
    let result = Language::from_id(99);
    assert!(result.is_err());
}

#[test]
fn display_typescript() {
    assert_eq!(Language::TypeScript.to_string(), "ts");
}

#[test]
fn display_tsx() {
    assert_eq!(Language::Tsx.to_string(), "tsx");
}

#[test]
fn id_values() {
    assert_eq!(Language::TypeScript.id(), 1);
    assert_eq!(Language::Tsx.id(), 2);
}
