use super::*;

fn record(tx: &mut DocumentTransaction<'_>, id: i32) -> Result<Vec<u8>> {
    let metadata = tx.metadata("sequence", "rows", false)?.unwrap();
    tx.key_for_record(&metadata, &id.into())
}

fn generation(tx: &mut DocumentTransaction<'_>, id: i32) -> Result<Option<Vec<u8>>> {
    let key = record(tx, id)?;
    Ok(tx.inner.get(tx.table, &record_generation_key(&key)?)?)
}

fn sequence(tx: &mut DocumentTransaction<'_>) -> Result<[u8; 12]> {
    decode(&tx.inner.get(tx.table, &KEY)?.unwrap())
}

#[test]
fn pending_batches_reserve_generations_without_rewinding_or_reusing_committed_ids() {
    let dir = tempfile::tempdir().unwrap();
    let run = |store: Arc<Store>| -> Result<Generation> {
        let mut worker = store.attach_worker()?;
        let insert = |w: &mut Worker, coll: &str, id: i32| -> Result<Generation> {
            store.transaction(w, |tx| {
                tx.insert("sequence", coll, &doc! {"_id":id})?;
                sequence(tx)
            })
        };
        for coll in ["a", "b", "c"] {
            insert(&mut worker, coll, 0)?;
        }
        let before = store.transaction(&mut worker, sequence)?;
        let mut a = store.begin_batch(&mut worker)?;
        let b = store.begin_batch(&mut worker)?;
        // The first allocation must see newer commits even from an old view.
        let outside = insert(&mut worker, "c", 1)?;
        worker.attach_batch(a);
        let first = insert(&mut worker, "a", 1)?;
        a = worker.take_batch();
        worker.attach_batch(b);
        let second = insert(&mut worker, "b", 1)?;
        let b = worker.take_batch();
        assert!(before < outside && outside < first && first < second);
        assert_eq!(store.transaction(&mut worker, sequence)?, outside);
        assert_eq!(store.reservations.0.lock().unwrap().len(), 2);
        // A second statement in the same batch replaces its reservation.
        worker.attach_batch(a);
        let third = insert(&mut worker, "a", 2)?;
        let a = worker.take_batch();
        assert!(second < third);
        assert_eq!(store.reservations.0.lock().unwrap().len(), 2);
        store.commit_batch(&mut worker, a, |_| Ok(()))?;
        store.commit_batch(&mut worker, b, |_| Ok(()))?;
        assert_eq!(store.transaction(&mut worker, sequence)?, third);
        store.transaction(&mut worker, |tx| {
            for (coll, id, expected) in [("a", 1, first), ("a", 2, third), ("b", 1, second)] {
                let metadata = tx.metadata("sequence", coll, false)?.unwrap();
                let key = tx.key_for_record(&metadata, &Bson::Int32(id))?;
                assert_eq!(
                    tx.inner.get(tx.table, &record_generation_key(&key)?)?,
                    Some(expected.to_vec())
                );
            }
            Ok(())
        })?;
        let aborted = store.begin_batch(&mut worker)?;
        worker.attach_batch(aborted);
        insert(&mut worker, "a", 3)?;
        drop(worker.take_batch());
        assert!(store.reservations.0.lock().unwrap().is_empty());
        assert_eq!(store.transaction(&mut worker, sequence)?, third);
        Ok(third)
    };
    run(Store::in_memory().unwrap()).unwrap();
    let last = run(Store::open(dir.path()).unwrap()).unwrap();
    let store = Store::open(dir.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    assert_eq!(store.transaction(&mut worker, sequence).unwrap(), last);
    store
        .transaction(&mut worker, |tx| {
            tx.insert("sequence", "rows", &doc! {"_id":1})?;
            assert_eq!(generation(tx, 1)?, Some(successor(last)?.to_vec()));
            Ok(())
        })
        .unwrap();
}

#[test]
fn carries_across_every_byte_without_wrapping() {
    for trailing in 0..12 {
        let mut before = [0; 12];
        before[11 - trailing] = 42;
        before[12 - trailing..].fill(255);
        let mut expected = [0; 12];
        expected[11 - trailing] = 43;
        assert_eq!(successor(before).unwrap(), expected);
        assert!(expected > before);
    }
    assert_eq!(successor([255; 12]).unwrap_err().code, 1);
}

#[test]
fn allocation_commits_with_records_and_rolls_back_with_failed_inserts() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    let mut before = [5; 12];
    before[9..].fill(255);
    store
        .transaction(&mut worker, |tx| {
            tx.inner.put(tx.table, &KEY, &before)?;
            Ok(())
        })
        .unwrap();
    let aborted: Result<()> = store.transaction(&mut worker, |tx| {
        for id in [1, 2] {
            tx.insert("sequence", "rows", &doc! {"_id":id})?;
        }
        Err(Error::bad_value("abort allocated records"))
    });
    assert_eq!(aborted.unwrap_err().code, 2);
    store
        .transaction(&mut worker, |tx| {
            assert_eq!(sequence(tx)?, before);
            assert!(tx.get("sequence", "rows", &1.into())?.is_none());
            assert!(tx.get("sequence", "rows", &2.into())?.is_none());
            let mut expected = before;
            for id in [1, 2] {
                tx.insert("sequence", "rows", &doc! {"_id":id})?;
                expected = successor(expected)?;
                assert_eq!(generation(tx, id)?, Some(expected.to_vec()));
                assert_eq!(sequence(tx)?, expected);
            }
            // BSON _id generation remains independent of the internal sequence.
            assert!(matches!(
                tx.insert("sequence", "rows", &doc! {})?,
                Bson::ObjectId(_)
            ));
            Ok(())
        })
        .unwrap();
    let definition =
        crate::index_spec::normalize(&doc! {"key":{"u":1},"name":"u","unique":true}).unwrap();
    store
        .transaction(&mut worker, |tx| {
            tx.insert("sequence", "unique", &doc! {"_id":1,"u":1})?;
            Ok(())
        })
        .unwrap();
    store
        .create_indexes(&mut worker, "sequence", "unique", &[definition])
        .unwrap();
    let last = store.transaction(&mut worker, sequence).unwrap();
    assert_eq!(
        store
            .transaction(&mut worker, |tx| tx.insert(
                "sequence",
                "unique",
                &doc! {"_id":2,"u":1}
            ))
            .unwrap_err()
            .code,
        11000
    );
    store
        .transaction(&mut worker, |tx| {
            assert_eq!(sequence(tx)?, last);
            assert!(tx.get("sequence", "unique", &2.into())?.is_none());
            Ok(())
        })
        .unwrap();
}

