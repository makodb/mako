use mako_rocksdb_store::{versioned::Put, BlobOp, BlockLayout, Durability, RocksBlobs};
use std::{path::Path, sync::Arc};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::distributed::DistributedTerm;
use sto_core::clock::MakoTimestamp;
use sto_rocksdb::{
    distributed::{Prefix, Row},
    Database, Position, Table, METADATA_COLUMN_FAMILY,
};
fn schema() -> Vec<Table> {
    vec![
        Table {
            id: 1,
            name: "default".into(),
        },
        Table {
            id: 2,
            name: "orders".into(),
        },
    ]
}
fn native(path: &Path, create: bool) -> RocksBlobs {
    RocksBlobs::open_rows(
        path,
        METADATA_COLUMN_FAMILY,
        Durability::Sync,
        BlockLayout::Default,
        create,
    )
    .unwrap()
}

// Build and inspect bytes independently of the production row codec.
fn seed(db: &RocksBlobs, family: &str, key: &[u8], value: &[u8]) {
    let mut bytes = vec![0; 20];
    bytes.extend_from_slice(&1u64.to_be_bytes());
    bytes.push(1);
    bytes.extend_from_slice(value);
    db.write_versioned(
        &[Put {
            family,
            key,
            timestamp: [0; 16],
            value: &bytes,
        }],
        METADATA_COLUMN_FAMILY,
        &[],
    )
    .unwrap();
}
fn native_read(db: &RocksBlobs, family: &str, key: &[u8]) -> Option<Vec<u8>> {
    db.read_at(family, key, [255; 16], |raw| {
        let bytes = raw.unwrap();
        assert!(bytes.len() >= 29);
        assert_ne!(&bytes[20..28], &[0; 8]);
        match bytes[28] {
            1 => Some(bytes[29..].to_vec()),
            0 if bytes.len() == 29 => None,
            _ => panic!("invalid native value"),
        }
    })
    .unwrap()
}
fn fixture(path: &Path) {
    fixture_case(path, "original")
}
fn fixture_case(path: &Path, case: &str) {
    let db = native(path, true);
    db.ensure_family("orders").unwrap();
    seed(
        &db,
        if case == "moved" { "orders" } else { "default" },
        b"",
        if case == "changed" {
            b"changed"
        } else {
            b"empty"
        },
    );
    seed(&db, "default", b"\0\xff", b"binary\0\xff");
    seed(&db, "orders", b"\0\xff", b"other");
}
fn open(path: &Path) -> Arc<Database> {
    Database::open_distributed_with_tables(path, 7, true, &schema()).unwrap()
}
fn read(db: &Arc<Database>, table: u64, key: &[u8]) -> Option<Vec<u8>> {
    let mut worker = db.attach_worker().unwrap();
    let mut tx = worker.begin().unwrap();
    tx.get(table, key).unwrap()
}
// Verify the physical inventory as well as the logical readback. Both
// families started with generation-1 seed rows at timestamp zero.
fn check_layout(raw: &Arc<RocksBlobs>) {
    let snapshot = raw.snapshot().unwrap();
    let time = MakoTimestamp::new(1, 0, 1).unwrap().to_be_bytes();
    for (family, expected) in [
        (
            "default",
            vec![
                (b"".as_slice(), [0; 16], 1, 1),
                (b"\0\xff".as_slice(), time, 2, 0),
                (b"\0\xff", [0; 16], 1, 1),
            ],
        ),
        (
            "orders",
            vec![
                (b"\0\xff".as_slice(), time, 2, 1),
                (b"\0\xff", [0; 16], 1, 1),
            ],
        ),
    ] {
        let mut seen = Vec::new();
        snapshot
            .scan_versions::<sto_rocksdb::Error>(family, b"", None, |key, value, suffix| {
                assert_eq!(suffix, &value[..16]);
                assert_eq!(&value[16..20], &[0; 4]);
                let generation = u64::from_be_bytes(value[20..28].try_into().unwrap());
                seen.push((
                    key.to_vec(),
                    <[u8; 16]>::try_from(suffix).unwrap(),
                    generation,
                    value[28],
                ));
                Ok(true)
            })
            .unwrap();
        assert_eq!(seen.len(), expected.len());
        for ((key, ts, generation, tag), (k, t, g, v)) in seen.iter().zip(expected) {
            assert_eq!((key.as_slice(), *ts, *generation, *tag), (k, t, g, v));
        }
    }
    // No generation, commit time or history side entries in a distributed DB.
    snapshot
        .scan_cf(
            METADATA_COLUMN_FAMILY,
            b"",
            None,
            false,
            usize::MAX,
            &mut |key, _| {
                assert!(
                    !matches!(key, [0, 6 | 9 | 15, ..]),
                    "legacy side key {key:?}"
                );
                Ok(true)
            },
        )
        .unwrap();
}

