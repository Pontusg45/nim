use nimt_store::*;
use std::fs;
use tempfile::TempDir;

fn sample(i: u32) -> Object {
    Object::File(FileObject::Opaque { bytes: format!("object {i}\n").into_bytes() })
}

#[test]
fn batch_writes_one_pack_and_reads_back() {
    let d = TempDir::new().unwrap();
    let s = Store::open(d.path()).unwrap();
    s.begin();
    let hs: Vec<Hash> = (0..50).map(|i| s.put(&sample(i)).unwrap()).collect();
    // Visible before finish.
    assert_eq!(s.get(&hs[3]).unwrap(), sample(3));
    s.finish().unwrap();
    let st = s.stats().unwrap();
    assert_eq!((st.packs, st.packed_objects, st.loose_objects), (1, 50, 0));
    // A fresh handle reads from the pack.
    let s2 = Store::open(d.path()).unwrap();
    for (i, h) in hs.iter().enumerate() {
        assert_eq!(s2.get(h).unwrap(), sample(i as u32));
        assert!(s2.has(h));
    }
    // Re-putting a packed object writes nothing new.
    s2.put(&sample(1)).unwrap();
    assert_eq!(s2.stats().unwrap().loose_objects, 0);
}

#[test]
fn aborted_batch_writes_nothing() {
    let d = TempDir::new().unwrap();
    let s = Store::open(d.path()).unwrap();
    let r: Result<()> = s.batch(|| {
        s.put(&sample(1))?;
        Err(Error::NothingToCommit)
    });
    assert!(r.is_err());
    assert_eq!(s.stats().unwrap(), StoreStats::default());
}

#[test]
fn gc_folds_loose_and_packs() {
    let d = TempDir::new().unwrap();
    let s = Store::open(d.path()).unwrap();
    let loose = s.put(&sample(0)).unwrap();
    let mut hs = vec![loose];
    for k in 0..3 {
        s.begin();
        hs.push(s.put(&sample(10 + k)).unwrap());
        s.finish().unwrap();
    }
    assert_eq!(s.stats().unwrap().packs, 3);
    assert_eq!(s.gc().unwrap(), 4);
    let st = s.stats().unwrap();
    assert_eq!((st.packs, st.packed_objects, st.loose_objects), (1, 4, 0));
    let s2 = Store::open(d.path()).unwrap();
    for h in &hs {
        assert!(s2.get(h).is_ok());
    }
}

#[test]
fn commits_write_packs_and_old_repos_open() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    fs::write(d.path().join("a.ts"), "let x = 1;\n").unwrap();
    r.commit("one", "t").unwrap();
    fs::write(d.path().join("a.ts"), "let x = 2;\n").unwrap();
    let h = r.commit("two", "t").unwrap();
    let st = r.store().stats().unwrap();
    assert_eq!(st.loose_objects, 0);
    assert_eq!(st.packs, 2);
    assert_eq!(fs::read_to_string(d.path().join(".nimt/format")).unwrap().trim(), "3");
    let r2 = Repo::open(d.path()).unwrap();
    assert_eq!(r2.read_file(Some(h), "a.ts").unwrap().unwrap(), b"let x = 2;\n");
    // A format-2 repo (loose objects only) still opens.
    fs::write(d.path().join(".nimt/format"), "2\n").unwrap();
    assert!(Repo::open(d.path()).is_ok());
    fs::write(d.path().join(".nimt/format"), "9\n").unwrap();
    assert!(matches!(Repo::open(d.path()), Err(Error::UnsupportedFormat { .. })));
}

#[test]
fn similar_objects_are_delta_compressed() {
    let d = TempDir::new().unwrap();
    let s = Store::open(d.path()).unwrap();
    let big: String = (0..20_000).map(|i| format!("line {i} {}\n", i * 7919 % 10007)).collect();
    let v1 = Object::File(FileObject::Opaque { bytes: big.clone().into_bytes() });
    let v2 = Object::File(FileObject::Opaque { bytes: big.replace("line 5000 ", "line FIVE ").into_bytes() });
    s.begin();
    let h1 = s.put(&v1).unwrap();
    s.finish().unwrap();
    let one = s.stats().unwrap().pack_bytes;
    s.begin();
    let mut prev = h1;
    let mut hs = vec![];
    for k in 0..3 {
        let v = Object::File(FileObject::Opaque { bytes: big.replace(&format!("line {k}0 "), "changed ").into_bytes() });
        prev = s.put_with_base(&v, Some(prev)).unwrap();
        hs.push((prev, v));
    }
    let h2 = s.put_with_base(&v2, Some(h1)).unwrap();
    s.finish().unwrap();
    let all = s.stats().unwrap().pack_bytes;
    assert!(all - one < one / 10, "deltas should be small: first {one}, rest {}", all - one);
    let s2 = Store::open(d.path()).unwrap();
    assert_eq!(s2.get(&h2).unwrap(), v2);
    for (h, v) in &hs {
        assert_eq!(&s2.get(h).unwrap(), v);
    }
    // gc keeps deltas readable.
    s2.gc().unwrap();
    let s3 = Store::open(d.path()).unwrap();
    assert_eq!(s3.get(&h2).unwrap(), v2);
    assert_eq!(s3.get(&hs[2].0).unwrap(), hs[2].1);
}

#[test]
fn consolidate_bounds_pack_count() {
    let d = TempDir::new().unwrap();
    let s = Store::open(d.path()).unwrap();
    let mut hs = vec![];
    for k in 0..10 {
        s.begin();
        for j in 0..(if k == 0 { 20 } else { 2 }) {
            hs.push(s.put(&sample(k * 100 + j)).unwrap());
        }
        s.finish().unwrap();
    }
    assert!(s.consolidate(4).unwrap());
    // The 20-object pack stays; the small ones are merged.
    let packs = s.stats().unwrap().packs;
    assert!((2..=6).contains(&packs), "{packs}");
    while s.consolidate(4).unwrap() {}
    assert!(s.stats().unwrap().packs <= 4);
    let s2 = Store::open(d.path()).unwrap();
    for h in &hs {
        assert!(s2.get(h).is_ok());
    }
}

