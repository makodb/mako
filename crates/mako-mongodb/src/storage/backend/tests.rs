use super::*;

fn both(mut test: impl FnMut(Database, u64)) {
    let directory = tempfile::tempdir().unwrap();
    let (database, table) = Database::open(directory.path()).unwrap();
    test(database, table);
    let (database, table) = Database::in_memory();
    test(database, table);
}

fn concurrent_put(database: &Database, table: u64, key: &[u8], value: &[u8]) {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut worker = database.attach_worker().unwrap();
                let mut tx = worker.begin().unwrap();
                tx.put(table, key, value).unwrap();
                tx.commit().unwrap();
            })
            .join()
            .unwrap();
    });
}

#[test]
fn backend_contract_rejects_workers_from_another_store_before_running_commands() {
    use crate::storage::Store;
    both(|database, table| {
        let directory = tempfile::tempdir().unwrap();
        let foreign = match &database {
            Database::Rocks(_) => Store::open(directory.path()).unwrap(),
            Database::Memory(_) => Store::in_memory().unwrap(),
        };
        let store =
            Store::from_backend(database, table, crate::storage::Placement::Unified).unwrap();
        let mut worker = foreign.attach_worker().unwrap();
        assert!(store
            .transaction(&mut worker, |_| -> crate::error::Result<()> {
                panic!("foreign worker reached document execution")
            })
            .is_err());
        assert!(store
            .read_transaction(&mut worker, |_| -> crate::error::Result<()> {
                panic!("foreign worker reached snapshot execution")
            })
            .is_err());
        foreign
            .transaction(&mut worker, |tx| tx.create_collection("test", "rows"))
            .unwrap();
        let mut own = store.attach_worker().unwrap();
        assert!(store
            .read_transaction(&mut own, |tx| tx.collection_generation("test", "rows"))
            .unwrap()
            .is_none());
    });
}

#[test]
fn backend_contract_atomic_writes_read_your_writes_and_rollback() {
    both(|database, table| {
        let mut worker = database.attach_worker().unwrap();
        let before = database.applied().unwrap();
        let mut tx = worker.begin().unwrap();
        assert_eq!(tx.get(table, b"a").unwrap(), None);
        tx.insert(table, b"a", b"").unwrap();
        assert_eq!(tx.get(table, b"a").unwrap(), Some(vec![]));
        tx.put(table, b"b", b"second").unwrap();
        tx.put(table, b"c", b"third").unwrap();
        tx.delete(table, b"b").unwrap();
        assert_eq!(
            tx.scan(table, b"", None, 10).unwrap(),
            vec![(b"a".to_vec(), vec![]), (b"c".to_vec(), b"third".to_vec())]
        );
        tx.commit().unwrap();
        assert_eq!(database.applied().unwrap().index, before.index + 1);
        let mut tx = worker.begin().unwrap();
        tx.delete(table, b"a").unwrap();
        tx.put(table, b"d", b"aborted").unwrap();
        tx.rollback();
        {
            let mut dropped = worker.begin().unwrap();
            dropped.put(table, b"e", b"dropped").unwrap();
        }
        let mut tx = worker.begin().unwrap();
        assert_eq!(tx.get(table, b"a").unwrap(), Some(vec![]));
        assert_eq!(tx.get(table, b"d").unwrap(), None);
        assert_eq!(tx.get(table, b"e").unwrap(), None);
        tx.complete_read_only().unwrap();
        assert_eq!(database.applied().unwrap().index, before.index + 1);
    });
}