#[test]
fn native_families_round_trip_and_checkpoint_publication() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("native");
    fixture(&path);
    let db = open(&path);
    assert_ne!(db.initial_state_id().unwrap(), [0; 32]);
    let initial = db.initial_state_id().unwrap();
    assert_eq!(read(&db, 1, b""), Some(b"empty".to_vec()));
    assert_eq!(read(&db, 2, b"\0\xff"), Some(b"other".to_vec()));
    assert_eq!(db.count(1).unwrap(), 2);
    assert_eq!(db.distributed_page(1, None, 10).unwrap().0.len(), 2);
    let prefix = Prefix {
        position: Position { index: 1, term: 1 },
        fingerprint: [5; 32],
    };
    db.apply_distributed(
        Some(&prefix),
        &[
            Row {
                table: 1,
                key: b"\0\xff".to_vec(),
                value: None,
                commit_time: CommitTime::new(
                    MakoTimestamp::new(1, 0, 1).unwrap(),
                    DistributedTerm::new(0).unwrap(),
                ),
            },
            Row {
                table: 2,
                key: b"\0\xff".to_vec(),
                value: Some(b"updated".to_vec()),
                commit_time: CommitTime::new(
                    MakoTimestamp::new(1, 0, 1).unwrap(),
                    DistributedTerm::new(0).unwrap(),
                ),
            },
        ],
        &vec![(b"protocol".to_vec(), b"state".to_vec())],
    )
    .unwrap();
    assert_eq!(db.count(1).unwrap(), 1);
    assert!(db
        .distributed_page(1, None, 10)
        .unwrap()
        .0
        .iter()
        .any(|r| r.key == b"\0\xff" && r.value.is_none()));
    let checkpoint = root.path().join("checkpoint");
    db.create_checkpoint(&checkpoint, prefix.position).unwrap();
    drop(db);
    let raw = Arc::new(native(&path, false));
    check_layout(&raw);
    assert_eq!(native_read(&raw, "default", b""), Some(b"empty".to_vec()));
    assert_eq!(native_read(&raw, "default", b"\0\xff"), None);
    assert_eq!(
        native_read(&raw, "orders", b"\0\xff"),
        Some(b"updated".to_vec())
    );
    assert!(raw.has_family(METADATA_COLUMN_FAMILY));
    drop(raw);
    let target = root.path().join("target");
    fixture(&target);
    let db = open(&target);
    db.publish_checkpoint(&checkpoint, prefix.position).unwrap();
    assert_eq!(db.initial_state_id().unwrap(), initial);
    drop(db);
    let raw = Arc::new(native(&target, false));
    check_layout(&raw);
    assert_eq!(
        native_read(&raw, "orders", b"\0\xff"),
        Some(b"updated".to_vec())
    );
    drop(raw);
    let db = open(&target);
    assert_eq!(db.applied().unwrap(), prefix.position);
    assert_eq!(
        db.distributed_metadata().unwrap(),
        vec![(b"protocol".to_vec(), b"state".to_vec())]
    );
}
#[test]
fn unsupported_mako_directory_is_rejected_without_conversion_or_overwrite() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("old");
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("CURRENT"), b"generation-0").unwrap();
    let generation = path.join("generation-0");
    let old = RocksBlobs::open_strict(&generation, Durability::Sync).unwrap();
    old.write_families(&[(
        "default",
        BlobOp::Put {
            key: &[0, 0],
            val: b"STORDB01",
        },
    )])
    .unwrap();
    drop(old);
    assert!(Database::open_distributed_with_tables(&path, 7, true, &schema()).is_err());
    assert_eq!(
        std::fs::read(path.join("CURRENT")).unwrap(),
        b"generation-0"
    );
    assert!(!path.symlink_metadata().unwrap().file_type().is_symlink());
    assert!(!sto_rocksdb::control_path(&path).join("ADOPTING").exists());
    let old = RocksBlobs::open_existing_strict(&generation, Durability::Sync).unwrap();
    assert_eq!(
        old.get_cf("default", &[0, 0]).unwrap().as_deref(),
        Some(b"STORDB01".as_slice())
    );
}

