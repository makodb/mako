use super::*;

fn check(s: &mut Memory, db: Database, tree: Tree) {
    db.integrity_check(
        s,
        &[(1, Kind::Table), (tree.id(), Kind::Index)],
        |_, a, b| compare(a, b),
        |_, _| Ok(()),
    )
    .unwrap();
}

fn metadata(s: &Memory, tree: Tree) -> Vec<u8> {
    let mut key = Database::new([1; 16]).scope_prefix();
    key.push(1);
    key.extend(tree.id().to_be_bytes());
    s.rows[&key].clone()
}

fn nodes(s: &Memory, tree: Tree) -> usize {
    let mut prefix = Database::new([1; 16]).scope_prefix();
    prefix.push(2);
    prefix.extend(tree.id().to_be_bytes());
    prefix.extend_from_slice(&metadata(s, tree)[2..34]);
    prefix.push(0);
    s.rows.keys().filter(|key| key.starts_with(&prefix)).count()
}

fn populated(count: i64) -> (Memory, Database, Tree, Image) {
    let (mut s, db, tree) = setup();
    db.materialize_page_size(&mut s, 512).unwrap();
    let mut expected = Image::new();
    for n in 0..count {
        insert(&mut s, tree, n);
        expected.insert(rowid_key(n).to_vec(), n.to_le_bytes().to_vec());
    }
    (s, db, tree, expected)
}

#[test]
fn rebuild_packs_balanced_trees_and_allows_further_mutation() {
    for count in [0, 1, 7, 15, 16, 30, 31, 127, 128, 255, 256, 511, 512] {
        let (mut s, db, tree, mut expected) = populated(count);
        let before = metadata(&s, tree);
        validate(&s, tree, &expected);
        let old_nodes = nodes(&s, tree);
        assert_eq!(tree.rebuild(&mut s, compare).unwrap(), count as u64);
        let after = metadata(&s, tree);
        assert_ne!(&before[2..34], &after[2..34]);
        validate(&s, tree, &expected);
        assert!(nodes(&s, tree) <= old_nodes, "count={count}");
        assert!(
            u64::from_be_bytes(after[34..].try_into().unwrap())
                <= u64::from_be_bytes(before[34..].try_into().unwrap())
        );
        check(&mut s, db, tree);
        for n in (0..count).step_by(3) {
            assert!(tree.delete(&mut s, &rowid_key(n), compare).unwrap());
            expected.remove(rowid_key(n).as_slice());
        }
        for n in count..count + 20 {
            insert(&mut s, tree, n);
            expected.insert(rowid_key(n).to_vec(), n.to_le_bytes().to_vec());
        }
        validate(&s, tree, &expected);
        check(&mut s, db, tree);
    }
}

#[test]
fn rebuild_compacts_nodes_without_reclaiming_old_views() {
    let (mut s, db, tree, expected) = populated(511);
    let mut old = s.clone();
    let original = s.rows.clone();
    let before = db.page_usage(&mut s).unwrap();
    // A stale connection limit below the current image cannot forbid compaction.
    s.maximum_pages = Some(1);
    let mark = s.savepoint().unwrap();
    tree.rebuild(&mut s, compare).unwrap();
    let after = db.page_usage(&mut s).unwrap();
    assert_eq!(after.allocated, before.allocated);
    assert!(after.free > before.free);
    validate(&s, tree, &expected);
    validate(&old, tree, &expected);
    assert!(nodes(&s, tree) < nodes(&old, tree));
    s.rollback_to(mark).unwrap();
    s.release(mark).unwrap();
    assert_eq!(s.rows, original);
    tree.rebuild(&mut s, compare).unwrap();
    while !db.collect(&mut s, 16).unwrap() {}
    validate(&s, tree, &expected);
    validate(&old, tree, &expected);
    check(&mut s, db, tree);
    check(&mut old, db, tree);
}

#[test]
fn rebuild_write_failure_at_every_step_restores_original_image() {
    let (mut base, db, tree, expected) = populated(17);
    base.clear_trace();
    let mut completed = base.clone();
    tree.rebuild(&mut completed, compare).unwrap();
    let writes = completed.writes.len();
    assert!(writes > 20);
    for step in 1..=writes {
        let mut s = base.clone();
        s.failure = Some(step);
        assert!(
            matches!(tree.rebuild(&mut s, compare), Err(Error::Backend(_))),
            "step={step}"
        );
        assert_eq!(s.rows, base.rows, "step={step}");
        assert!(s.marks.is_empty());
        validate(&s, tree, &expected);
        check(&mut s, db, tree);
    }
}

