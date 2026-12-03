use super::*;
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn read_snapshot_allows_writer_commit_and_keeps_one_document_view() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    store
        .transaction(&mut worker, |tx| {
            tx.insert("readers", "rows", &doc! {"_id": 1, "value": "old"})?;
            Ok(())
        })
        .unwrap();
    let before = store.database.applied().unwrap();
    let (started, ready) = mpsc::channel();
    let (resume, waiting) = mpsc::channel();
    let (committed, finished) = mpsc::channel();
    std::thread::scope(|scope| {
        let read_store = &store;
        let reader = scope.spawn(move || {
            let mut worker = read_store.attach_worker().unwrap();
            read_store
                .read_transaction(&mut worker, |tx| {
                    assert_eq!(
                        tx.get("readers", "rows", &1.into())?,
                        Some(doc! {"_id": 1, "value": "old"})
                    );
                    started.send(()).unwrap();
                    waiting.recv_timeout(Duration::from_secs(10)).unwrap();
                    assert_eq!(tx.scan("readers", "rows", None, 10)?.len(), 1);
                    assert_eq!(
                        tx.get("readers", "rows", &1.into())?,
                        Some(doc! {"_id": 1, "value": "old"})
                    );
                    assert_eq!(tx.get("readers", "rows", &2.into())?, None);
                    Ok(())
                })
                .unwrap();
        });
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        let writer = scope.spawn(|| {
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.delete("readers", "rows", &1.into())?;
                    tx.insert("readers", "rows", &doc! {"_id": 2, "value": "new"})?;
                    Ok(())
                })
                .unwrap();
            committed.send(()).unwrap();
        });
        let concurrent = finished.recv_timeout(Duration::from_secs(5));
        resume.send(()).unwrap();
        reader.join().unwrap();
        writer.join().unwrap();
        assert!(
            concurrent.is_ok(),
            "writer must commit while the reader is paused"
        );
    });
    assert_eq!(store.database.applied().unwrap().index, before.index + 1);
    store
        .read_transaction(&mut worker, |tx| {
            assert_eq!(tx.get("readers", "rows", &1.into())?, None);
            assert_eq!(
                tx.get("readers", "rows", &2.into())?,
                Some(doc! {"_id": 2, "value": "new"})
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(store.database.applied().unwrap().index, before.index + 1);
}

#[test]
fn read_snapshot_cannot_resurrect_database_presence_after_concurrent_drop() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    store
        .transaction(&mut worker, |tx| {
            tx.insert("readers", "rows", &doc! {"_id": 1})?;
            Ok(())
        })
        .unwrap();
    drop(worker);
    drop(store);
    let store = Store::open(directory.path()).unwrap();
    assert!(!store.gate.lock().unwrap().contains("readers"));
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let mut worker = store.attach_worker().unwrap();
            store
                .read_transaction(&mut worker, |tx| {
                    assert!(tx.get("readers", "rows", &1.into())?.is_some());
                    // A separate owning thread commits while the read closure is
                    // active. A retained global gate would deadlock this test.
                    std::thread::scope(|scope| {
                        scope
                            .spawn(|| {
                                let mut writer = store.attach_worker().unwrap();
                                store
                                    .transaction(&mut writer, |tx| tx.drop_database("readers"))
                                    .unwrap();
                            })
                            .join()
                            .unwrap();
                    });
                    assert!(tx.get("readers", "rows", &1.into())?.is_some());
                    Ok(())
                })
                .unwrap();
        });
        reader.join().unwrap();
    });
    assert!(!store.gate.lock().unwrap().contains("readers"));
    let mut worker = store.attach_worker().unwrap();
    assert!(store
        .read_transaction(&mut worker, |tx| tx.get("readers", "rows", &1.into()))
        .unwrap()
        .is_none());
}

#[test]
fn read_snapshot_cannot_write_or_advance_storage_position() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    let before = store.database.applied().unwrap();
    assert!(store
        .read_transaction(&mut worker, |tx| tx.insert(
            "readers",
            "rows",
            &doc! {"_id": 1}
        ))
        .is_err());
    assert_eq!(store.database.applied().unwrap(), before);
    assert!(store
        .read_transaction(&mut worker, |tx| tx.get("readers", "rows", &1.into()))
        .unwrap()
        .is_none());
    assert!(!store.gate.lock().unwrap().contains("readers"));
}

#[test]
fn old_read_cannot_repopulate_cleared_or_invalidated_plan_cache() {
    use crate::plan_cache::{Invalidation, Key, Plan};
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    store
        .transaction(&mut worker, |tx| tx.create_collection("readers", "rows"))
        .unwrap();
    let namespace = store
        .transaction(&mut worker, |tx| tx.plan_cache_namespace("readers", "rows"))
        .unwrap()
        .unwrap();
    let key = Key::new(
        &Query::parse(&doc! {"_id": 1}).unwrap(),
        vec![],
        None,
        false,
    )
    .unwrap();
    let plan = Plan {
        index: 0,
        works: 10,
    };
    for clear in [false, true] {
        {
            let mut cache = store.plan_cache.lock().unwrap();
            cache.record(namespace.clone(), key.clone(), plan);
            cache.record(namespace.clone(), key.clone(), plan);
        }
        store
            .read_transaction(&mut worker, |tx| {
                assert_eq!(tx.plan_cache()?.get(&namespace, &key), Some(plan));
                {
                    let mut cache = store.plan_cache.lock().unwrap();
                    if clear {
                        cache.clear(&namespace, None);
                    } else {
                        cache
                            .invalidate(&Invalidation::Collection("readers".into(), "rows".into()));
                    }
                    // A newer reader can warm a choice after invalidation.
                    cache.record(namespace.clone(), key.clone(), plan);
                    cache.record(namespace.clone(), key.clone(), plan);
                }
                assert_eq!(tx.plan_cache()?.get(&namespace, &key), None);
                tx.plan_cache()?.deactivate(&namespace, &key);
                tx.plan_cache()?.record(
                    namespace.clone(),
                    key.clone(),
                    Plan { index: 1, works: 1 },
                );
                assert_eq!(
                    store.plan_cache.lock().unwrap().get(&namespace, &key),
                    Some(plan)
                );
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store
                .read_transaction(&mut worker, |tx| Ok(tx.plan_cache()?.get(&namespace, &key)))
                .unwrap(),
            Some(plan)
        );
    }
}