#[test]
fn initial_state_binds_family_placement_and_values_independent_of_schema_order() {
    let root = tempfile::tempdir().unwrap();
    let mut identities = Vec::new();
    for case in ["original", "reordered", "moved", "changed"] {
        let path = root.path().join(case);
        fixture_case(&path, case);
        let mut tables = schema();
        if case == "reordered" {
            tables.reverse();
        }
        let db = Database::open_distributed_with_tables(&path, 7, true, &tables).unwrap();
        identities.push(db.initial_state_id().unwrap());
    }
    assert_eq!(identities[0], identities[1]);
    assert_ne!(identities[0], identities[2]);
    assert_ne!(identities[0], identities[3]);
    assert_ne!(identities[2], identities[3]);
}
#[test]
fn unsupported_rows_reserved_families_and_wrong_schema_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    for case in [
        "large-key",
        "large-value",
        "reserved",
        "schema",
        "live-writer",
    ] {
        let path = root.path().join(case);
        fixture(&path);
        let db = native(&path, false);
        if case == "reserved" {
            db.ensure_metadata(METADATA_COLUMN_FAMILY, BlockLayout::Default)
                .unwrap();
        }
        if case.starts_with("large") {
            seed(
                &db,
                "orders",
                &vec![
                    b'k';
                    if case == "large-key" {
                        sto_core::limits::MAX_KEY + 1
                    } else {
                        1
                    }
                ],
                &vec![
                    b'v';
                    if case == "large-value" {
                        sto_core::limits::MAX_VALUE + 1
                    } else {
                        1
                    }
                ],
            );
        }
        if case == "live-writer" {
            assert!(Database::open_distributed_with_tables(&path, 7, true, &schema()).is_err());
        }
        drop(db);
        if case == "live-writer" {
            drop(open(&path));
            continue;
        }
        let tables = if case == "schema" {
            vec![schema()[0].clone()]
        } else {
            schema()
        };
        assert!(
            Database::open_distributed_with_tables(&path, 7, true, &tables).is_err(),
            "{case}"
        );
        assert!(!path.symlink_metadata().unwrap().file_type().is_symlink());
        let raw = native(&path, false);
        assert_eq!(
            native_read(&raw, "orders", b"\0\xff"),
            Some(b"other".to_vec())
        );
        drop(raw);
        assert!(!sto_rocksdb::control_path(&path).join("ADOPTING").exists());
        if case == "schema" {
            assert_eq!(read(&open(&path), 2, b"\0\xff"), Some(b"other".to_vec()));
        }
    }
}
#[test]
#[cfg(feature = "test-hooks")]
fn adoption_crash_child() {
    if let Some(path) = std::env::var_os("STO_ROCKS_ADOPTION_PATH") {
        let _db = open(Path::new(&path));
        panic!("crash point missed");
    }
}
#[test]
#[cfg(feature = "test-hooks")]
fn interrupted_adoption_resumes_and_keeps_native_data() {
    for point in ["moved", "metadata", "ready", "selector"] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("db");
        fixture(&path);
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "adoption_crash_child", "--nocapture"])
            .env("STO_ROCKS_ADOPTION_PATH", &path)
            .env("STO_ROCKS_ADOPTION_CRASH", point)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(86), "{point}");
        let db = open(&path);
        assert_eq!(read(&db, 1, b""), Some(b"empty".to_vec()));
        assert_eq!(read(&db, 2, b"\0\xff"), Some(b"other".to_vec()));
        assert_eq!(db.count(1).unwrap(), 2);
        assert_eq!(db.distributed_page(1, None, 10).unwrap().0.len(), 2);
    }
}