#[test]
fn backend_contract_errors_poison_and_do_not_publish_partial_writes() {
    both(|database, table| {
        let mut worker = database.attach_worker().unwrap();
        let before = database.applied().unwrap();
        let mut tx = worker.begin().unwrap();
        tx.insert(table, b"duplicate", b"first").unwrap();
        assert!(matches!(
            tx.insert(table, b"duplicate", b"second"),
            Err(Error::AlreadyExists)
        ));
        assert!(tx.commit().is_err());
        let mut tx = worker.begin().unwrap();
        assert_eq!(tx.get(table, b"duplicate").unwrap(), None);
        tx.put(table, b"a", b"staged").unwrap();
        assert!(tx.get_read_only(table, b"a").is_err());
        assert!(tx.commit().is_err());
        let mut tx = worker.begin_snapshot_read().unwrap();
        assert!(tx.put(table, b"a", b"forbidden").is_err());
        assert!(tx.complete_read_only().is_err());
        let mut tx = worker.begin().unwrap();
        assert!(matches!(
            tx.get(table + 1, b"a"),
            Err(Error::UnknownTable(_))
        ));
        assert!(tx.commit().is_err());
        assert_eq!(database.applied().unwrap(), before);
    });
}

#[test]
fn backend_contract_conflicts_detect_changed_reads_and_empty_range_phantoms() {
    both(|database, table| {
        let mut first = database.attach_worker().unwrap();
        assert!(database.attach_worker().is_err());
        let mut reader = first.begin().unwrap();
        assert_eq!(reader.get(table, b"a").unwrap(), None);
        concurrent_put(&database, table, b"a", b"new");
        reader.put(table, b"b", b"must abort").unwrap();
        assert!(matches!(reader.commit(), Err(Error::Conflict)));
        let mut reader = first.begin().unwrap();
        assert!(reader.scan(table, b"x", Some(b"z"), 1).unwrap().is_empty());
        concurrent_put(&database, table, b"y", b"phantom");
        assert!(matches!(reader.complete_read_only(), Err(Error::Conflict)));
        let mut left = first.begin().unwrap();
        left.put(table, b"left", b"L").unwrap();
        concurrent_put(&database, table, b"right", b"R");
        left.commit().unwrap();
        let mut tx = first.begin().unwrap();
        assert_eq!(tx.get(table, b"b").unwrap(), None);
        assert_eq!(tx.get(table, b"left").unwrap(), Some(b"L".to_vec()));
        assert_eq!(tx.get(table, b"right").unwrap(), Some(b"R".to_vec()));
        tx.commit().unwrap();
    });
}

