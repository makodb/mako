use super::*;
use mako_sql_storage::PageUsage;

#[test]
fn deleting_under_a_full_limit_does_not_charge_transient_rebalance_copies() {
    let (mut s, db, tree) = setup();
    for n in 0..300 {
        insert(&mut s, tree, n);
    }
    db.materialize_page_size(&mut s, 512).unwrap();
    let allocated = db.page_usage(&mut s).unwrap().allocated;
    s.maximum_pages = Some(allocated);
    for n in 0..300 {
        assert!(
            tree.delete(&mut s, &rowid_key(n), compare).unwrap(),
            "row {n}"
        );
        assert_eq!(db.page_usage(&mut s).unwrap().allocated, allocated);
        check(&mut s, db, tree);
    }
}

fn check(s: &mut Memory, db: Database, tree: Tree) {
    db.integrity_check(
        s,
        &[(1, Kind::Table), (tree.id(), Kind::Index)],
        |_, a, b| compare(a, b),
        |_, _| Ok(()),
    )
    .unwrap();
}

#[test]
fn page_limit_refuses_growth_without_partial_rows_or_allocation() {
    for size in [512, 4096] {
        let (mut s, db, tree) = setup();
        assert_eq!(
            db.page_usage(&mut s).unwrap(),
            PageUsage {
                allocated: 0,
                free: 0
            }
        );
        db.materialize_page_size(&mut s, size).unwrap();
        s.maximum_pages = Some(2);
        insert(&mut s, tree, 1);
        let before = s.rows.clone();
        assert_eq!(
            tree.put(&mut s, &rowid_key(2), &vec![7; size as usize * 2], compare),
            Err(Error::Full)
        );
        assert_eq!(s.rows, before);
        assert_eq!(
            db.page_usage(&mut s).unwrap(),
            PageUsage {
                allocated: 2,
                free: 0
            }
        );
        assert!(s.marks.is_empty());
        assert_eq!(
            tree.put(&mut s, &rowid_key(1), &vec![8; size as usize * 2], compare),
            Err(Error::Full)
        );
        assert_eq!(s.rows, before);
        check(&mut s, db, tree);
    }
}

#[test]
fn clearing_and_collecting_retired_generations_preserves_reusable_allocation() {
    let (mut s, db, tree) = setup();
    db.materialize_page_size(&mut s, 4096).unwrap();
    tree.put(&mut s, &rowid_key(1), &vec![7; 8192], compare)
        .unwrap();
    let mut old = s.clone();
    let large = db.page_usage(&mut s).unwrap();
    assert_eq!(
        large,
        PageUsage {
            allocated: 4,
            free: 0
        }
    );
    s.maximum_pages = Some(large.allocated);
    assert_eq!(tree.clear(&mut s).unwrap(), 1);
    let cleared = db.page_usage(&mut s).unwrap();
    assert_eq!(
        cleared,
        PageUsage {
            allocated: 4,
            free: 2
        }
    );
    while !db.collect(&mut s, 1).unwrap() {
        assert_eq!(db.page_usage(&mut s).unwrap(), cleared);
    }
    assert_eq!(db.page_usage(&mut s).unwrap(), cleared);
    assert_eq!(db.page_usage(&mut old).unwrap(), large);
    assert_eq!(tree.first(&mut old).unwrap().unwrap().value.len(), 8192);
    tree.put(&mut s, &rowid_key(2), &vec![9; 8192], compare)
        .unwrap();
    assert_eq!(db.page_usage(&mut s).unwrap(), large);
    check(&mut s, db, tree);
}

#[test]
fn dropped_tree_pages_are_reused_by_a_new_identity_without_growth() {
    let (mut s, db, tree) = setup();
    db.materialize_page_size(&mut s, 4096).unwrap();
    s.maximum_pages = Some(2);
    assert!(matches!(
        db.create_tree(&mut s, Kind::Table),
        Err(Error::Full)
    ));
    tree.destroy(&mut s).unwrap();
    assert_eq!(
        db.page_usage(&mut s).unwrap(),
        PageUsage {
            allocated: 2,
            free: 1
        }
    );
    let next = db.create_tree(&mut s, Kind::Index).unwrap();
    assert_ne!(next.id(), tree.id());
    insert(&mut s, next, 7);
    assert_eq!(
        db.page_usage(&mut s).unwrap(),
        PageUsage {
            allocated: 2,
            free: 0
        }
    );
    check(&mut s, db, next);
}

