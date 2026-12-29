use super::*;
use crate::{
    document::{Context, Engine},
    startup::Startup,
};

fn db(store: &Store) -> &sto_rocksdb::Database {
    let Database::Rocks(db) = &store.database else {
        panic!("expected a disk store");
    };
    db
}

fn run(ctx: &mut Context, mut command: Document) -> Document {
    if !command.contains_key("$db") {
        command.insert("$db", "data");
    }
    let reply = ctx.execute(&command, 1);
    assert_eq!(reply.get_f64("ok"), Ok(1.0), "{command:?} => {reply:?}");
    assert!(!reply.contains_key("writeErrors"), "{reply:?}");
    reply
}

fn primary(root: &Path) -> (Arc<Store>, Context) {
    let store = Store::open(root).unwrap();
    let startup = Startup::parse(
        ["mako-mongodb", "--dbpath", "unused", "--replSet", "rs"]
            .map(String::from)
            .to_vec(),
    )
    .unwrap()
    .unwrap();
    let engine =
        Engine::for_listener(store.clone(), startup, "127.0.0.1:27018".parse().unwrap()).unwrap();
    let mut ctx = Context::new(engine).unwrap();
    if run(&mut ctx, doc! {"hello":1,"$db":"admin"}).get_bool("isWritablePrimary") != Ok(true) {
        run(&mut ctx, doc! {"replSetInitiate":1,"$db":"admin"});
    }
    (store, ctx)
}

fn compact(store: &Store) {
    let db = db(store);
    db.refresh_history().unwrap();
    db.flush_history().unwrap();
    db.disk_usage(store.table)
        .unwrap()
        .compact_range(&[], &[255])
        .unwrap();
}

fn tick(store: &Store) {
    let window = store.replica.get().unwrap().limits.window();
    store.maintain_history(window, true, false).unwrap();
}

#[test]
fn explicit_windows_are_refused_across_shards() {
    let mut options = [
        "mako-mongodb",
        "--dbpath",
        "unused",
        "--replSet",
        "shard",
        "--shardsvr",
        "--makoConfig",
        "config/127.0.0.1:27019",
    ]
    .map(String::from)
    .to_vec();
    let startup = Startup::parse(options.clone()).unwrap().unwrap();
    options.extend([
        "--setParameter".into(),
        "minSnapshotHistoryWindowInSeconds=0".into(),
    ]);
    assert_eq!(
        Startup::parse(options).err().as_deref(),
        Some(crate::parameters::SHARDED_HISTORY)
    );
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let engine =
        Engine::for_listener(store.clone(), startup, "127.0.0.1:27018".parse().unwrap()).unwrap();
    let mut ctx = Context::new(engine).unwrap();
    let rejected = ctx.execute(
        &doc! {"setParameter":1,"minSnapshotHistoryWindowInSeconds":0,"$db":"admin"},
        1,
    );
    assert_eq!(rejected.get_i32("code"), Ok(72), "{rejected:?}");
    assert_eq!(
        store.replica.get().unwrap().limits.window(),
        Duration::from_secs(300)
    );
    drop(ctx);
    let mut worker = store.attach_worker().unwrap();
    store
        .transaction(&mut worker, |tx| {
            tx.inner.put(tx.table, b"probe", b"one")?;
            Ok(())
        })
        .unwrap();
    assert!(!db(&store).native_clock().unwrap().is_zero());
    store.maintain_history(Duration::ZERO, true, true).unwrap();
    assert_eq!(db(&store).history_mark(), (MakoTimestamp::ZERO, 0));
}

#[test]
fn historical_batch_revalidates_even_when_acquired_at_the_current_log_position() {
    let root = tempfile::tempdir().unwrap();
    let (store, mut ctx) = primary(root.path());
    let at = run(&mut ctx, doc! {"insert":"c","documents":[{"_id":1}]})
        .get_timestamp("operationTime")
        .unwrap();
    run(
        &mut ctx,
        doc! {"update":"c","updates":[{"q":{"_id":1},"u":{"$set":{"n":1}}}]},
    );
    drop(ctx);
    let mut worker = store.attach_worker().unwrap();
    let point = store.read_point(&mut worker, Some(at)).unwrap();
    worker.attach_batch(store.batch_at(point));
    assert!(store
        .transaction(&mut worker, |tx| tx.delete("data", "c", &1.into()))
        .unwrap());
    let pending = worker.take_batch();
    let error = store
        .commit_batch(&mut worker, pending, |_| Ok(()))
        .unwrap_err();
    assert_eq!(error.code, 112);
    assert_eq!(
        store
            .read_transaction(&mut worker, |tx| tx.get("data", "c", &1.into()))
            .unwrap(),
        Some(doc! {"_id":1,"n":1})
    );
}

