use super::*;
use mako_sql_storage::{AutoVacuum, ImportFormat, ImportTree, JournalPolicy, RecordStream};

fn original() -> (Memory, Database) {
    let mut store = Memory::default();
    let database = Database::new([81; 16]);
    database
        .initialize_with_policy(&mut store, JournalPolicy::Rollback)
        .unwrap();
    database.materialize_page_size(&mut store, 4096).unwrap();
    for _ in 0..48 {
        let tree = database.create_tree(&mut store, Kind::Table).unwrap();
        tree.put(&mut store, &rowid_key(1), b"old", compare)
            .unwrap();
    }
    database.write_cookie(&mut store, 1, 100).unwrap();
    database.write_cookie(&mut store, 9, 999).unwrap();
    store.clear_trace();
    (store, database)
}

fn inputs(count: usize) -> (Vec<ImportTree>, BTreeMap<i64, Vec<Record>>) {
    let mut table = Vec::new();
    let mut index = Vec::new();
    for n in 0..count {
        table.push(Record {
            key: rowid_key(n as i64 - 7).to_vec(),
            value: vec![n as u8; if n % 31 == 0 { 5000 } else { 20 }],
        });
        let mut key = rowid_key(n as i64).to_vec();
        if n % 37 == 0 {
            key.extend(vec![n as u8; 5000]);
        }
        index.push(Record {
            key,
            value: Vec::new(),
        });
    }
    index.reverse();
    let records = BTreeMap::from([(1, Vec::new()), (17, index), (42, table)]);
    let roots = records
        .iter()
        .map(|(&id, rows)| ImportTree {
            id,
            kind: if id == 17 { Kind::Index } else { Kind::Table },
            records: rows.len() as u64,
        })
        .collect();
    (roots, records)
}

fn import(store: &mut Memory, database: Database, count: usize) -> Result<(), &'static str> {
    import_with_allocation(store, database, count, None)
}

fn import_with_allocation(
    store: &mut Memory,
    database: Database,
    count: usize,
    allocated_pages: Option<u32>,
) -> Result<(), &'static str> {
    let (roots, records) = inputs(count);
    let mut streams: BTreeMap<_, _> = records
        .into_iter()
        .map(|(id, rows)| (id, rows.into_iter()))
        .collect();
    database.replace_contents(
        store,
        &roots,
        ImportFormat {
            page_size: 512,
            auto_vacuum: AutoVacuum::Incremental,
            allocated_pages,
        },
        &[(1, 101), (6, -7)],
        |id, _| Ok(streams.get_mut(&id).unwrap().next()),
    )
}

#[test]
fn import_replaces_all_roots_and_metadata_and_preserves_old_generations() {
    let (mut store, database) = original();
    let mut retained = store.clone();
    let next = database
        .create_tree(&mut retained, Kind::Table)
        .unwrap()
        .id();
    import(&mut store, database, 600).unwrap();
    let (roots, expected) = inputs(600);
    for (&id, rows) in &expected {
        let mut stream = RecordStream::default();
        let mut actual = Vec::new();
        while let Some(record) = stream.next(&database.tree(id), &mut store).unwrap() {
            actual.push(record);
        }
        assert_eq!(&actual, rows);
    }
    assert_eq!(database.tree(2).kind(&mut store), Err(Error::MissingTree));
    assert_eq!(database.read_cookie(&mut store, 1).unwrap(), 101);
    assert_eq!(database.read_cookie(&mut store, 6).unwrap(), -7);
    assert_eq!(database.read_cookie(&mut store, 9).unwrap(), 0);
    assert_eq!(database.page_size(&mut store).unwrap(), Some(512));
    assert_eq!(
        database.auto_vacuum(&mut store).unwrap(),
        AutoVacuum::Incremental
    );
    assert_eq!(
        database.journal_policy(&mut store).unwrap(),
        JournalPolicy::Rollback
    );
    let kinds: Vec<_> = roots.iter().map(|root| (root.id, root.kind)).collect();
    let order = |id, a: &[u8], b: &[u8]| Ok(if id == 17 { b.cmp(a) } else { a.cmp(b) });
    database
        .integrity_check(&mut store, &kinds, order, |_, _| Ok(()))
        .unwrap();
    while !database.collect(&mut store, 16).unwrap() {}
    database
        .integrity_check(&mut store, &kinds, order, |_, _| Ok(()))
        .unwrap();
    assert_eq!(
        database
            .tree(2)
            .first(&mut retained)
            .unwrap()
            .unwrap()
            .value,
        b"old"
    );
    assert_eq!(database.read_cookie(&mut retained, 1).unwrap(), 100);
    assert_eq!(
        database.create_tree(&mut store, Kind::Table).unwrap().id(),
        next
    );
}

