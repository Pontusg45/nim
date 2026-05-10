use nimt_core::format::{AstFile, MAGIC};
use nimt_core::Language;
use nimt_core::parser::parse;

#[test]
fn round_trip_preserves_data() {
    let source = include_str!("../../../fixtures/sample.ts");
    let original = parse(source, Language::TypeScript).unwrap();

    let mut buf = Vec::new();
    original.write_to(&mut buf).unwrap();
    let restored = AstFile::read_from(&mut buf.as_slice()).unwrap();

    assert_eq!(original.nodes.len(), restored.nodes.len());
    assert_eq!(original.language, restored.language);
    assert_eq!(original.source_hash, restored.source_hash);
    for (a, b) in original.nodes.iter().zip(restored.nodes.iter()) {
        assert_eq!(a, b);
    }
}

#[test]
fn round_trip_modified_sample() {
    let source = include_str!("../../../fixtures/sample_modified.ts");
    let original = parse(source, Language::TypeScript).unwrap();

    let mut buf = Vec::new();
    original.write_to(&mut buf).unwrap();
    let restored = AstFile::read_from(&mut buf.as_slice()).unwrap();

    assert_eq!(original.nodes.len(), restored.nodes.len());
    for (a, b) in original.nodes.iter().zip(restored.nodes.iter()) {
        assert_eq!(a, b);
    }
}

#[test]
fn bad_magic_bytes_rejected() {
    let mut buf = vec![0u8; 100];
    buf[0..4].copy_from_slice(b"BAD\x00");
    let result = AstFile::read_from(&mut buf.as_slice());
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("magic"));
}

#[test]
fn bad_version_rejected() {
    let mut buf = Vec::new();
    buf.extend_from_slice(&MAGIC);
    buf.extend_from_slice(&99u16.to_le_bytes());
    buf.extend_from_slice(&[0u8; 100]);
    let result = AstFile::read_from(&mut buf.as_slice());
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("version"));
}

#[test]
fn truncated_file_returns_error() {
    let source = include_str!("../../../fixtures/sample.ts");
    let original = parse(source, Language::TypeScript).unwrap();

    let mut buf = Vec::new();
    original.write_to(&mut buf).unwrap();

    let truncated = &buf[..buf.len() / 2];
    let result = AstFile::read_from(&mut &truncated[..]);
    assert!(result.is_err());
}

#[test]
fn read_from_validates_indices() {
    let source = include_str!("../../../fixtures/sample.ts");
    let original = parse(source, Language::TypeScript).unwrap();

    let mut buf = Vec::new();
    original.write_to(&mut buf).unwrap();

    // Corrupt a first_child index: node 0 starts after the header
    // Header: 4 (magic) + 2 (version) + 2 (language) + 32 (hash) + 4 (node_count) = 44 bytes
    // Node 0 layout: kind(2) + flags(1) + identity(4) + parent(4) + first_child(4) + ...
    // first_child offset within node: 2 + 1 + 4 + 4 = 11 bytes from node start
    let first_child_offset = 44 + 11;
    if first_child_offset + 4 <= buf.len() {
        buf[first_child_offset..first_child_offset + 4].copy_from_slice(&999u32.to_le_bytes());
        let result = AstFile::read_from(&mut buf.as_slice());
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("validation"));
    }
}

#[test]
fn empty_ast_round_trips() {
    let original = AstFile::new(Language::TypeScript.id(), [42u8; 32]);
    let mut buf = Vec::new();
    original.write_to(&mut buf).unwrap();
    let restored = AstFile::read_from(&mut buf.as_slice()).unwrap();
    assert_eq!(restored.nodes.len(), 0);
    assert_eq!(restored.language, Language::TypeScript.id());
    assert_eq!(restored.source_hash, [42u8; 32]);
}