#[test]
fn former_primary_can_verify_its_exact_receipt_after_history_advances() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let Database::Rocks(db) = &store.database else {
        unreachable!()
    };
    let mut worker = db.attach_worker().unwrap();
    let request = sto_rocksdb::RequestId {
        client: backend::LOCAL_CLIENT,
        sequence: db.applied().unwrap().index + 1,
    };
    let position = sto_rocksdb::Position {
        index: request.sequence,
        term: 1,
    };
    let mut tx = worker.begin().unwrap();
    tx.put(store.table, b"row", b"v").unwrap();
    let mut prepared = tx.prepare(request).unwrap();
    prepared.certify_replicated().unwrap();
    let bytes = prepared.take_bytes().unwrap();
    prepared.retain_native_receipt().unwrap();
    prepared.mark_submitted().unwrap();
    db.apply_replication_frame(position, &bytes).unwrap();
    assert_eq!(db.outcome(request).unwrap().unwrap().position, position);
    // The original caller has yet to receive Applied. A new term can
    // already pass the write and retire its internal request record.
    let prefix = sto_rocksdb::distributed::Prefix {
        position: sto_rocksdb::Position {
            index: position.index + 1,
            term: 2,
        },
        fingerprint: [7; 32],
    };
    db.record_native_history(&prefix, db.native_clock().unwrap(), backend::LOCAL_CLIENT)
        .unwrap();
    assert!(db.outcome(request).unwrap().is_none());
    prepared.mark_committed().unwrap();
    assert_eq!(prepared.complete_applied().unwrap(), position);
    assert!(!db.is_fenced());
}

fn set_window(ctx: &mut Context, seconds: i32) -> i32 {
    run(
        ctx,
        doc! {"setParameter":1,"minSnapshotHistoryWindowInSeconds":seconds,"$db":"admin"},
    )
    .get_i32("was")
    .unwrap()
}

fn expire(store: &Store, worker: &mut Worker, now: bson::DateTime) {
    let mut pass = ttl::Pass::new();
    for _ in 0..256 {
        if !store.ttl_batch(worker, &mut pass, now).unwrap() {
            return;
        }
    }
    panic!("TTL pass did not finish");
}

fn reclaim(store: &Store, worker: &mut Worker) {
    for _ in 0..256 {
        if !store.reclaim_batch(worker).unwrap() {
            return;
        }
    }
    panic!("cleanup did not finish");
}

#[cfg(feature = "adoption-test-hooks")]
fn physical(store: &Store, prefix: &[u8]) -> usize {
    db(store)
        .disk_usage(store.table)
        .unwrap()
        .physical_versions(prefix, &prefix_successor(prefix))
        .unwrap()
}