#[test]
fn rebuild_preserves_chunked_records_and_custom_order() {
    let (mut s, db, tree) = setup();
    db.materialize_page_size(&mut s, 4096).unwrap();
    let reverse = |a: &[u8], b: &[u8]| Ok(b.cmp(a));
    let keys: Vec<_> = (0..20).map(|n| vec![n; 70_001]).collect();
    for key in &keys {
        tree.put(&mut s, key, &vec![key[0]; 130_001], reverse)
            .unwrap();
    }
    let before = s.clone();
    assert_eq!(tree.rebuild(&mut s, reverse).unwrap(), 20);
    for key in &keys {
        let row = tree.seek(&mut s, key, Seek::Ge, reverse).unwrap().unwrap();
        assert_eq!(&row.key, key);
        assert_eq!(row.value, vec![key[0]; 130_001]);
    }
    assert_eq!(tree.first(&mut s).unwrap().unwrap().key, keys[19]);
    assert_eq!(tree.last(&mut s).unwrap().unwrap().key, keys[0]);
    db.integrity_check(
        &mut s,
        &[(1, Kind::Table), (tree.id(), Kind::Index)],
        |id, a, b| {
            if id == 1 {
                compare(a, b)
            } else {
                reverse(a, b)
            }
        },
        |_, _| Ok(()),
    )
    .unwrap();
    for (key, value) in before.rows.iter().filter(|(key, _)| key[22] == 2) {
        assert_eq!(s.rows.get(key), Some(value), "old objects remain intact");
    }
}

#[test]
fn rebuild_rejects_invalid_source_and_comparison_errors() {
    let (base, _, tree, _) = populated(17);
    let mut s = base.clone();
    assert!(matches!(
        tree.rebuild(&mut s, |_, _| Err(Error::Backend("comparison failed"))),
        Err(Error::Backend("comparison failed"))
    ));
    assert_eq!(s.rows, base.rows);
    assert!(matches!(
        tree.rebuild(&mut s, |a, b| Ok(b.cmp(a))),
        Err(Error::Corrupt(_))
    ));
    assert_eq!(s.rows, base.rows);
    let key = s
        .rows
        .keys()
        .find(|key| key[22] == 2 && key[63] == 2)
        .unwrap()
        .clone();
    s.rows.remove(&key);
    let corrupt = s.rows.clone();
    assert!(matches!(
        tree.rebuild(&mut s, compare),
        Err(Error::Corrupt(_))
    ));
    assert_eq!(s.rows, corrupt);
}

#[test]
fn rebuild_cleanup_failure_retains_both_errors() {
    let (mut s, _, tree, _) = populated(17);
    s.failure = Some(3);
    s.rollback_failure = true;
    assert!(matches!(
        tree.rebuild(&mut s, compare),
        Err(Error::Cleanup { .. })
    ));
}

#[test]
fn rebuild_preserves_catalog_table_identities_and_control_metadata() {
    let (mut s, db, index, _) = populated(17);
    let table = db.create_tree(&mut s, Kind::Table).unwrap();
    for tree in [db.catalog(), table] {
        for n in [i64::MIN, -1, 0, i64::MAX] {
            insert(&mut s, tree, n);
        }
    }
    db.write_cookie(&mut s, 1, 100).unwrap();
    db.write_cookie(&mut s, 7, -1).unwrap();
    db.set_auto_vacuum(&mut s, mako_sql_storage::AutoVacuum::Incremental)
        .unwrap();
    let control: Image = s
        .rows
        .iter()
        .filter(|(key, _)| key[22] == 0)
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let index_before = metadata(&s, index);
    for tree in [db.catalog(), table] {
        assert_eq!(tree.rebuild(&mut s, compare).unwrap(), 4);
        assert_eq!(tree.kind(&mut s).unwrap(), Kind::Table);
        for n in [i64::MIN, -1, 0, i64::MAX] {
            let record = tree
                .seek(&mut s, &rowid_key(n), Seek::Ge, compare)
                .unwrap()
                .unwrap();
            assert_eq!(record.key, rowid_key(n));
            assert_eq!(record.value, n.to_le_bytes());
        }
    }
    for (key, value) in control {
        assert_eq!(s.rows[&key], value);
    }
    assert_eq!(metadata(&s, index), index_before);
    db.integrity_check(
        &mut s,
        &[
            (1, Kind::Table),
            (index.id(), Kind::Index),
            (table.id(), Kind::Table),
        ],
        |_, a, b| compare(a, b),
        |_, _| Ok(()),
    )
    .unwrap();
    assert_eq!(
        db.create_tree(&mut s, Kind::Table).unwrap().id(),
        table.id() + 1
    );
}

#[test]
fn database_vacuum_rebuilds_all_trees_and_atomically_applies_format() {
    use mako_sql_storage::AutoVacuum::{Full, Incremental, None};
    for initial in [None, Full, Incremental] {
        for requested in [None, Full, Incremental] {
            let (mut s, db, index, expected) = populated(31);
            db.set_auto_vacuum(&mut s, initial).unwrap();
            db.write_cookie(&mut s, 1, 42).unwrap();
            let catalog_before = metadata(&s, db.catalog());
            let index_before = metadata(&s, index);
            let original = s.rows.clone();
            let mut retained = s.clone();
            let mark = s.savepoint().unwrap();
            let usage = db
                .vacuum(
                    &mut s,
                    &[(1, Kind::Table), (index.id(), Kind::Index)],
                    1024,
                    requested,
                    |_, a, b| compare(a, b),
                )
                .unwrap();
            assert_eq!(usage.free, 0);
            assert_eq!(db.page_size(&mut s).unwrap(), Some(1024));
            assert_eq!(db.auto_vacuum(&mut s).unwrap(), requested);
            assert_eq!(db.read_cookie(&mut s, 1).unwrap(), 42);
            assert_ne!(&metadata(&s, db.catalog())[2..34], &catalog_before[2..34]);
            assert_ne!(&metadata(&s, index)[2..34], &index_before[2..34]);
            validate(&s, index, &expected);
            check(&mut s, db, index);
            check(&mut retained, db, index);
            s.rollback_to(mark).unwrap();
            s.release(mark).unwrap();
            assert_eq!(s.rows, original);
        }
    }
}

