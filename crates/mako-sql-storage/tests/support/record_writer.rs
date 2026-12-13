use super::*;
use mako_sql_storage::RecordStream;

fn rows(count: usize) -> Vec<Record> {
    (0..count)
        .map(|n| Record {
            key: rowid_key(n as i64 - 7).to_vec(),
            value: vec![n as u8; if n % 31 == 0 { 70_000 } else { 20 }],
        })
        .collect()
}

#[test]
fn record_writer_resumes_across_tree_heights_and_preserves_retained_views() {
    for count in [0, 1, 15, 16, 31, 255, 256, 1030] {
        let (mut store, database, tree) = setup();
        insert(&mut store, tree, 9999);
        let mut retained = store.clone();
        let old = tree.first(&mut retained).unwrap();
        let input = rows(count);
        let mut writer = tree
            .begin_replace_records(&mut store, count as u64)
            .unwrap();
        for batch in input.chunks(7) {
            let before = store.writes.len();
            for record in batch {
                writer.push(&mut store, record.clone()).unwrap();
            }
            assert!(store.writes.len() > before, "each batch stages records");
            assert_eq!(tree.first(&mut retained).unwrap(), old);
        }
        assert_eq!(writer.remaining(), 0);
        writer.finish(&mut store).unwrap();
        assert!(store.marks.is_empty());
        let mut stream = RecordStream::default();
        let mut actual = Vec::new();
        while let Some(record) = stream.next(&tree, &mut store).unwrap() {
            actual.push(record);
        }
        assert_eq!(actual, input);
        database
            .integrity_check(
                &mut store,
                &[(1, Kind::Table), (tree.id(), Kind::Index)],
                |_, a, b| compare(a, b),
                |_, _| Ok(()),
            )
            .unwrap();
        let completed = store.rows.clone();
        assert!(matches!(
            writer.push(&mut store, rows(1).remove(0)),
            Err(Error::Invalid(_))
        ));
        writer.cancel(&mut store).unwrap();
        assert_eq!(store.rows, completed);
        while !database.collect(&mut store, 16).unwrap() {}
        assert_eq!(tree.first(&mut retained).unwrap(), old);
    }
}

#[test]
fn record_writer_cancel_and_count_errors_restore_the_outer_transaction() {
    for mode in ["cancel", "short", "long"] {
        let (mut store, _, tree) = setup();
        insert(&mut store, tree, 42);
        let outer = store.savepoint().unwrap();
        let before = store.rows.clone();
        let mut writer = tree.begin_replace_records(&mut store, 16).unwrap();
        for record in rows(if mode == "long" { 16 } else { 7 }) {
            writer.push(&mut store, record).unwrap();
        }
        match mode {
            "cancel" => writer.cancel(&mut store).unwrap(),
            "short" => assert!(matches!(writer.finish(&mut store), Err(Error::Invalid(_)))),
            _ => assert!(matches!(
                writer.push(&mut store, rows(1).remove(0)),
                Err(Error::Invalid(_))
            )),
        }
        assert_eq!(store.rows, before, "{mode}");
        assert_eq!(store.marks.len(), 1);
        writer.cancel(&mut store).unwrap();
        assert!(matches!(writer.finish(&mut store), Err(Error::Invalid(_))));
        store.release(outer).unwrap();
    }
}

fn replace(store: &mut Memory, tree: Tree) -> Result<(), &'static str> {
    let mut writer = tree.begin_replace_records(store, 16)?;
    for record in rows(16) {
        writer.push(store, record)?;
    }
    writer.finish(store)
}

#[test]
fn record_writer_undoes_failures_in_every_resumed_write_and_final_publication() {
    let (mut base, _, tree) = setup();
    insert(&mut base, tree, 42);
    base.clear_trace();
    let mut completed = base.clone();
    replace(&mut completed, tree).unwrap();
    for point in 1..=completed.writes.len() {
        let mut failed = base.clone();
        failed.failure = Some(point);
        assert!(replace(&mut failed, tree).is_err(), "write {point}");
        assert_eq!(failed.rows, base.rows, "write {point}");
        assert!(failed.marks.is_empty(), "write {point}");
    }
}

#[test]
fn record_writer_reports_failed_cleanup_and_refuses_resume() {
    let (mut store, _, tree) = setup();
    let mut writer = tree.begin_replace_records(&mut store, 2).unwrap();
    writer.push(&mut store, rows(1).remove(0)).unwrap();
    store.failure = Some(1);
    store.rollback_failure = true;
    assert!(matches!(
        writer.push(&mut store, rows(1).remove(0)),
        Err(Error::Cleanup { .. })
    ));
    store.clear_trace();
    assert!(matches!(
        writer.push(&mut store, rows(1).remove(0)),
        Err(Error::Invalid(_))
    ));
    assert!(store.writes.is_empty());
}