#[test]
fn scalar_timestamp_metadata_is_rejected_without_changing_user_rows() {
    for format in [b"STORDB02".as_slice(), b"STORDBA2"] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("old-native");
        let db = open(&path);
        drop(db);
        let raw = native(&path, false);
        seed(&raw, "default", b"raw-key", b"raw-value");
        raw.write_families(&[(
            METADATA_COLUMN_FAMILY,
            BlobOp::Put {
                key: &[0, 0],
                val: format,
            },
        )])
        .unwrap();
        drop(raw);
        assert!(Database::open_distributed_with_tables(&path, 7, true, &schema()).is_err());
        let raw = native(&path, false);
        assert_eq!(
            native_read(&raw, "default", b"raw-key").as_deref(),
            Some(b"raw-value".as_slice())
        );
        assert_eq!(
            raw.get_cf(METADATA_COLUMN_FAMILY, &[0, 0])
                .unwrap()
                .as_deref(),
            Some(format)
        );
    }
}

fn inventory(path: &Path) -> std::collections::BTreeMap<std::ffi::OsString, Vec<u8>> {
    std::fs::read_dir(path)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (entry.file_name(), std::fs::read(entry.path()).unwrap())
        })
        .collect()
}

#[test]
fn an_unmanaged_history_low_is_refused_without_moving_the_seed() {
    for family in ["default", "orders"] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("seed");
        let raw = native(&path, true);
        raw.ensure_family("orders").unwrap();
        seed(&raw, family, b"key", b"value");
        raw.advance_history(family, MakoTimestamp::new(1, 0, 1).unwrap().to_be_bytes())
            .unwrap();
        drop(raw);
        let before = inventory(&path);
        let err = Database::open_distributed_with_tables(&path, 7, true, &schema())
            .err()
            .unwrap();
        assert!(matches!(
            err,
            sto_rocksdb::Error::InvalidCommand("cannot adopt a seed with an unowned history low")
        ));
        assert_eq!(inventory(&path), before);
        assert!(!sto_rocksdb::control_path(&path).exists());
    }
}

#[test]
fn bytewise_databases_are_refused_before_conversion() {
    for managed in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("old");
        let control = sto_rocksdb::control_path(&path);
        let old_path = if managed {
            std::fs::create_dir(&control).unwrap();
            std::fs::write(control.join("CURRENT"), b"generation-0").unwrap();
            control.join("generation-0")
        } else {
            path.clone()
        };
        let raw = RocksBlobs::open_strict(&old_path, Durability::Sync).unwrap();
        raw.ensure_family("orders").unwrap();
        if managed {
            raw.ensure_family(METADATA_COLUMN_FAMILY).unwrap();
        }
        raw.write_families(&[(
            "default",
            BlobOp::Put {
                key: b"raw",
                val: b"unchanged",
            },
        )])
        .unwrap();
        drop(raw);
        let before = inventory(&old_path);
        let err = Database::open_distributed_with_tables(&path, 7, true, &schema())
            .err()
            .unwrap();
        assert!(
            err.to_string().contains("plain RocksDB is unsupported"),
            "{err}"
        );
        assert_eq!(inventory(&old_path), before);
        assert!(!control.join("ADOPTING").exists());
        assert!(!control.join("LOCK").exists());
        if managed {
            assert_eq!(
                std::fs::read(control.join("CURRENT")).unwrap(),
                b"generation-0"
            );
            assert_eq!(std::fs::read_dir(&control).unwrap().count(), 2);
            assert!(path.symlink_metadata().is_err());
        } else {
            assert!(!control.exists());
        }
    }
}