#[test]
fn deletion_reinsertion_cleanup_and_reopen_never_reuse_committed_ids() {
    let directory = tempfile::tempdir().unwrap();
    let mut last = [0; 12];
    for _ in 0..3 {
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(sequence(tx)?, last);
                for _ in 0..2 {
                    tx.insert("sequence", "rows", &doc! {"_id":1})?;
                    let next = generation(tx, 1)?.unwrap();
                    assert!(next.as_slice() > last.as_slice());
                    last = decode(&next)?;
                    assert!(tx.delete("sequence", "rows", &1.into())?);
                }
                tx.drop_database("sequence")?;
                Ok(())
            })
            .unwrap();
        while store.reclaim_batch(&mut worker).unwrap() {}
        assert_eq!(store.transaction(&mut worker, sequence).unwrap(), last);
    }
}

#[test]
fn concurrent_writers_allocate_distinct_increasing_ids() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let threads: Vec<_> = (0..4)
        .map(|writer| {
            let store = Arc::clone(&store);
            std::thread::spawn(move || {
                let mut worker = store.attach_worker().unwrap();
                let mut result = Vec::new();
                for step in 0..8 {
                    let id = writer * 8 + step;
                    result.push(
                        store
                            .transaction(&mut worker, |tx| {
                                tx.insert("sequence", "rows", &doc! {"_id":id})?;
                                decode(&generation(tx, id)?.unwrap())
                            })
                            .unwrap(),
                    );
                }
                assert!(result.windows(2).all(|pair| pair[0] < pair[1]));
                result
            })
        })
        .collect();
    let mut ids: Vec<_> = threads
        .into_iter()
        .flat_map(|thread| thread.join().unwrap())
        .collect();
    ids.sort();
    let mut expected = [0; 12];
    for id in ids {
        expected = successor(expected).unwrap();
        assert_eq!(id, expected);
    }
    let mut worker = store.attach_worker().unwrap();
    assert_eq!(store.transaction(&mut worker, sequence).unwrap(), expected);
}