#[test]
fn import_undoes_every_destination_write_failure() {
    let (base, database) = original();
    for allocated in [None, Some(100)] {
        let mut completed = base.clone();
        import_with_allocation(&mut completed, database, 3, allocated).unwrap();
        let writes = completed.writes.len();
        for point in 1..=writes {
            let mut failed = base.clone();
            failed.failure = Some(point);
            assert!(
                import_with_allocation(&mut failed, database, 3, allocated).is_err(),
                "write {point}"
            );
            assert_eq!(failed.rows, base.rows, "write {point}");
            assert!(failed.marks.is_empty());
        }
    }
}

#[test]
fn import_undoes_short_long_and_failed_sources_and_capacity_errors() {
    let (base, database) = original();
    let (roots, _) = inputs(3);
    let format = ImportFormat {
        page_size: 512,
        auto_vacuum: AutoVacuum::Full,
        allocated_pages: None,
    };
    for fault in ["short", "long", "read"] {
        let mut failed = base.clone();
        let mut calls = 0;
        let error = database
            .replace_contents(&mut failed, &roots, format, &[], |id, _| {
                if id == 1 {
                    return Ok(None);
                }
                calls += 1;
                match fault {
                    "read" => Err(Error::Backend("source read failure")),
                    "short" => Ok(None),
                    _ => Ok(Some(Record {
                        key: rowid_key(calls).to_vec(),
                        value: vec![],
                    })),
                }
            })
            .unwrap_err();
        assert!(matches!(
            error,
            Error::Invalid(_) | Error::Backend("source read failure")
        ));
        assert_eq!(failed.rows, base.rows, "{fault}");
    }
    let mut full = base.clone();
    full.maximum_pages = Some(3);
    assert_eq!(import(&mut full, database, 3), Err(Error::Full));
    assert_eq!(full.rows, base.rows);
}

#[test]
fn import_validates_root_identity_before_consuming_the_source() {
    let (mut store, database) = original();
    let before = store.rows.clone();
    for roots in [
        vec![],
        vec![ImportTree {
            id: 1,
            kind: Kind::Index,
            records: 0,
        }],
        vec![
            ImportTree {
                id: 1,
                kind: Kind::Table,
                records: 0
            };
            2
        ],
        vec![ImportTree {
            id: i64::MAX,
            kind: Kind::Table,
            records: 0,
        }],
    ] {
        assert!(matches!(
            database.replace_contents(
                &mut store,
                &roots,
                ImportFormat {
                    page_size: 4096,
                    auto_vacuum: AutoVacuum::None,
                    allocated_pages: None,
                },
                &[],
                |_, _| panic!("invalid metadata must not consume source records")
            ),
            Err(Error::Invalid(_))
        ));
        assert_eq!(store.rows, before);
    }
}

#[test]
fn export_enumerates_only_live_roots_without_writes_or_comparisons() {
    let (mut store, database) = original();
    let mut retained = store.clone();
    let roots = database.export_trees(&mut store).unwrap();
    assert_eq!(roots.len(), 49);
    assert_eq!(roots[0].id, 1);
    assert_eq!(roots[0].records, 0);
    assert!(roots[1..]
        .iter()
        .all(|tree| tree.records == 1 && tree.kind == Kind::Table));
    assert!(store.writes.is_empty());
    import(&mut store, database, 600).unwrap();
    store.clear_trace();
    assert_eq!(database.export_trees(&mut store).unwrap(), inputs(600).0);
    assert!(store.writes.is_empty());
    assert_eq!(database.export_trees(&mut retained).unwrap(), roots);
}

#[test]
fn export_rejects_missing_catalog_and_invalid_root_identity_without_writes() {
    let (base, database) = original();
    let mut prefix = database.scope_prefix();
    prefix.push(1);
    let key = |id: i64| [prefix.as_slice(), &id.to_be_bytes()].concat();
    for invalid in [None, Some(0), Some(i64::MAX)] {
        let mut store = base.clone();
        if let Some(id) = invalid {
            store.rows.insert(key(id), store.rows[&key(1)].clone());
        } else {
            store.rows.remove(&key(1));
        }
        let before = store.rows.clone();
        assert!(matches!(
            database.export_trees(&mut store),
            Err(Error::Corrupt(_))
        ));
        assert_eq!(store.rows, before);
        assert!(store.writes.is_empty());
    }
}