#[test]
fn dynamic_timestamped_families_support_concurrent_readers_and_compaction() {
    let root = tempfile::tempdir().unwrap();
    let open = |create| {
        Arc::new(
            RocksBlobs::open_rows(
                root.path(),
                METADATA_COLUMN_FAMILY,
                Durability::Wal,
                BlockLayout::LargeValues,
                create,
            )
            .unwrap(),
        )
    };
    let db = open(true);
    db.ensure_metadata(METADATA_COLUMN_FAMILY, BlockLayout::LargeValues)
        .unwrap();
    db.ensure_family("docs").unwrap();
    let key = b"doc\0\xff";
    let families = ["default", "docs"];
    let put = |n: u8| {
        let mut ts = [0; 16];
        ts[15] = n;
        let mut value = ts.to_vec();
        value.extend_from_slice(&0u32.to_be_bytes());
        value.extend_from_slice(&u64::from(n).to_be_bytes());
        value.push(1);
        value.resize(29 + 8192, n);
        let puts = families.map(|family| Put {
            family,
            key,
            timestamp: ts,
            value: &value,
        });
        db.write_versioned(
            &puts,
            METADATA_COLUMN_FAMILY,
            &[BlobOp::Put { key, val: &[n] }],
        )
        .unwrap();
    };
    put(1);
    db.flush().unwrap();
    let pin = db.snapshot().unwrap();
    put(2);
    db.flush().unwrap();
    for family in families {
        pin.read_at(family, key, [255; 16], |v| {
            assert_eq!(&v.unwrap()[29..], &[1; 8192])
        })
        .unwrap();
    }
    assert_eq!(
        pin.get_cf(METADATA_COLUMN_FAMILY, key).unwrap().unwrap(),
        [1]
    );
    drop(pin);
    drop(db);
    let db = open(false);
    std::thread::scope(|scope| {
        let db = &db;
        for family in families {
            scope.spawn(move || {
                let view = db.snapshot().unwrap();
                for i in 0..64 {
                    let n = 1 + i % 2;
                    let mut ts = [0; 16];
                    ts[15] = n;
                    view.read_at(family, key, ts, |v| {
                        assert_eq!(&v.unwrap()[29..], &[n; 8192])
                    })
                    .unwrap();
                    let mut seen = 0;
                    view.scan_at::<mako_rocksdb_store::BlobError>(
                        family,
                        (b"", Some(b"z")),
                        n == 1,
                        ts,
                        |k, v, suffix| {
                            assert_eq!(k, key);
                            assert_eq!(&v[..16], ts);
                            assert_eq!(&v[29..], &[n; 8192]);
                            assert_eq!(suffix, ts);
                            seen += 1;
                            Ok(true)
                        },
                    )
                    .unwrap();
                    assert_eq!(seen, 1);
                }
            });
        }
        for family in families {
            db.snapshot()
                .unwrap()
                .compact_range_cf(family, b"", b"z")
                .unwrap();
        }
    });
    assert_eq!(
        db.get_cf(METADATA_COLUMN_FAMILY, key).unwrap().unwrap(),
        [2]
    );
}

#[test]
fn prior_format_at_position_zero_is_refused_before_writable_recovery() {
    for sync in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("db");
        let db = Database::open_distributed_with_tables(&path, 7, sync, &schema()).unwrap();
        assert_eq!(db.applied().unwrap(), Position::default());
        drop(db);
        for comparator in [false, true] {
            let raw = native(&path, false);
            let mut format = if sync { b"STORDB03" } else { b"STORDBA3" }.to_vec();
            format.extend_from_slice(&7u64.to_be_bytes());
            if comparator {
                format.extend_from_slice(b"mako.Hlc128BE.v1");
            }
            raw.write_families(&[(
                METADATA_COLUMN_FAMILY,
                BlobOp::Put {
                    key: &[0, 0],
                    val: &format,
                },
            )])
            .unwrap();
            drop(raw);
            let before = inventory(&path);
            let error = Database::open_distributed_with_tables(&path, 7, sync, &schema())
                .err()
                .expect("retired format accepted");
            assert!(error.to_string().contains("format"), "{error}");
            assert_eq!(inventory(&path), before);
        }
    }
}

#[test]
fn current_checkpoint_marker_cannot_hide_a_retired_idle_generation() {
    let root = tempfile::tempdir().unwrap();
    let db = open(&root.path().join("db"));
    let path = root.path().join("checkpoint");
    let image = db.checkpoint(&path).unwrap();
    assert_eq!(image.position, Position::default());
    let raw = native(&path, false);
    let mut bytes = raw
        .get_cf(METADATA_COLUMN_FAMILY, &[0, 0])
        .unwrap()
        .unwrap();
    assert_eq!(&bytes[..8], b"STORDB04");
    bytes[..8].copy_from_slice(b"STORDB03");
    raw.write_families(&[(
        METADATA_COLUMN_FAMILY,
        BlobOp::Put {
            key: &[0, 0],
            val: &bytes,
        },
    )])
    .unwrap();
    drop(raw);
    let before = inventory(&path);
    let error = sto_rocksdb::recovery::Evidence::checkpoint(&path, 7, true, image.position, true)
        .err()
        .expect("retired idle image accepted");
    assert!(error.to_string().contains("format"), "{error}");
    assert_eq!(inventory(&path), before);
}
