#[test]
fn partial_membership_is_atomic_durable_and_precedes_multikey_generation() {
    fn count(store: &Store, worker: &mut Worker) -> u64 {
        store.transaction(worker, |tx| {
            let index = tx.resolve_secondary_hint("partial", "rows", &Bson::String("members".into()), false)?.unwrap();
            assert_eq!(index.spec.get_document("partialFilterExpression").unwrap(), &doc! {"enabled": true});
            assert!(index.paths.as_ref().unwrap().iter().all(|path| path.is_empty()));
            tx.count_index_bounds("partial", "rows", Some(&index), &crate::index_bounds::Bounds::all(), 0, None)
        }).unwrap()
    }
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    store.transaction(&mut worker, |tx| {
        tx.insert("partial", "rows", &doc! {"_id": 1, "k": 1, "m": 1, "enabled": false})?;
        tx.insert("partial", "rows", &doc! {"_id": 2, "k": 1, "m": 1, "enabled": true})?;
        tx.insert("partial", "rows", &doc! {"_id": 3, "k": [1,2], "m": [1,2], "enabled": false})?;
        Ok(())
    }).unwrap();
    let spec = crate::index_spec::normalize(&doc! {"key": {"k": 1, "m": 1}, "name": "members", "unique": true, "partialFilterExpression": {"enabled": true}}).unwrap();
    store.create_indexes(&mut worker, "partial", "rows", &[spec]).unwrap();
    assert_eq!(count(&store, &mut worker), 1);
    let first = Query::parse(&doc! {"_id": 1}).unwrap();
    let second = Query::parse(&doc! {"_id": 2}).unwrap();
    let enter = Update::parse(&Bson::Document(doc! {"$set": {"enabled": true}}), true, &[]).unwrap();
    let leave = Update::parse(&Bson::Document(doc! {"$set": {"enabled": false}}), true, &[]).unwrap();
    let error = store.transaction(&mut worker, |tx| tx.update_next("partial", "rows", None, &first, &enter, false)).err().unwrap();
    assert_eq!(error.code, 11000);
    store.transaction(&mut worker, |tx| {
        assert_eq!(tx.get("partial", "rows", &Bson::Int32(1))?.unwrap().get_bool("enabled"), Ok(false));
        tx.update_next("partial", "rows", None, &second, &leave, false)?;
        tx.update_next("partial", "rows", None, &first, &enter, false)?;
        Ok(())
    }).unwrap();
    assert_eq!(count(&store, &mut worker), 1);
    drop(worker);
    drop(store);
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    assert_eq!(count(&store, &mut worker), 1);
    let error = store.transaction(&mut worker, |tx| tx.insert("partial", "rows", &doc! {"_id": 4, "k": 1, "m": 1, "enabled": true})).unwrap_err();
    assert_eq!(error.code, 11000);
    store.transaction(&mut worker, |tx| {
        assert!(tx.get("partial", "rows", &Bson::Int32(4))?.is_none());
        tx.insert("partial", "rows", &doc! {"_id": 5, "k": [1,2], "m": [1,2], "enabled": false})
    }).unwrap();
    let aborted: Result<()> = store.transaction(&mut worker, |tx| {
        assert!(tx.delete("partial", "rows", &Bson::Int32(1))?);
        tx.insert("partial", "rows", &doc! {"_id": 6, "k": 1, "m": 1, "enabled": true})?;
        Err(Error::bad_value("abort partial-index membership change"))
    });
    assert_eq!(aborted.unwrap_err().code, 2);
    assert_eq!(count(&store, &mut worker), 1);
    store.transaction(&mut worker, |tx| {
        assert!(tx.get("partial", "rows", &Bson::Int32(1))?.is_some());
        assert!(tx.get("partial", "rows", &Bson::Int32(6))?.is_none());
        assert!(tx.delete("partial", "rows", &Bson::Int32(1))?);
        tx.insert("partial", "rows", &doc! {"_id": 6, "k": 1, "m": 1, "enabled": true})
    }).unwrap();
    assert_eq!(count(&store, &mut worker), 1);
}

#[test]
fn partial_ttl_expiration_uses_durable_membership_after_updates() {
    fn expire(store: &Store, worker: &mut Worker) {
        let mut pass = ttl::Pass::new();
        for _ in 0..1000 {
            if !store.ttl_batch(worker, &mut pass, bson::DateTime::from_millis(10_000)).unwrap() {
                return;
            }
        }
        panic!("partial TTL pass did not finish");
    }
    for direction in [1, -1] {
        for hidden in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            let old = bson::DateTime::from_millis(1000);
            let future = bson::DateTime::from_millis(20_000);
            store.transaction(&mut worker, |tx| {
                for document in [
                    doc! {"_id": 1, "t": old, "enabled": true},
                    doc! {"_id": 2, "t": old, "enabled": false},
                    doc! {"_id": 3, "t": future, "enabled": true},
                    doc! {"_id": 4, "t": [old, future], "enabled": false},
                    doc! {"_id": 5, "t": [old, future], "enabled": true},
                    doc! {"_id": 6, "t": [[old]], "enabled": true},
                ] {
                    tx.insert("partial_ttl", "rows", &document)?;
                }
                Ok(())
            }).unwrap();
            let spec = crate::index_spec::normalize(&doc! {"key": {"t": direction}, "name": "expiration", "hidden": hidden, "expireAfterSeconds": 1, "partialFilterExpression": {"enabled": true}}).unwrap();
            store.create_indexes(&mut worker, "partial_ttl", "rows", &[spec]).unwrap();
            expire(&store, &mut worker);
            store.transaction(&mut worker, |tx| {
                for id in 1..=6 {
                    assert_eq!(tx.get("partial_ttl", "rows", &Bson::Int32(id))?.is_some(), matches!(id, 2 | 3 | 4 | 6));
                }
                let query = Query::parse(&doc! {"_id": 4})?;
                let update = Update::parse(&Bson::Document(doc! {"$set": {"enabled": true}}), true, &[])?;
                assert!(tx.update_next("partial_ttl", "rows", None, &query, &update, false)?.unwrap().modified);
                Ok(())
            }).unwrap();
            drop(worker);
            drop(store);
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            expire(&store, &mut worker);
            store.transaction(&mut worker, |tx| {
                for id in 1..=6 {
                    assert_eq!(tx.get("partial_ttl", "rows", &Bson::Int32(id))?.is_some(), matches!(id, 2 | 3 | 6));
                }
                Ok(())
            }).unwrap();
        }
    }
}
