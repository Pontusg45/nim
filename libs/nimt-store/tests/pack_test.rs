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