#[test]
fn outer_undo_restores_allocation_but_keeps_the_connection_limit() {
    let (mut s, db, tree) = setup();
    db.materialize_page_size(&mut s, 4096).unwrap();
    let before = s.rows.clone();
    let mark = s.savepoint().unwrap();
    tree.put(&mut s, &rowid_key(1), &vec![7; 8192], compare)
        .unwrap();
    s.maximum_pages = Some(2);
    s.rollback_to(mark).unwrap();
    s.release(mark).unwrap();
    assert_eq!(s.rows, before);
    assert_eq!(s.maximum_pages(), 2);
    assert_eq!(
        tree.put(&mut s, &rowid_key(1), &vec![7; 8192], compare),
        Err(Error::Full)
    );
    assert_eq!(s.rows, before);
    check(&mut s, db, tree);
}

#[test]
fn preexisting_growth_allows_reuse_but_does_not_raise_the_connection_limit_further() {
    let (mut s, db, tree) = setup();
    db.materialize_page_size(&mut s, 4096).unwrap();
    tree.put(&mut s, &rowid_key(1), &vec![7; 8192], compare)
        .unwrap();
    s.maximum_pages = Some(2);
    tree.put(&mut s, &rowid_key(1), &vec![8; 8192], compare)
        .unwrap();
    let before = s.rows.clone();
    assert_eq!(
        tree.put(&mut s, &rowid_key(2), &vec![9; 8192], compare),
        Err(Error::Full)
    );
    assert_eq!(s.rows, before);
    assert_eq!(db.page_usage(&mut s).unwrap().allocated, 4);
    check(&mut s, db, tree);
}

#[test]
fn every_allocation_write_failure_restores_the_original_image_and_outer_mark() {
    let (mut base, db, tree) = setup();
    db.materialize_page_size(&mut base, 4096).unwrap();
    let outer = base.savepoint().unwrap();
    let mut success = base.clone();
    success.clear_trace();
    tree.put(&mut success, &rowid_key(7), &vec![7; 8192], compare)
        .unwrap();
    let count = success.writes.len();
    assert!(count >= 4);
    for nth in 1..=count {
        let mut s = base.clone();
        s.failure = Some(nth);
        assert!(
            matches!(
                tree.put(&mut s, &rowid_key(7), &vec![7; 8192], compare),
                Err(Error::Backend("injected write failure"))
            ),
            "write {nth}"
        );
        assert_eq!(s.rows, base.rows, "write {nth}");
        assert_eq!(s.marks.len(), 1);
        s.rollback_to(outer).unwrap();
        s.release(outer).unwrap();
        check(&mut s, db, tree);
    }
}

#[test]
fn integrity_recomputes_live_bytes_and_checks_the_database_ledger() {
    let (mut base, db, tree) = setup();
    db.materialize_page_size(&mut base, 4096).unwrap();
    insert(&mut base, tree, 7);
    let mut metadata = db.scope_prefix();
    metadata.push(1);
    metadata.extend(tree.id().to_be_bytes());
    let mut wrong_bytes = base.clone();
    *wrong_bytes
        .rows
        .get_mut(&metadata)
        .unwrap()
        .last_mut()
        .unwrap() ^= 1;
    let mut ledger = db.scope_prefix();
    ledger.extend([0, 3]);
    let mut wrong_used = base.clone();
    wrong_used.rows.get_mut(&ledger).unwrap()[7] = 0;
    let mut missing = base.clone();
    missing.rows.remove(&ledger);
    for mut s in [wrong_bytes, wrong_used, missing] {
        let before = s.rows.clone();
        assert!(matches!(
            db.integrity_check(
                &mut s,
                &[(1, Kind::Table), (tree.id(), Kind::Index)],
                |_, a, b| compare(a, b),
                |_, _| Ok(())
            ),
            Err(Error::Corrupt(_))
        ));
        assert_eq!(s.rows, before);
    }
}

#[test]
fn initial_geometry_rebases_raw_tree_charges_and_refuses_an_insufficient_limit() {
    let (mut s, db, tree) = setup();
    tree.put(&mut s, &rowid_key(1), &vec![7; 8192], compare)
        .unwrap();
    let before = s.rows.clone();
    s.maximum_pages = Some(3);
    assert_eq!(db.materialize_page_size(&mut s, 512), Err(Error::Full));
    assert_eq!(s.rows, before);
    db.materialize_page_size(&mut s, 8192).unwrap();
    assert_eq!(
        db.page_usage(&mut s).unwrap(),
        PageUsage {
            allocated: 3,
            free: 0
        }
    );
    check(&mut s, db, tree);
}