#[test]
fn catalog_writer_resumes_tables_and_indexes_without_comparisons() {
    let (mut store, database) = original();
    let mut retained = store.clone();
    let (roots, records) = inputs(600);
    let mut writer = database
        .begin_replace_contents(
            &mut store,
            &roots,
            ImportFormat {
                page_size: 512,
                auto_vacuum: AutoVacuum::Incremental,
                allocated_pages: None,
            },
            &[(1, 101)],
        )
        .unwrap();
    for tree in &roots {
        for batch in records[&tree.id].chunks(13) {
            for record in batch {
                writer.push(&mut store, tree.id, record.clone()).unwrap();
            }
            assert_eq!(database.read_cookie(&mut retained, 1).unwrap(), 100);
        }
        writer.finish_tree(&mut store, tree.id).unwrap();
    }
    writer.finish(&mut store).unwrap();
    assert!(store.marks.is_empty());
    assert_eq!(database.export_trees(&mut store).unwrap(), roots);
    for (id, expected) in records {
        let mut stream = RecordStream::default();
        let mut actual = Vec::new();
        while let Some(record) = stream.next(&database.tree(id), &mut store).unwrap() {
            actual.push(record);
        }
        assert_eq!(actual, expected);
    }
    let kinds: Vec<_> = roots.iter().map(|tree| (tree.id, tree.kind)).collect();
    database
        .integrity_check(
            &mut store,
            &kinds,
            |id, a, b| Ok(if id == 17 { b.cmp(a) } else { a.cmp(b) }),
            |_, _| Ok(()),
        )
        .unwrap();
}

#[test]
fn catalog_writer_cancel_and_protocol_errors_restore_completed_trees_and_metadata() {
    for mode in ["cancel", "short", "order", "unfinished"] {
        let (mut store, database) = original();
        let outer = store.savepoint().unwrap();
        let before = store.rows.clone();
        let (roots, mut records) = inputs(16);
        let mut writer = database
            .begin_replace_contents(
                &mut store,
                &roots,
                ImportFormat {
                    page_size: 512,
                    auto_vacuum: AutoVacuum::Full,
                    allocated_pages: None,
                },
                &[(1, 101)],
            )
            .unwrap();
        writer.finish_tree(&mut store, 1).unwrap();
        writer
            .push(&mut store, 17, records.get_mut(&17).unwrap().remove(0))
            .unwrap();
        match mode {
            "cancel" => writer.cancel(&mut store).unwrap(),
            "short" => assert!(matches!(
                writer.finish_tree(&mut store, 17),
                Err(Error::Invalid(_))
            )),
            "order" => assert!(matches!(
                writer.push(&mut store, 42, records.get_mut(&42).unwrap().remove(0)),
                Err(Error::Invalid(_))
            )),
            _ => assert!(matches!(writer.finish(&mut store), Err(Error::Invalid(_)))),
        }
        assert_eq!(store.rows, before, "{mode}");
        assert_eq!(store.marks.len(), 1);
        writer.cancel(&mut store).unwrap();
        store.release(outer).unwrap();
    }
}

#[test]
fn import_preserves_free_allocation_and_rejects_invalid_or_excessive_capacity() {
    let (base, database) = original();
    let mut compact = base.clone();
    import(&mut compact, database, 3).unwrap();
    let used = database.page_usage(&mut compact).unwrap().allocated;
    let mut retained = base.clone();
    let mut copied = base.clone();
    import_with_allocation(&mut copied, database, 3, Some(used + 7)).unwrap();
    let usage = database.page_usage(&mut copied).unwrap();
    assert_eq!(usage.allocated, used + 7);
    assert_eq!(usage.free, 7);
    assert_eq!(database.page_usage(&mut retained).unwrap().allocated, 49);
    for (allocation, limit) in [(used - 1, None), (used + 7, Some(used + 6))] {
        let mut failed = base.clone();
        failed.maximum_pages = limit;
        let error = import_with_allocation(&mut failed, database, 3, Some(allocation)).unwrap_err();
        if limit.is_some() {
            assert_eq!(error, Error::Full);
        } else {
            assert!(matches!(error, Error::Invalid(_)));
        }
        assert_eq!(failed.rows, base.rows);
        assert!(failed.marks.is_empty());
    }
}