#[test]
fn upgrade_preserves_legacy_generations_and_locators_before_index_backfill() {
    for greatest_kind in [RECORD_GENERATION_KIND, RECORD_LOCATOR_ID_KIND] {
        let directory = tempfile::tempdir().unwrap();
        let generation_id = if greatest_kind == RECORD_GENERATION_KIND {
            [0x90; 12]
        } else {
            [0x60; 12]
        };
        let locator_id = [0x80; 12];
        let maximum = generation_id.max(locator_id);
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    let mut legacy = tx.metadata("sequence", "rows", true)?.unwrap();
                    legacy.sequence_keys = false;
                    tx.inner.put(
                        tx.table,
                        &catalog_key("sequence", "rows")?,
                        &legacy.encode()?,
                    )?;
                    for id in [1, 2, 3] {
                        tx.insert("sequence", "rows", &doc! {"_id":id,"n":0})?;
                        let key = record(tx, id)?;
                        let generation_key = record_generation_key(&key)?;
                        if id == 1 {
                            tx.inner.put(tx.table, &generation_key, &generation_id)?;
                        } else {
                            tx.inner.delete(tx.table, &generation_key)?;
                        }
                        if id == 2 {
                            let mut forward = generation_key;
                            forward[0] = RECORD_LOCATOR_ID_KIND;
                            tx.inner.put(tx.table, &forward, &locator_id)?;
                            let mut reverse = vec![RECORD_LOCATOR_KIND];
                            reverse.extend(&key[1..13]);
                            reverse.extend(locator_id);
                            tx.inner.put(tx.table, &reverse, &key)?;
                        }
                    }
                    tx.inner.delete(tx.table, &KEY)?;
                    Ok(())
                })
                .unwrap();
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(sequence(tx)?, maximum);
                assert_eq!(generation(tx, 1)?, Some(generation_id.to_vec()));
                assert_eq!(generation(tx, 2)?, None);
                assert_eq!(generation(tx, 3)?, None);
                tx.insert("sequence", "rows", &doc! {"_id":4,"n":0})?;
                assert_eq!(generation(tx, 4)?, Some(successor(maximum)?.to_vec()));
                Ok(())
            })
            .unwrap();
        let spec = crate::index_spec::normalize(&doc! {"key":{"n":1},"name":"n"}).unwrap();
        store
            .create_indexes(&mut worker, "sequence", "rows", &[spec])
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                for (id, expected) in [
                    (1, generation_id),
                    (2, locator_id),
                    (3, successor(successor(maximum)?)?),
                    (4, successor(maximum)?),
                ] {
                    let key = record(tx, id)?;
                    let locator = tx.record_locator(&key, false)?.unwrap();
                    assert_eq!(&locator[13..], &expected);
                }
                assert_eq!(generation(tx, 2)?, None);
                assert_eq!(generation(tx, 3)?, None);
                assert_eq!(sequence(tx)?, successor(successor(maximum)?)?);
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn upgrade_counts_identities_awaiting_cleanup_and_ignores_nonidentity_values() {
    let directory = tempfile::tempdir().unwrap();
    {
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.inner.delete(tx.table, &KEY)?;
                let namespace = [2; 12];
                tx.queue_cleanup(&namespace)?;
                for (kind, value) in [
                    (RECORD_GENERATION_KIND, vec![88; 12]),
                    (RECORD_LOCATOR_ID_KIND, b"old".to_vec()),
                ] {
                    tx.inner.put(
                        tx.table,
                        &identifier_index::prefix(kind, &namespace),
                        &value,
                    )?;
                }
                Ok(())
            })
            .unwrap();
    }
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    assert_eq!(store.transaction(&mut worker, sequence).unwrap(), [88; 12]);
    while store.reclaim_batch(&mut worker).unwrap() {}
    store
        .transaction(&mut worker, |tx| {
            tx.insert("sequence", "rows", &doc! {"_id":1})?;
            assert_eq!(generation(tx, 1)?, Some(successor([88; 12])?.to_vec()));
            Ok(())
        })
        .unwrap();
}

#[test]
fn exhausted_or_invalid_sequence_cannot_commit_a_partial_insert() {
    for invalid in [vec![255; 12], vec![], vec![1; 11], vec![1; 13]] {
        let directory = tempfile::tempdir().unwrap();
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.inner.put(tx.table, &KEY, &invalid)?;
                    Ok(())
                })
                .unwrap();
            assert_eq!(
                store
                    .transaction(&mut worker, |tx| tx.insert(
                        "sequence",
                        "rows",
                        &doc! {"_id":1}
                    ))
                    .unwrap_err()
                    .code,
                1
            );
            store
                .transaction(&mut worker, |tx| {
                    assert!(tx.metadata("sequence", "rows", false)?.is_none());
                    assert_eq!(tx.inner.get(tx.table, &KEY)?, Some(invalid.clone()));
                    Ok(())
                })
                .unwrap();
        }
        let reopened = Store::open(directory.path());
        if invalid.len() == 12 {
            // Exhaustion blocks new identities but keeps existing data readable.
            assert!(reopened.is_ok());
        } else {
            assert!(matches!(reopened, Err(error) if error.code == 1));
        }
    }
}