#[test]
fn backend_contract_commands_match_for_memory_and_real_storage() {
    use crate::{
        document::{Context, Engine},
        storage::Store,
    };
    use bson::{doc, Bson, Document};

    fn execute(store: Arc<Store>) -> Vec<Document> {
        let mut context = Context::new(Engine::new(store)).unwrap();
        let commands = [
            doc! {"create": "rows"},
            doc! {"createIndexes": "rows", "indexes": [{"key": {"k": 1}, "name": "k_1", "unique": true}]},
            doc! {"insert": "rows", "documents": [
            {"_id": 1, "k": 1, "v": 10_i64, "values": [1, 2]},
            {"_id": 2, "k": 2, "v": 20_i64, "values": [2]},
            {"_id": 3, "k": 3, "v": 30_i64, "values": []}]},
            doc! {"insert": "rows", "documents": [{"_id": 4, "k": 1}]},
            doc! {"update": "rows", "updates": [{"q": {"_id": 1}, "u": {"$inc": {"v": 2}, "$push": {"values": 3}}}]},
            doc! {"update": "rows", "updates": [{"q": {"_id": 2}, "u": [{"$set": {"v": {"$add": ["$v", 5]}}}]}]},
            doc! {"findAndModify": "rows", "query": {"_id": 3}, "update": {"$inc": {"v": 7}}, "new": true},
            doc! {"find": "rows", "filter": {"k": {"$gte": 1}}, "sort": {"_id": 1}, "hint": "k_1"},
            doc! {"delete": "rows", "deletes": [{"q": {"_id": 2}, "limit": 1}]},
            doc! {"aggregate": "rows", "pipeline": [{"$group": {"_id": Bson::Null, "total": {"$sum": "$v"}}}], "cursor": {}},
            doc! {"insert": "foreign", "documents": [{"_id": 11, "k": 1}, {"_id": 12, "k": 3}]},
            doc! {"aggregate": "rows", "pipeline": [
            {"$lookup": {"from": "foreign", "localField": "k", "foreignField": "k", "as": "joined"}},
            {"$sort": {"_id": 1}}], "cursor": {}},
            doc! {"create": "view", "viewOn": "rows", "pipeline": [{"$match": {"v": {"$gte": 0}}}]},
            doc! {"find": "view", "sort": {"_id": 1}},
            doc! {"distinct": "rows", "key": "values"},
            doc! {"count": "rows"},
        ];
        let mut replies = Vec::new();
        for mut command in commands {
            command.insert("$db", "backend_contract");
            let reply = context.execute(&command, 1);
            assert!(
                reply.get_f64("ok") == Ok(1.0) || reply.get_i32("ok") == Ok(1),
                "{command:?}: {reply:?}"
            );
            replies.push(reply);
        }
        assert_eq!(
            replies[3].get_array("writeErrors").unwrap()[0]
                .as_document()
                .unwrap()
                .get_i32("code"),
            Ok(11000)
        );
        assert!(matches!(
            replies[15].get("n"),
            Some(Bson::Int32(2) | Bson::Int64(2))
        ));
        let mut reply = context.execute(
            &doc! {"find": "rows", "sort": {"_id": 1}, "batchSize": 1, "$db": "backend_contract"},
            1,
        );
        loop {
            assert_eq!(reply.get_f64("ok"), Ok(1.0));
            let cursor = reply.get_document_mut("cursor").unwrap();
            let id = cursor.get_i64("id").unwrap();
            cursor.insert("id", i64::from(id != 0));
            replies.push(reply);
            if id == 0 {
                break;
            }
            reply = context.execute(&doc! {"getMore": id, "collection": "rows", "batchSize": 1, "$db": "backend_contract"}, 1);
        }
        replies
    }

    let directory = tempfile::tempdir().unwrap();
    assert_eq!(
        execute(Store::in_memory().unwrap()),
        execute(Store::open(directory.path()).unwrap())
    );
}

#[test]
fn backend_contract_ordered_streaming_bounds_and_early_stop() {
    both(|database, table| {
        let mut worker = database.attach_worker().unwrap();
        let mut tx = worker.begin().unwrap();
        for key in [b"a".as_slice(), b"a\0", b"b", b"c", b"d"] {
            tx.put(table, key, key).unwrap();
        }
        tx.commit().unwrap();
        let mut tx = worker.begin_snapshot_read().unwrap();
        for (reverse, expected) in [
            (false, vec![b"a\0".to_vec(), b"b".to_vec(), b"c".to_vec()]),
            (true, vec![b"c".to_vec(), b"b".to_vec(), b"a\0".to_vec()]),
        ] {
            let mut rows = Vec::new();
            tx.visit_read_only(table, b"a\0", Some(b"d"), reverse, |key, value| {
                assert_eq!(key, value);
                rows.push(key.to_vec());
                true
            })
            .unwrap();
            assert_eq!(rows, expected);
        }
        let mut rows = Vec::new();
        tx.visit_read_only(table, b"", None, true, |key, _| {
            rows.push(key.to_vec());
            false
        })
        .unwrap();
        assert_eq!(rows, vec![b"d".to_vec()]);
        tx.visit_read_only(table, b"z", Some(b"a"), false, |_, _| panic!("empty range"))
            .unwrap();
        assert!(tx.scan(table, b"", None, 0).unwrap().is_empty());
        assert_eq!(
            tx.scan(table, b"b", Some(b"d"), 1).unwrap(),
            vec![(b"b".to_vec(), b"b".to_vec())]
        );
        tx.complete_read_only().unwrap();
    });
}