#[test]
fn returning_primary_uses_replicated_retry_watermarks_after_history_cleanup() {
    use std::{net::TcpListener, time::Instant};
    let root = tempfile::tempdir().unwrap();
    let sockets = (0..4)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect::<Vec<_>>();
    let [a, b, c, d] = [0, 1, 2, 3].map(|i| sockets[i].local_addr().unwrap());
    let peers = format!("{a}@{b},{c}@{d}");
    let options = [a, c].map(|address| {
        Startup::parse(vec![
            "mako-mongodb".into(),
            "--dbpath".into(),
            root.path()
                .join(address.port().to_string())
                .display()
                .to_string(),
            "--bind".into(),
            address.to_string(),
            "--replSet".into(),
            "rs".into(),
            "--makoRaftPeers".into(),
            peers.clone(),
            "--makoRaftBootstrap".into(),
            "97".into(),
            "--setParameter".into(),
            "minSnapshotHistoryWindowInSeconds=0".into(),
        ])
        .unwrap()
        .unwrap()
    });
    drop(sockets);
    let stores = std::thread::scope(|s| {
        let first = s.spawn(|| options[0].open_store().unwrap());
        let second = options[1].open_store().unwrap();
        [first.join().unwrap(), second]
    });
    let engines = options
        .into_iter()
        .zip([a, c])
        .enumerate()
        .map(|(i, (startup, address))| {
            Engine::for_listener(stores[i].clone(), startup, address).unwrap()
        })
        .collect::<Vec<_>>();
    let mut contexts = engines
        .iter()
        .map(|engine| Context::new(engine.clone()).unwrap())
        .collect::<Vec<_>>();
    let leader = || {
        let start = Instant::now();
        loop {
            for (i, store) in stores.iter().enumerate() {
                let group = store.group().unwrap();
                let status = group.status();
                assert!(status.failure.is_none(), "{status:?}");
                if status.is_leader && group.confirm(status.term, Duration::from_secs(2)) {
                    return i;
                }
            }
            assert!(start.elapsed() < Duration::from_secs(25));
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let i = leader();
    run(&mut contexts[i], doc! {"replSetInitiate":1,"$db":"admin"});
    let id = crate::session::Id::new().to_client();
    let write = |number: i64| {
        doc! {"findAndModify":"c","query":{"_id":1},"update":{"$inc":{"n":1}},
        "new":true,"upsert":true,"lsid":id.clone(),"txnNumber":number,"$db":"data"}
    };
    let rotate = |i: usize, contexts: &mut [Context]| {
        tick(&stores[i]);
        let mark @ ((cutoff, _), _) = db(&stores[i]).history_evidence().unwrap();
        assert!(!cutoff.is_zero());
        run(
            &mut contexts[i],
            doc! {"replSetStepDown":30,"force":true,"secondaryCatchUpPeriodSecs":0,"$db":"admin"},
        );
        // Keep the former primary out of this election, then make it
        // eligible again for the next one.
        let j = leader();
        assert_ne!(i, j);
        assert_eq!(
            run(&mut contexts[j], doc! {"hello":1,"$db":"admin"}).get_bool("isWritablePrimary"),
            Ok(true)
        );
        assert_eq!(db(&stores[j]).history_evidence().unwrap(), mark);
        run(&mut contexts[i], doc! {"replSetFreeze":0,"$db":"admin"});
        j
    };
    let first = run(&mut contexts[i], write(4));
    let j = rotate(i, &mut contexts);
    let replay = run(&mut contexts[j], write(4));
    assert_eq!(replay.get_i32("retriedStmtId"), Ok(0));
    assert_eq!(replay.get("value"), first.get("value"));
    let second = run(&mut contexts[j], write(5));
    assert_eq!(rotate(j, &mut contexts), i);
    let expired = doc! {"find":"c", "readConcern":{"level":"snapshot",
    "atClusterTime":first.get_timestamp("operationTime").unwrap()},"$db":"data"};
    for (member, ctx) in contexts.iter_mut().enumerate() {
        let mut query = expired.clone();
        if member == j {
            query.insert("$readPreference", doc! {"mode":"secondary"});
        }
        let reply = ctx.execute(&query, 1);
        assert_eq!(reply.get_i32("code"), Ok(239), "{reply:?}");
        assert_eq!(reply.get_str("codeName"), Ok("SnapshotTooOld"));
    }
    let old = contexts[i].execute(&write(4), 1);
    assert_eq!(old.get_i32("code"), Ok(225), "{old:?}");
    let replay = run(&mut contexts[i], write(5));
    assert_eq!(replay.get_i32("retriedStmtId"), Ok(0));
    assert_eq!(replay.get("value"), second.get("value"));

    #[cfg(target_os = "linux")]
    {
        // Only the secondary sees this ID. Its session pass must publish
        // the activity on the new primary before an idle sweep can evict it.
        let reader = crate::session::Id::new();
        run(
            &mut contexts[j],
            doc! {"find":"c","singleBatch":true,"lsid":reader.to_client(),
            "$readPreference":{"mode":"secondary"}},
        );
        let mut listener = crate::document::relay::Listener::bind(Some(&engines[i]), [a, c][i])
            .unwrap()
            .unwrap();
        std::thread::scope(|scope| {
            let sender = scope.spawn(|| {
                let mut worker = stores[j].attach_worker().unwrap();
                engines[j].expire_secondary_sessions(
                    &mut worker,
                    &std::sync::atomic::AtomicBool::new(false),
                )
            });
            let start = Instant::now();
            while !sender.is_finished() {
                assert!(start.elapsed() < Duration::from_secs(15));
                listener.accept().unwrap();
                std::thread::sleep(Duration::from_millis(2));
            }
            sender.join().unwrap().unwrap();
        });
        drop(contexts);
        let mut worker = stores[i].attach_worker().unwrap();
        let row = stores[i]
            .read_transaction(&mut worker, |tx| {
                tx.get("config", "system.sessions", &reader.to_document().into())
            })
            .unwrap()
            .unwrap();
        assert!(row.get_datetime("lastUse").is_ok());
    }
}

#[test]
fn session_ttl_protects_the_saved_reply_then_retires_all_statements_across_restart() {
    use crate::{replica::participant::Attempt, session::Id, session_cache::Cache};
    use bson::DateTime;
    let root = tempfile::tempdir().unwrap();
    let id = Id::new();
    let write = doc! {"insert":"c","documents":[{"_id":1},{"_id":2},{"_id":3},{"_id":4},{"_id":5},{"_id":6}],
    "lsid":id.to_client(),"txnNumber":4_i64};
    let saved = |store: &Store, worker: &mut Worker| {
        store
            .read_transaction(worker, |tx| {
                let mirror = tx.get("config", "transactions", &id.to_document().into())?;
                assert!(mirror.as_ref().is_none_or(
                    |m| !m.contains_key("statements") && !m.contains_key("onlyStatement")
                ));
                let reply = tx.retry_reply(
                    Attempt {
                        id: &id,
                        number: 4,
                        term: 1,
                    },
                    5,
                    "insert",
                )?;
                assert_eq!(mirror.is_some(), reply.is_some());
                assert_eq!(tx.last_transaction(&id)?.is_some(), reply.is_some());
                Ok(reply)
            })
            .unwrap()
    };
    let before = {
        let (store, mut ctx) = primary(root.path());
        assert_eq!(run(&mut ctx, write.clone()).get_i32("n"), Ok(6));
        set_window(&mut ctx, 0);
        tick(&store);
        compact(&store);
        drop(ctx);
        let mut worker = store.attach_worker().unwrap();
        saved(&store, &mut worker).unwrap()
    };
    let start = DateTime::now().timestamp_millis();
    let at = |seconds: i64| DateTime::from_millis(start + seconds * 1000);
    {
        let (store, mut ctx) = primary(root.path());
        let replay = run(&mut ctx, write);
        assert_eq!(replay.get_i32("n"), Ok(6));
        assert_eq!(replay.get_array("retriedStmtIds").unwrap().len(), 6);
        drop(ctx);
        let mut worker = store.attach_worker().unwrap();
        let cache = Cache::new(8);
        cache.touch(&id, at(0)).unwrap();
        cache
            .refresh(
                &store,
                &mut worker,
                30,
                at(0),
                || Ok(()),
                || Ok(BTreeSet::new()),
            )
            .unwrap()
            .error
            .map_or(Ok(()), Err)
            .unwrap();
        expire(&store, &mut worker, at(1799));
        assert_eq!(saved(&store, &mut worker).as_ref(), Some(&before));
    }
    {
        let (store, ctx) = primary(root.path());
        drop(ctx);
        let mut worker = store.attach_worker().unwrap();
        let cache = Cache::new(8);
        let refresh = |w: &mut Worker, t| {
            let result = cache
                .refresh(&store, w, 30, at(t), || Ok(()), || Ok(BTreeSet::new()))
                .unwrap();
            assert!(result.error.is_none(), "{:?}", result.error);
        };
        // An intervening use survives the first TTL pass and protects the
        // saved result even though the statement itself is over 30 min old.
        cache.touch(&id, at(1799)).unwrap();
        expire(&store, &mut worker, at(1801));
        refresh(&mut worker, 1801);
        assert_eq!(saved(&store, &mut worker).as_ref(), Some(&before));
        expire(&store, &mut worker, at(3600));
        refresh(&mut worker, 3600);
        assert_eq!(saved(&store, &mut worker).as_ref(), Some(&before));
        expire(&store, &mut worker, at(3602));
        refresh(&mut worker, 3602);
        assert_eq!(saved(&store, &mut worker), None);
        #[cfg(feature = "adoption-test-hooks")]
        assert!(physical(&store, &[retry::STATEMENT]) >= 6);
        assert!(store.reclaim_batch(&mut worker).unwrap());
    }
    let (store, mut ctx) = primary(root.path());
    // Reuse the same number *before* the last cleanup batch. Even a slot
    // that is still on disk must not match this new incarnation.
    let fresh = run(
        &mut ctx,
        doc! {"insert":"c","documents":[{"_id":7}],"stmtId":5,
        "lsid":id.to_client(),"txnNumber":4_i64},
    );
    assert_eq!(fresh.get_i32("n"), Ok(1));
    assert!(!fresh.contains_key("retriedStmtIds"));
    drop(ctx);
    let mut worker = store.attach_worker().unwrap();
    reclaim(&store, &mut worker);
    store.maintain_history(Duration::ZERO, true, true).unwrap();
    compact(&store);
    assert!(saved(&store, &mut worker).is_some());
    #[cfg(feature = "adoption-test-hooks")]
    {
        assert_eq!(physical(&store, &[17]), 1);
        assert_eq!(physical(&store, &[retry::STATEMENT]), 1);
        for (name, count) in [("system.sessions", 0), ("transactions", 1)] {
            let prefix = store
                .read_transaction(&mut worker, |tx| {
                    let meta = tx.metadata("config", name, false)?.unwrap();
                    Ok(identifier_index::prefix(1, &meta.id))
                })
                .unwrap();
            assert_eq!(physical(&store, &prefix), count, "{name}");
        }
    }
    assert!(store
        .read_transaction(&mut worker, |tx| tx.get("data", "c", &7.into()))
        .unwrap()
        .is_some());
}

#[cfg(feature = "adoption-test-hooks")]
#[test]
fn a_busy_session_only_keeps_replies_for_its_retryable_number() {
    let root = tempfile::tempdir().unwrap();
    let (store, mut ctx) = primary(root.path());
    let id = crate::session::Id::new().to_client();
    let write = |number: i64, slot: i32| {
        doc! {"findAndModify":"c","query":{"_id":1},"update":{"$inc":{"n":1}},
        "new":true,"upsert":true,"lsid":id.clone(),"txnNumber":number,"stmtId":slot,"$db":"data"}
    };
    for (number, slot) in [(1, 0), (2, 0), (3, 1), (4, 2), (5, 3)] {
        run(&mut ctx, write(number, slot));
    }
    let batch = doc! {"insert":"c","documents":[{"_id":2},{"_id":3},{"_id":4},{"_id":5},{"_id":6}],
    "lsid":id.clone(),"txnNumber":6_i64,"stmtIds":[10,11,12,13,14]};
    run(&mut ctx, batch.clone());
    let replay = run(&mut ctx, batch);
    assert_eq!(replay.get_array("retriedStmtIds").unwrap().len(), 5);
    let latest = run(&mut ctx, write(7, 14));
    assert_eq!(latest.get_document("value").unwrap().get_i32("n"), Ok(6));
    assert_eq!(ctx.execute(&write(5, 3), 1).get_i32("code"), Ok(225));
    drop(ctx);
    let mut worker = store.attach_worker().unwrap();
    store
        .read_transaction(&mut worker, |tx| {
            let key = crate::session::Id::parse_at(&Bson::Document(id.clone()), "lsid")?;
            let mirror = tx
                .get("config", "transactions", &key.to_document().into())?
                .unwrap();
            assert!(!mirror.contains_key("statements") && !mirror.contains_key("onlyStatement"));
            Ok(())
        })
        .unwrap();
    reclaim(&store, &mut worker);
    store.maintain_history(Duration::ZERO, true, true).unwrap();
    compact(&store);
    assert_eq!(physical(&store, &[retry::STATEMENT]), 1);
    drop(worker);
    drop(store);
    let (_store, mut ctx) = primary(root.path());
    let replay = run(&mut ctx, write(7, 14));
    assert_eq!(replay.get_i32("retriedStmtId"), Ok(14));
    assert_eq!(replay.get("value"), latest.get("value"));
}

#[cfg(feature = "adoption-test-hooks")]
#[test]
fn ttl_capped_and_dropped_record_versions_and_delete_markers_leave_the_row_family() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let engine = Engine::new(store.clone());
    let mut ctx = Context::new(engine.clone()).unwrap();
    run(
        &mut ctx,
        doc! {"create":"cap","capped":true,"size":8192,"max":2},
    );
    run(
        &mut ctx,
        doc! {"createIndexes":"ttl","indexes":[{"key":{"expires":1},"name":"time","expireAfterSeconds":0}]},
    );
    run(
        &mut ctx,
        doc! {"createIndexes":"gone","indexes":[{"key":{"expires":1},"name":"time"}]},
    );
    for i in 0..8 {
        for collection in ["cap", "ttl", "gone"] {
            run(
                &mut ctx,
                doc! {"insert":collection,"documents":[{"_id":i,"expires":bson::DateTime::from_millis(1)}]},
            );
        }
    }
    drop(ctx);
    let [cap, ttl, gone] = {
        let mut worker = store.attach_worker().unwrap();
        ["cap", "ttl", "gone"].map(|name| {
            store
                .read_transaction(&mut worker, |tx| {
                    Ok(tx.metadata("data", name, false)?.unwrap())
                })
                .unwrap()
        })
    };
    let [cap_rows, ttl_rows, gone_rows] =
        [&cap, &ttl, &gone].map(|meta| identifier_index::prefix(1, &meta.id));
    let mut ctx = Context::new(engine).unwrap();
    run(&mut ctx, doc! {"drop":"gone"});
    drop(ctx);
    let mut worker = store.attach_worker().unwrap();
    expire(&store, &mut worker, bson::DateTime::now());
    reclaim(&store, &mut worker);
    for prefix in [&cap_rows, &ttl_rows, &gone_rows] {
        assert!(physical(&store, prefix) >= 8);
    }
    store.maintain_history(Duration::ZERO, true, true).unwrap();
    compact(&store);
    assert_eq!(physical(&store, &cap_rows), 2);
    assert_eq!(physical(&store, &ttl_rows), 0);
    assert_eq!(physical(&store, &gone_rows), 0);
    for tree in cleanup::trees(&gone) {
        for kind in [
            identifier_index::NODE_KIND,
            identifier_index::ENTRY_KIND,
            identifier_index::MULTIKEY_KIND,
            RECORD_GENERATION_KIND,
            RECORD_LOCATOR_ID_KIND,
            RECORD_LOCATOR_KIND,
            COLLECTION_REVISION_KIND,
        ] {
            assert_eq!(
                physical(&store, &identifier_index::prefix(kind, tree)),
                0,
                "dropped tree {tree:?}, kind {kind}"
            );
        }
    }
    store
        .read_transaction(&mut worker, |tx| {
            for i in 0..8 {
                assert_eq!(tx.get("data", "cap", &i.into())?.is_some(), i >= 6);
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn change_stream_resumes_from_the_oplog_after_document_history_is_gone() {
    let root = tempfile::tempdir().unwrap();
    let events = {
        let (store, mut ctx) = primary(root.path());
        let cursor = run(
            &mut ctx,
            doc! {"aggregate":"c","pipeline":[{"$changeStream":{}}],"cursor":{"batchSize":0}},
        );
        let id = cursor
            .get_document("cursor")
            .unwrap()
            .get_i64("id")
            .unwrap();
        let inserted = run(&mut ctx, doc! {"insert":"c","documents":[{"_id":1,"n":1}]});
        run(
            &mut ctx,
            doc! {"update":"c","updates":[{"q":{"_id":1},"u":{"$inc":{"n":1}}}]},
        );
        run(
            &mut ctx,
            doc! {"delete":"c","deletes":[{"q":{"_id":1},"limit":1}]},
        );
        assert_eq!(db(&store).oldest_native_read(), None);
        set_window(&mut ctx, 0);
        tick(&store);
        compact(&store);
        let old = ctx.execute(
            &doc! {"find":"c","readConcern":{"level":"snapshot",
            "atClusterTime":inserted.get_timestamp("operationTime").unwrap()},"$db":"data"},
            1,
        );
        assert_eq!(old.get_i32("code"), Ok(239), "{old:?}");
        let reply = run(
            &mut ctx,
            doc! {"getMore":id,"collection":"c","maxTimeMS":5000},
        );
        let events = reply
            .get_document("cursor")
            .unwrap()
            .get_array("nextBatch")
            .unwrap();
        assert_eq!(events.len(), 3, "{events:?}");
        assert_eq!(
            events[0]
                .as_document()
                .unwrap()
                .get_document("fullDocument"),
            Ok(&doc! {"_id":1,"n":1})
        );
        for (event, op) in events.iter().zip(["insert", "update", "delete"]) {
            assert_eq!(
                event.as_document().unwrap().get_str("operationType"),
                Ok(op)
            );
        }
        events.clone()
    };
    let (_store, mut ctx) = primary(root.path());
    let token = events[0]
        .as_document()
        .unwrap()
        .get_document("_id")
        .unwrap();
    let resumed = run(
        &mut ctx,
        doc! {"aggregate":"c","pipeline":[{"$changeStream":{"resumeAfter":token}}],"cursor":{}},
    );
    assert_eq!(
        resumed
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap(),
        &events[1..]
    );
}

#[test]
fn logical_time_uses_durable_marker_versions_and_a_live_cursor_pins_the_selected_time() {
    let root = tempfile::tempdir().unwrap();
    let (at, gap, time) = {
        let (store, mut ctx) = primary(root.path());
        let first = run(
            &mut ctx,
            doc! {"insert":"c","documents":[{"_id":1},{"_id":2}]},
        );
        let at = first.get_timestamp("operationTime").unwrap();
        let time = db(&store).native_clock().unwrap();
        let gap = Timestamp {
            time: at.time + 2,
            increment: 20,
        };
        let changed = run(
            &mut ctx,
            doc! {
                "update":"c","updates":[{"q":{"_id":2},"u":{"$set":{"v":3}}}],
                "$clusterTime":{"clusterTime":gap}
            },
        );
        assert!(changed.get_timestamp("operationTime").unwrap() > gap);
        run(
            &mut ctx,
            doc! {"delete":"c","deletes":[{"q":{"_id":1},"limit":1}]},
        );
        tick(&store);
        compact(&store);
        assert!(db(&store).history_cutoff() < time);
        (at, gap, time)
    };
    let query = doc! {"find":"c","batchSize":1,"readConcern":{"level":"snapshot","atClusterTime":at},"$db":"data"};
    let mark = {
        let (store, mut ctx) = primary(root.path());
        let point = run(
            &mut ctx,
            doc! {
                "find":"c","filter":{"_id":2},"readConcern":{"level":"snapshot","atClusterTime":gap}
            },
        );
        let cursor = point.get_document("cursor").unwrap();
        assert_eq!(cursor.get_timestamp("atClusterTime"), Ok(gap));
        assert_eq!(
            cursor.get_array("firstBatch").unwrap(),
            &[Bson::Document(doc! {"_id":2})]
        );
        let reverse = run(
            &mut ctx,
            doc! {
                "find":"c","sort":{"$natural":-1},"readConcern":{"level":"snapshot","atClusterTime":at}
            },
        );
        assert_eq!(
            reverse
                .get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap(),
            &[
                Bson::Document(doc! {"_id":2}),
                Bson::Document(doc! {"_id":1})
            ]
        );
        let first = run(&mut ctx, query.clone());
        let id = first.get_document("cursor").unwrap().get_i64("id").unwrap();
        assert_ne!(id, 0);
        assert_eq!(db(&store).oldest_native_read(), Some(time));
        assert_eq!(set_window(&mut ctx, 0), 300);
        let before = store.cluster_time();
        tick(&store);
        assert_eq!(store.cluster_time(), before);
        assert_eq!(db(&store).history_cutoff(), time);
        compact(&store);
        let more = run(&mut ctx, doc! {"getMore":id,"collection":"c"});
        let cursor = more.get_document("cursor").unwrap();
        assert_eq!(cursor.get_timestamp("atClusterTime"), Ok(at));
        assert_eq!(
            cursor.get_array("nextBatch").unwrap(),
            &[Bson::Document(doc! {"_id":2})]
        );
        assert_eq!(db(&store).oldest_native_read(), None);
        tick(&store);
        compact(&store);
        let mark = db(&store).history_evidence().unwrap();
        assert!(mark.0 .0 > time);
        assert!(mark.1.is_some());
        assert_eq!(set_window(&mut ctx, 300), 0);
        tick(&store);
        assert_eq!(db(&store).history_evidence().unwrap(), mark);
        let old = ctx.execute(&query, 1);
        assert_eq!(old.get_i32("code"), Ok(239), "{old:?}");
        assert_eq!(old.get_str("codeName"), Ok("SnapshotTooOld"));
        mark
    };
    let (store, mut ctx) = primary(root.path());
    assert_eq!(db(&store).history_evidence().unwrap(), mark);
    assert_eq!(ctx.execute(&query, 1).get_i32("code"), Ok(239));
    let now = run(&mut ctx, doc! {"find":"c"});
    assert_eq!(
        now.get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap(),
        &[Bson::Document(doc! {"_id":2,"v":3})]
    );
}

#[test]
fn transaction_keeps_its_original_sequence_and_releases_it_on_abort() {
    let root = tempfile::tempdir().unwrap();
    let (store, mut ctx) = primary(root.path());
    run(&mut ctx, doc! {"insert":"c","documents":[{"_id":1}]});
    let start = db(&store).native_clock().unwrap();
    let session = crate::session::Id::new().to_client();
    let mut find = doc! {"find":"c","lsid":session.clone(),"txnNumber":1_i64,
    "startTransaction":true,"autocommit":false,"readConcern":{"level":"snapshot"}};
    run(&mut ctx, find.clone());
    run(
        &mut ctx,
        doc! {"delete":"c","deletes":[{"q":{"_id":1},"limit":1}]},
    );
    set_window(&mut ctx, 0);
    tick(&store);
    assert_eq!(db(&store).history_cutoff(), start);
    compact(&store);
    find.remove("startTransaction");
    find.remove("readConcern");
    let rows = run(&mut ctx, find);
    assert_eq!(
        rows.get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap(),
        &[Bson::Document(doc! {"_id":1})]
    );
    run(
        &mut ctx,
        doc! {"abortTransaction":1,"lsid":session,"txnNumber":1_i64,"autocommit":false,"$db":"admin"},
    );
    tick(&store);
    assert!(db(&store).history_cutoff() > start);
    assert_eq!(db(&store).oldest_native_read(), None);
}

#[test]
fn idle_transaction_releases_history_at_the_configured_lifetime() {
    let root = tempfile::tempdir().unwrap();
    let (store, mut ctx) = primary(root.path());
    run(&mut ctx, doc! {"insert":"c","documents":[{"_id":1}]});
    let at = db(&store).native_clock().unwrap();
    run(
        &mut ctx,
        doc! {"setParameter":1,"transactionLifetimeLimitSeconds":1,
        "minSnapshotHistoryWindowInSeconds":0,"$db":"admin"},
    );
    let id = crate::session::Id::new();
    run(
        &mut ctx,
        doc! {"find":"c","lsid":id.to_client(),"txnNumber":1_i64,
        "startTransaction":true,"autocommit":false,"readConcern":{"level":"snapshot"}},
    );
    let registry = &store.replica.get().unwrap().participants;
    // A cache sweep must not discard an unresolved transaction.
    registry.expire(Duration::ZERO).unwrap();
    assert!(registry.contains(&id).unwrap());
    assert_eq!(db(&store).oldest_native_read(), Some(at));
    run(&mut ctx, doc! {"insert":"c","documents":[{"_id":2}]});
    tick(&store);
    assert_eq!(db(&store).history_cutoff(), at);
    std::thread::sleep(Duration::from_secs(1));
    registry.reap().unwrap();
    assert_eq!(db(&store).oldest_native_read(), None);
    tick(&store);
    assert!(db(&store).history_cutoff() > at);
    let ended = ctx.execute(
        &doc! {"find":"c","lsid":id.to_client(),"txnNumber":1_i64,
        "autocommit":false,"$db":"data"},
        1,
    );
    assert_eq!(ended.get_i32("code"), Ok(251), "{ended:?}");
}

#[cfg(feature = "adoption-test-hooks")]
#[test]
fn an_interrupted_ordered_mark_reopens_at_exactly_one_side_of_the_batch() {
    use sto_rocksdb::ApplyFault;
    for fault in [ApplyFault::BeforeBatch, ApplyFault::AfterBatch] {
        let root = tempfile::tempdir().unwrap();
        let (cut, before) = {
            let store = Store::open(root.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            store
                .transaction(&mut worker, |tx| tx.insert("d", "c", &doc! {"_id":1}))
                .unwrap();
            let database = db(&store);
            let cut = database.native_clock().unwrap();
            let before = database.applied().unwrap().index;
            database.inject_apply_fault(fault);
            assert!(store.maintain_history(Duration::ZERO, true, true).is_err());
            assert!(database.is_fenced());
            (cut, before)
        };
        let store = Store::open(root.path()).unwrap();
        let applied = matches!(fault, ApplyFault::AfterBatch);
        assert_eq!(
            db(&store).applied().unwrap().index,
            before + u64::from(applied)
        );
        assert_eq!(
            db(&store).history_mark(),
            if applied {
                (cut, before + 1)
            } else {
                (MakoTimestamp::ZERO, 0)
            }
        );
        store.maintain_history(Duration::ZERO, true, true).unwrap();
        compact(&store);
        assert_eq!(db(&store).history_mark(), (cut, before + 1));
        assert!(db(&store).entry_fingerprint(before).is_err());
        assert_eq!(
            db(&store).entry_fingerprint(before + 1).unwrap(),
            db(&store).history_evidence().unwrap().1.unwrap().1
        );
        let mut worker = store.attach_worker().unwrap();
        assert_eq!(
            store
                .read_transaction(&mut worker, |tx| tx.get("d", "c", &1.into()))
                .unwrap(),
            Some(doc! {"_id":1})
        );
        store
            .transaction(&mut worker, |tx| tx.delete("d", "c", &1.into()))
            .unwrap();
        assert!(db(&store).native_clock().unwrap() > cut);
    }
}