#[test]
fn another_process_pack_is_found_and_gc_keeps_corrupt_loose() {
    let d = TempDir::new().unwrap();
    let a = Store::open(d.path()).unwrap();
    let b = Store::open(d.path()).unwrap();
    b.begin();
    let h = b.put(&sample(7)).unwrap();
    b.finish().unwrap();
    assert_eq!(a.get(&h).unwrap(), sample(7), "rescan on miss");
    // A corrupt loose file is not deleted by gc, and a batch replaces it.
    let bad = a.put(&sample(8)).unwrap();
    let hex = bad.to_string();
    let p = d.path().join("objects").join(&hex[..2]).join(&hex[2..]);
    fs::write(&p, b"junk").unwrap();
    a.gc().unwrap();
    assert!(p.exists());
    a.begin();
    a.put(&sample(8)).unwrap();
    a.finish().unwrap();
    assert_eq!(Store::open(d.path()).unwrap().get(&bad).unwrap(), sample(8));
}

#[test]
fn find_prefix_in_packs_and_loose() {
    let d = TempDir::new().unwrap();
    let s = Store::open(d.path()).unwrap();
    let loose = s.put(&sample(1)).unwrap();
    s.begin();
    let packed: Vec<Hash> = (2..40).map(|i| s.put(&sample(i)).unwrap()).collect();
    s.finish().unwrap();
    for h in packed.iter().chain([&loose]) {
        let hex = h.to_string();
        assert!(s.find_prefix(&hex[..6]).unwrap().contains(h));
        assert_eq!(s.find_prefix(&hex.to_uppercase()).unwrap(), vec![*h]);
    }
    assert!(s.find_prefix("zz").unwrap().is_empty());
}

#[test]
fn large_batches_flush_early_and_abort_removes_them() {
    let d = TempDir::new().unwrap();
    let s = Store::open(d.path()).unwrap();
    s.set_batch_flush(100);
    s.begin();
    let hs: Vec<Hash> = (0..30).map(|i| s.put(&sample(i)).unwrap()).collect();
    assert!(s.stats().unwrap().packs > 1, "flushed while open");
    for (i, h) in hs.iter().enumerate() {
        assert_eq!(s.get(h).unwrap(), sample(i as u32));
    }
    s.abort();
    assert_eq!(s.stats().unwrap().packs, 0);
    assert!(s.get(&hs[0]).is_err());
    s.begin();
    let kept: Vec<Hash> = (0..30).map(|i| s.put(&sample(i)).unwrap()).collect();
    s.finish().unwrap();
    let s2 = Store::open(d.path()).unwrap();
    assert!(kept.iter().all(|h| s2.get(h).is_ok()));
}

#[test]
fn gc_prune_keeps_reachable_history_only() {
    let d = TempDir::new().unwrap();
    let r = Repo::init(d.path()).unwrap();
    let big: String = (0..5000).map(|i| format!("row {i}\n")).collect();
    fs::write(d.path().join("a.ts"), "let x = 1;\n").unwrap();
    fs::write(d.path().join("data.txt"), &big).unwrap();
    let one = r.commit("one", "t").unwrap();
    fs::write(d.path().join("a.ts"), "let x = 2;\n").unwrap();
    fs::write(d.path().join("data.txt"), big.replace("row 7\n", "ROW\n")).unwrap();
    let two = r.commit("two", "t").unwrap();
    let orphan = r.store().put(&sample(999)).unwrap();
    let (kept, dropped) = r.gc_prune().unwrap();
    assert!(kept > 0 && dropped >= 1, "kept {kept} dropped {dropped}");
    let r2 = Repo::open(d.path()).unwrap();
    assert!(r2.store().get(&orphan).is_err());
    assert_eq!(r2.read_file(Some(one), "a.ts").unwrap().unwrap(), b"let x = 1;\n");
    assert_eq!(r2.read_file(Some(two), "data.txt").unwrap().unwrap(), big.replace("row 7\n", "ROW\n").as_bytes());
    assert_eq!(r2.read_file(Some(one), "data.txt").unwrap().unwrap(), big.as_bytes());
    assert_eq!(r2.blame(&two, "a.ts", HistoryOptions::default()).unwrap().len(), 1);
}

#[test]
fn pack_index_records_object_kinds() {
    use nimt_store::store::kind;
    let d = TempDir::new().unwrap();
    let s = Store::open(d.path()).unwrap();
    let big: String = (0..5000).map(|i| format!("row {i}\n")).collect();
    let v1 = Object::File(FileObject::Opaque { bytes: big.clone().into_bytes() });
    let v2 = Object::File(FileObject::Opaque { bytes: big.replace("row 9\n", "nine\n").into_bytes() });
    s.begin();
    let h1 = s.put(&v1).unwrap();
    let h2 = s.put_with_base(&v2, Some(h1)).unwrap();
    let t = s.put(&Object::Tree(TreeObject { entries: vec![] })).unwrap();
    s.finish().unwrap();
    let s2 = Store::open(d.path()).unwrap();
    assert_eq!(s2.packed_kind(&h1), Some(kind::FILE_OPAQUE));
    assert_eq!(s2.packed_kind(&h2), Some(kind::FILE_OPAQUE), "delta entries keep their kind");
    assert_eq!(s2.packed_kind(&t), Some(kind::TREE));
    assert_eq!(s2.get(&h2).unwrap(), v2);
}