#[test]
fn database_vacuum_geometry_can_raise_page_ceiling_but_invalid_schema_cannot_publish() {
    let (mut s, db, tree) = setup();
    db.materialize_page_size(&mut s, 4096).unwrap();
    tree.put(&mut s, &rowid_key(1), &[42; 20_000], compare)
        .unwrap();
    let before = db.page_usage(&mut s).unwrap();
    s.maximum_pages = Some(before.allocated);
    let original = s.rows.clone();
    for roots in [
        vec![(1, Kind::Table)],
        vec![(tree.id(), Kind::Index)],
        vec![(1, Kind::Table), (tree.id(), Kind::Table)],
    ] {
        assert!(matches!(
            db.vacuum(
                &mut s,
                &roots,
                512,
                mako_sql_storage::AutoVacuum::None,
                |_, a, b| compare(a, b)
            ),
            Err(Error::Corrupt(_))
        ));
        assert_eq!(s.rows, original);
    }
    let roots = [(1, Kind::Table), (tree.id(), Kind::Index)];
    assert!(matches!(
        db.vacuum(
            &mut s,
            &roots,
            513,
            mako_sql_storage::AutoVacuum::None,
            |_, a, b| compare(a, b)
        ),
        Err(Error::Invalid(_))
    ));
    assert_eq!(s.rows, original);
    let usage = db
        .vacuum(
            &mut s,
            &roots,
            512,
            mako_sql_storage::AutoVacuum::Full,
            |_, a, b| compare(a, b),
        )
        .unwrap();
    assert!(usage.allocated > before.allocated);
    assert_eq!(usage.free, 0);
    check(&mut s, db, tree);
    assert_eq!(tree.first(&mut s).unwrap().unwrap().value, vec![42; 20_000]);
}

#[test]
fn database_vacuum_failure_at_every_write_undoes_all_trees_and_format() {
    let (mut base, db, tree, _) = populated(8);
    db.catalog()
        .put(&mut base, &rowid_key(1), b"schema record", compare)
        .unwrap();
    let roots = [(1, Kind::Table), (tree.id(), Kind::Index)];
    let vacuum = |s: &mut Memory| {
        db.vacuum(
            s,
            &roots,
            8192,
            mako_sql_storage::AutoVacuum::Incremental,
            |_, a, b| compare(a, b),
        )
    };
    base.clear_trace();
    let mut completed = base.clone();
    vacuum(&mut completed).unwrap();
    for step in 1..=completed.writes.len() {
        let mut s = base.clone();
        s.failure = Some(step);
        assert!(
            matches!(vacuum(&mut s), Err(Error::Backend(_))),
            "step={step}"
        );
        assert_eq!(s.rows, base.rows, "step={step}");
        assert!(s.marks.is_empty());
        check(&mut s, db, tree);
    }
}

#[test]
fn database_vacuum_validates_each_key_pair_once_before_copying() {
    let (mut s, db, tree, expected) = populated(256);
    let roots = [(1, Kind::Table), (tree.id(), Kind::Index)];
    let mut comparisons = 0;
    db.vacuum(
        &mut s,
        &roots,
        4096,
        mako_sql_storage::AutoVacuum::None,
        |_, a, b| {
            comparisons += 1;
            compare(a, b)
        },
    )
    .unwrap();
    assert_eq!(comparisons, expected.len() - 1);
    validate(&s, tree, &expected);
    check(&mut s, db, tree);
}

#[test]
fn database_vacuum_schema_validation_failure_precedes_all_replacements() {
    let (mut s, db, tree, _) = populated(32);
    let original = s.rows.clone();
    s.clear_trace();
    let mut visited = 0;
    let result = db.vacuum_with_validation(
        &mut s,
        &[(1, Kind::Table), (tree.id(), Kind::Index)],
        4096,
        mako_sql_storage::AutoVacuum::None,
        |_, a, b| compare(a, b),
        |id, _| {
            assert_eq!(id, tree.id());
            visited += 1;
            if visited == 32 {
                return Err(Error::Corrupt("invalid SQL record"));
            }
            Ok(())
        },
    );
    assert_eq!(result, Err(Error::Corrupt("invalid SQL record")));
    assert_eq!(visited, 32);
    assert!(s.writes.is_empty());
    assert!(s.marks.is_empty());
    assert_eq!(s.rows, original);
}
