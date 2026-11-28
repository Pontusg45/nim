use nimt_store::*;
use tempfile::tempdir;

fn count_objects(dir: &std::path::Path) -> usize {
    let mut n = 0;
    for e in std::fs::read_dir(dir.join("objects")).unwrap() {
        n += std::fs::read_dir(e.unwrap().path()).unwrap().count();
    }
    n
}

fn samples() -> Vec<Object> {
    let h = Hash::of(b"x");
    vec![
        Object::Node(NodeObject {
            items: vec![
                CstItem::Open { kind: "program".into() },
                CstItem::Token { kind: "identifier".into(), named: true, leading: " ".into(), text: "a".into() },
                CstItem::Anchor(h),
                CstItem::Close,
            ],
        }),
        Object::File(FileObject::Opaque { bytes: vec![1, 2, 3] }),
        Object::Tree(TreeObject {
            entries: vec![TreeEntry { name: "a.ts".into(), kind: EntryKind::File, executable: false, hash: h }],
        }),
        Object::Change(ChangeObject {
            parents: vec![h],
            root_tree: h,
            change_id: [7; 16],
            author: "me".into(),
            timestamp: 42,
            message: "msg".into(),
            identities: h,
            edits: h,
        }),
        Object::Edits(EditsObject { files: vec![FileEdits { path: "a.ts".into(), edits: vec![] }] }),
    ]
}

#[test]
fn put_get_round_trip() {
    let d = tempdir().unwrap();
    let s = Store::open(d.path()).unwrap();
    for o in samples() {
        let h = s.put(&o).unwrap();
        assert!(s.has(&h));
        assert_eq!(s.get(&h).unwrap(), o);
    }
}

#[test]
fn put_is_idempotent_and_content_addressed() {
    let d = tempdir().unwrap();
    let s = Store::open(d.path()).unwrap();
    let o = &samples()[1];
    let a = s.put(o).unwrap();
    let b = s.put(o).unwrap();
    assert_eq!(a, b);
    assert_eq!(count_objects(d.path()), 1);
}

#[test]
fn hash_hex_round_trip() {
    let h = Hash::of(b"hello");
    let t = h.to_string();
    assert_eq!(t.len(), 64);
    assert_eq!(t.parse::<Hash>().unwrap(), h);
    assert_eq!(h.short().len(), 12);
    assert!("zz".parse::<Hash>().is_err());
}

#[test]
fn missing_object_errors() {
    let d = tempdir().unwrap();
    let s = Store::open(d.path()).unwrap();
    assert!(matches!(s.get(&Hash::of(b"nope")), Err(Error::MissingObject(_))));
}

#[test]
fn objects_are_compressed() {
    let d = tempdir().unwrap();
    let s = Store::open(d.path()).unwrap();
    let h = s.put(&samples()[1]).unwrap();
    let hex = h.to_string();
    let bytes = std::fs::read(d.path().join("objects").join(&hex[..2]).join(&hex[2..])).unwrap();
    assert_eq!(&bytes[..4], &[0x28, 0xB5, 0x2F, 0xFD]);
}

#[test]
fn error_texts() {
    assert_eq!(Error::NothingToCommit.to_string(), "nothing to commit");
    assert_eq!(
        Error::NotARepo("/x".into()).to_string(),
        "not a nimt repository (or any parent): /x"
    );
}

fn sample() -> Object {
    Object::Node(NodeObject { items: vec![CstItem::Close] })
}

fn obj_path(dir: &std::path::Path, h: &Hash) -> std::path::PathBuf {
    let hex = h.to_string();
    dir.join("objects").join(&hex[..2]).join(&hex[2..])
}

#[test]
fn truncated_object_is_repaired_by_put() {
    let d = tempfile::TempDir::new().unwrap();
    let s = Store::open(d.path()).unwrap();
    let h = s.put(&sample()).unwrap();
    let p = obj_path(d.path(), &h);
    let bytes = std::fs::read(&p).unwrap();
    std::fs::write(&p, &bytes[..bytes.len() / 2]).unwrap();
    assert!(s.get(&h).is_err());
    assert_eq!(s.put(&sample()).unwrap(), h);
    assert_eq!(s.get(&h).unwrap(), sample());
}

#[test]
fn tampered_object_is_corrupt() {
    let d = tempfile::TempDir::new().unwrap();
    let s = Store::open(d.path()).unwrap();
    let h = s.put(&sample()).unwrap();
    let other = bincode::serialize(&Object::Node(NodeObject { items: vec![] })).unwrap();
    std::fs::write(obj_path(d.path(), &h), zstd::encode_all(&other[..], 3).unwrap()).unwrap();
    assert!(matches!(s.get(&h), Err(Error::CorruptObject(_))));
    // put repairs it
    s.put(&sample()).unwrap();
    assert_eq!(s.get(&h).unwrap(), sample());
}