#[test]
fn backend_contract_retained_snapshot_survives_worker_and_concurrent_commits() {
    both(|database, table| {
        let mut worker = database.attach_worker().unwrap();
        let mut tx = worker.begin().unwrap();
        tx.put(table, b"a", b"old").unwrap();
        tx.put(table, b"deleted", b"old").unwrap();
        tx.commit().unwrap();
        let mut reader = worker.begin_snapshot_read().unwrap();
        let snapshot = reader.capture_read_snapshot().unwrap();
        reader.complete_read_only().unwrap();
        drop(worker);
        let mut worker = database.attach_worker().unwrap();
        for _ in 0..4 {
            let mut tx = worker.begin().unwrap();
            tx.put(table, b"a", b"new").unwrap();
            tx.delete(table, b"deleted").unwrap();
            tx.put(table, b"inserted", b"new").unwrap();
            tx.commit().unwrap();
        }
        let mut tx = worker.begin_snapshot_read().unwrap();
        assert!(tx.replace_read_snapshot(Some(snapshot)).unwrap().is_none());
        assert_eq!(tx.get(table, b"a").unwrap(), Some(b"new".to_vec()));
        assert_eq!(
            tx.get_read_only(table, b"a").unwrap(),
            Some(b"old".to_vec())
        );
        assert_eq!(
            tx.get_read_only(table, b"deleted").unwrap(),
            Some(b"old".to_vec())
        );
        assert_eq!(tx.get_read_only(table, b"inserted").unwrap(), None);
        let mut keys = Vec::new();
        tx.visit_read_only(table, b"", None, false, |key, _| {
            keys.push(key.to_vec());
            true
        })
        .unwrap();
        assert_eq!(keys, vec![b"a".to_vec(), b"deleted".to_vec()]);
        tx.replace_read_snapshot(None).unwrap();
        assert_eq!(
            tx.get_read_only(table, b"a").unwrap(),
            Some(b"new".to_vec())
        );
        tx.complete_read_only().unwrap();
    });
}

#[test]
fn backend_contract_snapshot_reader_does_not_block_writer() {
    both(|database, table| {
        let mut worker = database.attach_worker().unwrap();
        let mut tx = worker.begin().unwrap();
        tx.put(table, b"a", b"old").unwrap();
        tx.commit().unwrap();
        let before = database.applied().unwrap();
        let mut reader = worker.begin_snapshot_read().unwrap();
        reader
            .visit_read_only(table, b"", None, false, |_, value| {
                std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            let mut worker = database.attach_worker().unwrap();
                            let mut tx = worker.begin().unwrap();
                            tx.put(table, b"a", b"new").unwrap();
                            tx.put(table, b"b", b"new").unwrap();
                            tx.commit().unwrap();
                        })
                        .join()
                        .unwrap();
                });
                assert_eq!(value, b"old");
                true
            })
            .unwrap();
        assert_eq!(reader.get(table, b"a").unwrap(), Some(b"old".to_vec()));
        assert_eq!(reader.get(table, b"b").unwrap(), None);
        reader.complete_read_only().unwrap();
        assert_eq!(database.applied().unwrap().index, before.index + 1);
    });
}

#[test]
fn backend_contract_rejects_foreign_snapshot_and_oversized_keys() {
    both(|database, table| {
        let mut worker = database.attach_worker().unwrap();
        let mut tx = worker.begin().unwrap();
        assert!(matches!(
            tx.get(table, &vec![0; sto_rocksdb::MAX_KEY_BYTES + 1]),
            Err(Error::TooLarge)
        ));
        assert!(tx.commit().is_err());
        let (foreign, _) = Database::in_memory();
        let mut foreign_worker = foreign.attach_worker().unwrap();
        let mut foreign_reader = foreign_worker.begin_snapshot_read().unwrap();
        let snapshot = foreign_reader.capture_read_snapshot().unwrap();
        foreign_reader.complete_read_only().unwrap();
        let mut reader = worker.begin_snapshot_read().unwrap();
        assert!(reader.replace_read_snapshot(Some(snapshot)).is_err());
        assert!(reader.complete_read_only().is_err());
    });
}
