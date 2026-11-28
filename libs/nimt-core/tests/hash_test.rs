use nimt_core::format::{
    compute_source_hash, compute_shape_hash, KindTable, StringTable,
};
use nimt_core::Language;
use nimt_core::parser::parse;

#[test]
fn string_table_intern_and_get() {
    let mut st = StringTable::new();
    let id = st.intern("hello");
    assert_eq!(st.get(id), Some("hello"));
}

#[test]
fn string_table_deduplicates() {
    let mut st = StringTable::new();
    let id1 = st.intern("foo");
    let id2 = st.intern("foo");
    assert_eq!(id1, id2);
    assert_eq!(st.len(), 1);
}

#[test]
fn string_table_multiple_entries() {
    let mut st = StringTable::new();
    let a = st.intern("a");
    let b = st.intern("b");
    assert_ne!(a, b);
    assert_eq!(st.get(a), Some("a"));
    assert_eq!(st.get(b), Some("b"));
    assert_eq!(st.len(), 2);
}

#[test]
fn string_table_out_of_bounds() {
    let st = StringTable::new();
    assert_eq!(st.get(0), None);
    assert_eq!(st.get(999), None);
}

#[test]
fn kind_table_intern_and_get() {
    let mut kt = KindTable::new();
    let id = kt.intern("program");
    assert_eq!(kt.get(id), Some("program"));
}

#[test]
fn kind_table_deduplicates() {
    let mut kt = KindTable::new();
    let id1 = kt.intern("function");
    let id2 = kt.intern("function");
    assert_eq!(id1, id2);
}

#[test]
fn source_hash_deterministic() {
    let hash1 = compute_source_hash(b"let x = 1;");
    let hash2 = compute_source_hash(b"let x = 1;");
    assert_eq!(hash1, hash2);
}

#[test]
fn source_hash_differs_for_different_input() {
    let hash1 = compute_source_hash(b"let x = 1;");
    let hash2 = compute_source_hash(b"let x = 2;");
    assert_ne!(hash1, hash2);
}

#[test]
fn shape_hash_deterministic() {
    let h1 = compute_shape_hash("a", b"", &[], &[1, 2, 3]);
    let h2 = compute_shape_hash("a", b"", &[], &[1, 2, 3]);
    assert_eq!(h1, h2);
}

#[test]
fn shape_hash_changes_with_children() {
    let h1 = compute_shape_hash("a", b"", &[], &[1, 2, 3]);
    let h2 = compute_shape_hash("a", b"", &[], &[1, 2, 4]);
    assert_ne!(h1, h2);
}

#[test]
fn shape_hash_changes_with_kind() {
    let h1 = compute_shape_hash("a", b"", &[], &[1]);
    let h2 = compute_shape_hash("b", b"", &[], &[1]);
    assert_ne!(h1, h2);
}

#[test]
fn shape_hash_changes_with_identity() {
    let h1 = compute_shape_hash("a", b"foo", &[], &[]);
    let h2 = compute_shape_hash("a", b"bar", &[], &[]);
    assert_ne!(h1, h2);
}

#[test]
fn parsed_root_hash_same_for_same_source() {
    let source = include_str!("../../../fixtures/sample.ts");
    let ast1 = parse(source, Language::TypeScript).unwrap();
    let ast2 = parse(source, Language::TypeScript).unwrap();
    assert_eq!(ast1.nodes[0].shape_hash, ast2.nodes[0].shape_hash);
}

#[test]
fn parsed_root_hash_differs_for_different_source() {
    let source1 = include_str!("../../../fixtures/sample.ts");
    let source2 = include_str!("../../../fixtures/sample_modified.ts");
    let ast1 = parse(source1, Language::TypeScript).unwrap();
    let ast2 = parse(source2, Language::TypeScript).unwrap();
    assert_ne!(ast1.nodes[0].shape_hash, ast2.nodes[0].shape_hash);
}
