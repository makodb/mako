use super::*;

fn insert(
    store: &Store,
    worker: &mut Worker,
    rows: impl IntoIterator<Item = Document>,
) -> Result<bool> {
    let clock = Clock::default();
    let group = rows
        .into_iter()
        .enumerate()
        .map(|(i, row)| Ok((i, crate::insert::prepare(&row, &clock, false)?)))
        .collect::<Result<Vec<_>>>()?;
    store.insert_group(worker, "append", "rows", &group, false)
}

fn validate(store: &Store, worker: &mut Worker, count: i32) -> Result<()> {
    let reply = store.validate(
        worker,
        &doc! {"validate":"rows","$db":"append","full":true},
        None,
    )?;
    assert_eq!(reply.get_bool("valid"), Ok(true), "{reply:?}");
    assert_eq!(reply.get_i32("nrecords"), Ok(count));
    Ok(())
}

#[test]
fn ordered_groups_join_both_taller_and_shorter_trees() -> Result<()> {
    let store = Store::in_memory()?;
    let mut worker = store.attach_worker()?;
    let mut next = 0;
    for count in [2, 127, 3, 500, 2, 11] {
        let rows = (next..next + count).map(|id| doc! {"_id":id});
        assert!(insert(&store, &mut worker, rows)?);
        next += count;
        // Full validation checks heights, ordering and physical node counts.
        validate(&store, &mut worker, next)?;
    }
    store.transaction(&mut worker, |tx| {
        for id in [0, 2, 128, 129, next - 1] {
            let (doc, record) = tx.get_with_record("append", "rows", &id.into())?.unwrap();
            assert_eq!(doc.get_i32("_id"), Ok(id));
            assert_eq!(record, Some(i64::from(id) + 1));
        }
        assert!(tx.delete("append", "rows", &128.into())?);
        tx.insert("append", "rows", &doc! {"_id":128})?;
        Ok(())
    })?;
    validate(&store, &mut worker, next)
}

#[test]
fn primary_range_uses_complete_keys_and_rejects_overlaps_and_numeric_aliases() -> Result<()> {
    let store = Store::in_memory()?;
    let mut worker = store.attach_worker()?;
    let rows = |ids: [Bson; 2]| ids.map(|id| doc! {"_id":id});
    assert!(insert(&store, &mut worker, rows([2.into(), 1.into()]))?);
    for pair in [[2.0.into(), 3.into()], [3.into(), 3i64.into()]] {
        assert!(!insert(&store, &mut worker, rows(pair))?);
    }
    let prefix = "x".repeat(9000);
    let long = |suffix| Bson::String(format!("{prefix}{suffix}"));
    for pair in [[long(1), long(2)], [long(3), long(4)]] {
        assert!(insert(&store, &mut worker, rows(pair))?);
    }
    assert!(!insert(&store, &mut worker, rows([long(4), long(5)]))?);
    validate(&store, &mut worker, 6)
}

#[test]
fn failed_unique_secondary_rolls_back_group_and_consumes_record_ids() -> Result<()> {
    let store = Store::in_memory()?;
    let mut worker = store.attach_worker()?;
    let spec = crate::index_spec::normalize(&doc! {"key":{"k":1},"name":"k_1","unique":true})?;
    store.create_indexes(&mut worker, "append", "rows", &[spec])?;
    let rows = |second| [doc! {"_id":1,"k":1}, doc! {"_id":2,"k":second}];
    assert!(!insert(&store, &mut worker, rows(1))?);
    validate(&store, &mut worker, 0)?;
    assert!(insert(&store, &mut worker, rows(2))?);
    validate(&store, &mut worker, 2)?;
    store.transaction(&mut worker, |tx| {
        for id in [1, 2] {
            let (_, record) = tx.get_with_record("append", "rows", &id.into())?.unwrap();
            assert_eq!(record, Some(i64::from(id) + 2));
        }
        Ok(())
    })
}
