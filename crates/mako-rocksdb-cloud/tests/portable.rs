#![cfg(feature = "s3-sim")]
use mako_rocksdb_cloud::{checkpoint, Simulator};
use rocksdb::{DBRecoveryMode, Options, WriteBatch, WriteOptions, DB};

fn strict() -> Options {
    let mut o = Options::default();
    o.set_use_fsync(true);
    o.set_paranoid_checks(true);
    o.set_track_and_verify_wals_in_manifest(true);
    o.set_wal_recovery_mode(DBRecoveryMode::AbsoluteConsistency);
    o
}

#[test]
fn refuses_unscoped_prefixes() {
    for name in ["", ".", "..", "a/../b", "/a", "a/", "a//b", "a?c", "a%2fb"] {
        assert!(Simulator::new(1234, "mako-sim", name).is_err());
    }
}

#[test]
fn multiple_families_survive_cold_reopen_and_portable_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let s3 = Simulator::new(
        std::env::var("MAKO_S3_SIM_PORT")
            .expect("use scripts/run_s3_sim.py")
            .parse()
            .unwrap(),
        "mako-sim",
        &format!("portable-{}", std::process::id()),
    )
    .unwrap();
    let writer = tmp.path().join("writer");
    let copy = tmp.path().join("checkpoint");
    let db = s3.open(&writer, strict(), true).unwrap();
    db.create_cf("users", &strict()).unwrap();
    db.create_cf("__mako_internal_v2", &strict()).unwrap();
    let mut b = WriteBatch::default();
    b.put_cf(&db.cf_handle("users").unwrap(), b"key", b"value");
    b.put_cf(
        &db.cf_handle("__mako_internal_v2").unwrap(),
        b"applied",
        b"100",
    );
    let mut w = WriteOptions::default();
    w.set_sync(true);
    db.write_opt(b, &w).unwrap();
    checkpoint(&db, &copy).unwrap();
    assert!(checkpoint(&db, &copy).is_err());
    drop(db);
    let reader = s3.open(&tmp.path().join("cold"), strict(), false).unwrap();
    let names = DB::list_cf(&strict(), &copy).unwrap();
    assert_eq!(names.len(), 3);
    let plain = DB::open_cf(&strict(), &copy, names).unwrap();
    for db in [reader, plain] {
        assert_eq!(
            db.get_cf(&db.cf_handle("users").unwrap(), b"key")
                .unwrap()
                .unwrap(),
            b"value"
        );
        assert_eq!(
            db.get_cf(&db.cf_handle("__mako_internal_v2").unwrap(), b"applied")
                .unwrap()
                .unwrap(),
            b"100"
        );
    }
    assert!(s3
        .child("missing")
        .unwrap()
        .open(&tmp.path().join("missing"), strict(), false)
        .is_err());
}

#[test]
fn snapshots_and_iterators_keep_the_environment_alive_through_flush_and_close() {
    let tmp = tempfile::tempdir().unwrap();
    let s3 = Simulator::new(
        std::env::var("MAKO_S3_SIM_PORT").unwrap().parse().unwrap(),
        "mako-sim",
        &format!("lifetime-{}", std::process::id()),
    )
    .unwrap();

    // Fail after native preparation transfers the environment to Rust Options.
    // The WAL directory cannot be created under a regular file.
    let file = tmp.path().join("not-a-directory");
    std::fs::write(&file, b"keep").unwrap();
    let mut invalid = strict();
    invalid.set_wal_dir(file.join("wal"));
    let failure = s3
        .child("bad-wal")
        .unwrap()
        .open(&tmp.path().join("partial"), invalid, true)
        .expect_err("WAL directory must fail to open");
    assert!(failure.to_string().contains("not-a-directory"), "{failure}");
    assert_eq!(std::fs::read(file).unwrap(), b"keep");

    for cycle in 0..3 {
        let scope = s3.child(&format!("cycle-{cycle}")).unwrap();
        let writer = tmp.path().join(format!("writer-{cycle}"));
        {
            let db = scope.open(&writer, strict(), true).unwrap();
            db.create_cf("users", &strict()).unwrap();
            let users = db.cf_handle("users").unwrap();
            db.put_cf(&users, b"k", b"old").unwrap();
            db.flush_cf(&users).unwrap();
            let snapshot = db.snapshot();
            let mut rows = snapshot.iterator_cf(&users, rocksdb::IteratorMode::Start);
            db.put_cf(&users, b"k", b"new").unwrap();
            db.flush_cf(&users).unwrap();
            checkpoint(&db, &tmp.path().join(format!("copy-{cycle}"))).unwrap();
            assert_eq!(db.get_cf(&users, b"k").unwrap().unwrap(), b"new");
            assert_eq!(snapshot.get_cf(&users, b"k").unwrap().unwrap(), b"old");
            let (key, value) = rows.next().unwrap().unwrap();
            assert_eq!((&*key, &*value), (b"k".as_slice(), b"old".as_slice()));
            assert!(rows.next().is_none());
        }

        let cold = tmp.path().join(format!("cold-{cycle}"));
        let db = scope.open(&cold, strict(), false).unwrap();
        let users = db.cf_handle("users").unwrap();
        let snapshot = db.snapshot();
        assert_eq!(snapshot.get_cf(&users, b"k").unwrap().unwrap(), b"new");
    }
}
