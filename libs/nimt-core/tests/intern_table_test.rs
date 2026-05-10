use nimt_core::format::{KindTable, StringTable};

#[test]
fn string_table_intern_and_get() {
    let mut table = StringTable::new();
    let id = table.intern("hello");
    assert_eq!(table.get(id), Some("hello"));
}

#[test]
fn string_table_deduplicates() {
    let mut table = StringTable::new();
    let id1 = table.intern("hello");
    let id2 = table.intern("hello");
    assert_eq!(id1, id2);
    assert_eq!(table.len(), 1);
}

#[test]
fn kind_table_intern_and_get() {
    let mut table = KindTable::new();
    let id = table.intern("function_declaration");
    assert_eq!(table.get(id), Some("function_declaration"));
}

#[test]
fn kind_table_deduplicates() {
    let mut table = KindTable::new();
    let id1 = table.intern("identifier");
    let id2 = table.intern("identifier");
    assert_eq!(id1, id2);
    assert_eq!(table.len(), 1);
}

#[test]
fn string_table_multiple_entries() {
    let mut table = StringTable::new();
    let id_a = table.intern("alpha");
    let id_b = table.intern("beta");
    let id_c = table.intern("gamma");
    assert_ne!(id_a, id_b);
    assert_ne!(id_b, id_c);
    assert_eq!(table.len(), 3);
    assert_eq!(table.get(id_a), Some("alpha"));
    assert_eq!(table.get(id_b), Some("beta"));
    assert_eq!(table.get(id_c), Some("gamma"));
}

#[test]
fn kind_table_out_of_bounds_returns_none() {
    let table = KindTable::new();
    assert_eq!(table.get(0), None);
    assert_eq!(table.get(999), None);
}

#[test]
fn string_table_is_empty_when_new() {
    let table = StringTable::new();
    assert!(table.is_empty());
    assert_eq!(table.len(), 0);
}
