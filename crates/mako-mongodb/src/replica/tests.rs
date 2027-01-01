use super::*;
use crate::{
    document::{Context, Engine},
    startup::Startup,
};

fn open(store: Arc<Store>, port: u16) -> Result<Arc<Engine>> {
    let startup = Startup::parse(
        ["mako-mongodb", "--dbpath", "unused", "--replSet", "rs"]
            .map(String::from)
            .to_vec(),
    )
    .unwrap()
    .unwrap();
    Engine::for_listener(store, startup, SocketAddr::from(([127, 0, 0, 1], port)))
}
fn run(ctx: &mut Context, mut cmd: Document) -> Document {
    cmd.insert("$db", "admin");
    let r = ctx.execute(&cmd, 1);
    assert_eq!(r.get_f64("ok"), Ok(1.0), "{cmd:?} {r:?}");
    r
}

fn race(store: Arc<Store>) -> (ObjectId, i64) {
    let engine = open(store, 27018).unwrap();
    let mut ctx = Context::new(engine.clone()).unwrap();
    let first = run(&mut ctx, doc! {"hello":1});
    let prior = first.get_document("topologyVersion").unwrap().clone();
    assert_eq!(first.get_bool("isWritablePrimary"), Ok(false));
    let gate = Arc::new(std::sync::Barrier::new(5));
    let waiters = (0..5)
        .map(|i| {
            let engine = engine.clone();
            let prior = prior.clone();
            let gate = gate.clone();
            std::thread::spawn(move || {
                let mut ctx = Context::new(engine).unwrap();
                gate.wait();
                if i == 4 {
                    let hello = run(
                        &mut ctx,
                        doc! {"hello":1,"topologyVersion":prior,"maxAwaitTimeMS":3000},
                    );
                    assert_eq!(hello.get_bool("isWritablePrimary"), Ok(true));
                    return None;
                }
                let reply = ctx.execute(&doc! {"replSetInitiate":1,"$db":"admin"}, i + 1);
                Some(reply.get_i32("code").unwrap_or(0))
            })
        })
        .collect::<Vec<_>>();
    let mut codes = waiters
        .into_iter()
        .filter_map(|handle| handle.join().unwrap())
        .collect::<Vec<_>>();
    codes.sort();
    assert_eq!(codes, [0, 23, 23, 23]);
    let config = run(&mut ctx, doc! {"replSetGetConfig":1});
    let config = config.get_document("config").unwrap();
    assert_eq!(config.get_str("_id"), Ok("rs"));
    let id = config
        .get_document("settings")
        .unwrap()
        .get_object_id("replicaSetId")
        .unwrap();
    let term = run(&mut ctx, doc! {"replSetGetStatus":1})
        .get_i64("term")
        .unwrap();
    (id, term)
}
#[test]
fn initialize_exactly_once_in_memory() {
    race(Store::in_memory().unwrap());
}

#[test]
fn preimage_metrics_track_committed_batches_across_collection_boundaries() {
    use crate::storage::ttl::Pass;
    let store = Store::in_memory().unwrap();
    let engine = open(store.clone(), 27018).unwrap();
    let mut ctx = Context::new(engine.clone()).unwrap();
    run(&mut ctx, doc! {"replSetInitiate":1});
    run(
        &mut ctx,
        doc! {"setClusterParameter":{"changeStreamOptions":{"preAndPostImages":{"expireAfterSeconds":4}}}},
    );
    let before = DateTime::now();
    for collection in ["first", "second"] {
        let exec = |ctx: &mut Context, mut command: Document| {
            command.insert("$db", "stream");
            let result = ctx.execute(&command, 1);
            assert_eq!(result.get_f64("ok"), Ok(1.0), "{result:?}");
            result
        };
        exec(
            &mut ctx,
            doc! {"create":collection, "changeStreamPreAndPostImages":{"enabled":true}},
        );
        let rows: Vec<_> = (0..40).map(|n| doc! {"_id": n}).collect();
        assert_eq!(
            exec(&mut ctx, doc! {"insert":collection, "documents":rows}).get_i32("n"),
            Ok(40)
        );
        assert_eq!(
            exec(
                &mut ctx,
                doc! {"delete":collection, "deletes":[{"q":{}, "limit":0}]}
            )
            .get_i32("n"),
            Ok(40)
        );
    }
    drop(ctx);
    let mut worker = store.attach_worker().unwrap();
    let bytes = store
        .read_transaction(&mut worker, |tx| {
            let rows = tx.scan("config", "system.preimages", None, 100)?;
            assert_eq!(rows.len(), 80);
            Ok(rows
                .iter()
                .map(|(_, doc)| crate::codec::encode(doc).unwrap().len() as i64)
                .sum::<i64>())
        })
        .unwrap();
    for (n, now) in [
        before,
        DateTime::from_millis(DateTime::now().timestamp_millis() + 5000),
    ]
    .into_iter()
    .enumerate()
    {
        let mut pass = Pass::new();
        while store.ttl_batch(&mut worker, &mut pass, now).unwrap() {}
        let images = engine.image_stats(&mut worker).unwrap().unwrap();
        assert_eq!(images.get_i64("expireAfterSeconds"), Ok(4));
        let job = images.get_document("purgingJob").unwrap();
        let completed = n as i64 + 1;
        assert_eq!(job.get_i64("totalPass"), Ok(completed));
        assert_eq!(job.get_i64("scannedCollections"), Ok(completed));
        assert_eq!(job.get_i64("scannedInternalCollections"), Ok(2 * completed));
        assert_eq!(job.get_i64("docsDeleted"), Ok(80 * n as i64));
        assert_eq!(job.get_i64("bytesDeleted"), Ok(bytes * n as i64));
        assert!(job.get_i64("maxStartWallTimeMillis").unwrap() >= before.timestamp_millis());
    }
    drop(worker);
    let mut ctx = Context::new(engine).unwrap();
    let status = run(
        &mut ctx,
        doc! {"serverStatus":1,"none":1,"changeStreamPreImages":1},
    );
    assert!(status.contains_key("changeStreamPreImages"));
    let skipped = run(&mut ctx, doc! {"serverStatus":1,"changeStreamPreImages":0});
    assert!(!skipped.contains_key("changeStreamPreImages"));
}

#[test]
fn cluster_read_limit_restores_and_rejects_partial_changes() {
    let dir = tempfile::tempdir().unwrap();
    for start in [true, false] {
        let store = Store::open(dir.path()).unwrap();
        let mut ctx = Context::new(open(store.clone(), 27018).unwrap()).unwrap();
        if start {
            run(&mut ctx, doc! {"replSetInitiate":1});
            run(
                &mut ctx,
                doc! {"setClusterParameter":{"defaultMaxTimeMS":{"readOperations":5000}}},
            );
        }
        let node = store.replica.get().unwrap();
        let limit = || node.read_limit.budget("find", &doc! {});
        assert_eq!(limit(), Some(Duration::from_secs(5)));
        let invalid = doc! {"setClusterParameter":{"defaultMaxTimeMS":{"readOperations":0},
        "changeStreamOptions":{"preAndPostImages":{"expireAfterSeconds":100}}},"$db":"admin"};
        assert_eq!(ctx.execute(&invalid, 1).get_f64("ok"), Ok(0.0));
        assert_eq!(limit(), Some(Duration::from_secs(5)));
        if !start {
            run(
                &mut ctx,
                doc! {"setClusterParameter":{"defaultMaxTimeMS":{"readOperations":0}}},
            );
            assert_eq!(limit(), None);
        }
    }
}

#[test]
fn cluster_parameter_updates_stop_after_stepdown() {
    // cluster.set requires a writable primary on a replicated deployment.
    let store = Store::in_memory().unwrap();
    let mut ctx = Context::new(primary(store.clone())).unwrap();
    let set = |ms: i32| doc! {"setClusterParameter":{"defaultMaxTimeMS":{"readOperations":ms}},"$db":"admin"};
    run(&mut ctx, set(314));
    run(&mut ctx, doc! {"replSetStepDown":60,"force":true});
    let node = store.replica.get().unwrap();
    let previous = node.last();
    assert_eq!(ctx.execute(&set(617), 1).get_i32("code"), Ok(10107));
    assert_eq!(node.last(), previous);
    assert_eq!(
        node.read_limit.budget("find", &doc! {}),
        Some(Duration::from_millis(314))
    );
}

#[test]
fn cluster_parameter_time_matches_commit_on_repeated_updates() {
    let store = Store::in_memory().unwrap();
    let mut ctx = Context::new(open(store.clone(), 27018).unwrap()).unwrap();
    run(&mut ctx, doc! {"replSetInitiate":1});
    let node = store.replica.get().unwrap();
    for limit in [5000, 12000, 0] {
        let previous = node.last();
        run(
            &mut ctx,
            doc! {"setClusterParameter":{"defaultMaxTimeMS":{"readOperations":limit}}},
        );
        let current = node.last();
        assert!(current > previous);
        let response = run(&mut ctx, doc! {"getClusterParameter":"defaultMaxTimeMS"});
        let setting = response.get_array("clusterParameters").unwrap()[0]
            .as_document()
            .unwrap();
        assert_eq!(setting.get_timestamp("clusterParameterTime"), Ok(current));
        assert_eq!(setting.get_i64("readOperations"), Ok(i64::from(limit)));
    }
}

#[test]
fn user_write_block_fences_pending_batch_and_survives_restart() {
    let path = tempfile::tempdir().unwrap();
    let insert = doc! {"insert":"reports","documents":[{"_id":1}],"$db":"work"};
    {
        let store = Store::open(path.path()).unwrap();
        let engine = open(store.clone(), 27018).unwrap();
        let mut ctx = Context::new(engine.clone()).unwrap();
        run(&mut ctx, doc! {"replSetInitiate":1});
        drop(ctx);
        let node = store.replica.get().unwrap();
        let _member = Scope::enter(node);
        let mut worker = store.attach_worker().unwrap();
        let batch = store.begin_batch(&mut worker).unwrap();
        worker.attach_batch(batch);
        store
            .transaction(&mut worker, |tx| {
                tx.insert("work", "reports", &doc! {"_id":1})
            })
            .unwrap();
        let pending = worker.take_batch();
        let previous = node.last();
        std::thread::spawn(move || {
            let mut controller = Context::new(engine).unwrap();
            run(
                &mut controller,
                doc! {"setUserWriteBlockMode":1,"global":true,"reason":"DiskUseThresholdExceeded"},
            );
        })
        .join()
        .unwrap();
        assert!(node.last() > previous);
        let result = store.commit_batch(&mut worker, pending, |_| Ok(()));
        assert_eq!(result.unwrap_err().code, 371);
    }
    {
        let store = Store::open(path.path()).unwrap();
        let mut ctx = Context::new(open(store, 27018).unwrap()).unwrap();
        assert_eq!(ctx.execute(&insert, 1).get_i32("code"), Ok(371));
        let conflict = ctx.execute(
            &doc! {"setUserWriteBlockMode":1,"global":true,"$db":"admin"},
            1,
        );
        assert_eq!(conflict.get_i32("code"), Ok(20));
        assert!(conflict
            .get_str("errmsg")
            .unwrap()
            .contains("DiskUseThresholdExceeded"));
        run(&mut ctx, doc! {"setUserWriteBlockMode":1,"global":false});
    }
    let store = Store::open(path.path()).unwrap();
    let mut ctx = Context::new(open(store, 27018).unwrap()).unwrap();
    assert_eq!(ctx.execute(&insert, 1).get_i32("n"), Ok(1));
}

#[test]
fn durable_election_rechecks_endpoint_before_installing_term() {
    let directory = tempfile::tempdir().unwrap();
    let store = || Store::open(directory.path()).unwrap();
    let (id, term) = race(store());
    assert_eq!(open(store(), 27019).err().unwrap().code, 93);
    let mut ctx = Context::new(open(store(), 27018).unwrap()).unwrap();
    let config = run(&mut ctx, doc! {"replSetGetConfig":1});
    let config = config.get_document("config").unwrap();
    assert_eq!(
        config
            .get_document("settings")
            .unwrap()
            .get_object_id("replicaSetId"),
        Ok(id)
    );
    assert_eq!(
        run(&mut ctx, doc! {"replSetGetStatus":1}).get_i64("term"),
        Ok(term + 1)
    );
}

#[test]
fn invalid_configuration_does_not_publish_a_replica_set() {
    let mut ctx = Context::new(open(Store::in_memory().unwrap(), 27018).unwrap()).unwrap();
    let result = ctx.execute(
        &doc! {"replSetInitiate":{"_id":"rs","members":[{"_id":0,"host":"localhost:27018"}],
        "settings":{"getLastErrorDefaults":{"w":"majority"}}},"$db":"admin"},
        1,
    );
    assert_eq!(result.get_i32("code"), Ok(20));
    let hello = run(&mut ctx, doc! {"hello":1});
    assert_eq!(hello.get_bool("isWritablePrimary"), Ok(false));
    assert!(!hello.contains_key("operationTime"));
    assert_eq!(
        ctx.execute(&doc! {"replSetGetConfig":1,"$db":"admin"}, 1)
            .get_i32("code"),
        Ok(94)
    );
}

fn primary(store: Arc<Store>) -> Arc<Engine> {
    let engine = open(store, 27018).unwrap();
    let mut ctx = Context::new(engine.clone()).unwrap();
    if run(&mut ctx, doc! {"hello":1}).get_bool("isWritablePrimary") != Ok(true) {
        run(&mut ctx, doc! {"replSetInitiate":1});
    }
    engine
}

fn request(ctx: &mut Context, id: &Document, n: i64, mut command: Document) -> Document {
    command.insert("lsid", id.clone());
    command.insert("txnNumber", n);
    if !command.contains_key("$db") {
        command.insert("$db", "data");
    }
    ctx.execute(&command, 1)
}

#[test]
fn maintenance_admission_covers_replicated_and_member_local_data() {
    let mut ctx = Context::new(primary(Store::in_memory().unwrap())).unwrap();
    for db in ["sample", "local"] {
        let insert = doc! {"insert":"reports","documents":[{"_id":1}],"$db":db};
        assert_eq!(ctx.execute(&insert, 1).get_f64("ok"), Ok(1.0));
        for request in [
            doc! {"reIndex":"reports","$db":db},
            doc! {"compact":"reports","$db":db},
            doc! {"compact":"reports","force":false,"$db":db},
        ] {
            assert_eq!(ctx.execute(&request, 1).get_f64("ok"), Ok(0.0));
        }
        let allowed = doc! {"compact":"reports","force":true,"$db":db};
        let result = ctx.execute(&allowed, 1);
        assert_eq!(result.get_f64("ok"), Ok(1.0), "{result:?}");
        assert!(result.contains_key("bytesFreed"));
    }
}

#[test]
fn commit_faults_preserve_the_retry_record_only_after_publication() {
    let startup = Startup::parse(
        [
            "mako-mongodb",
            "--dbpath",
            "unused",
            "--replSet",
            "rs",
            "--setParameter",
            "enableTestCommands=1",
        ]
        .map(String::from)
        .to_vec(),
    )
    .unwrap()
    .unwrap();
    let server = Engine::for_listener(
        Store::in_memory().unwrap(),
        startup,
        SocketAddr::from(([127, 0, 0, 1], 27018)),
    )
    .unwrap();
    let mut ctx = Context::new(server).unwrap();
    run(&mut ctx, doc! {"replSetInitiate":1});
    let session = crate::session::Id::new().to_client();
    let write =
        doc! {"update":"items","updates":[{"q":{"_id":1},"u":{"$inc":{"n":1}},"upsert":true}]};
    let point = "onPrimaryTransactionalWrite";
    run(
        &mut ctx,
        doc! {"configureFailPoint":point,"mode":{"times":1},
        "data":{"closeConnection":false,"failBeforeCommitExceptionCode":1}},
    );
    assert_eq!(
        request(&mut ctx, &session, 1, write.clone()).get_i32("code"),
        Ok(1)
    );
    assert!(!ctx.close_without_reply);
    let published = request(&mut ctx, &session, 1, write.clone());
    assert!(published.contains_key("upserted"));
    assert!(!published.contains_key("retriedStmtIds"));
    run(
        &mut ctx,
        doc! {"configureFailPoint":point,"mode":{"times":1}},
    );
    let replay = request(&mut ctx, &session, 1, write.clone());
    assert!(replay.contains_key("retriedStmtIds"));
    assert!(!ctx.close_without_reply);
    request(&mut ctx, &session, 2, write.clone());
    assert!(ctx.close_without_reply);
    let replay = request(&mut ctx, &session, 2, write);
    assert!(replay.contains_key("retriedStmtIds"));
    assert!(!ctx.close_without_reply);
    let total = run(&mut ctx, doc! {"configureFailPoint":point,"mode":"off"});
    assert_eq!(total.get_i64("count"), Ok(2));
    let actual = ctx.execute(&doc! {"find":"items","filter":{},"$db":"data"}, 1);
    assert_eq!(
        actual
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap(),
        &[Bson::Document(doc! {"_id":1,"n":2})]
    );
}

#[test]
fn retry_is_per_session_and_statement_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let id = crate::session::Id::new().to_client();
    let change = doc! {"findAndModify":"c","query":{"_id":1},"update":{"$inc":{"n":1}},"new":true,"stmtId":9};
    {
        let mut ctx = Context::new(primary(Store::open(dir.path()).unwrap())).unwrap();
        let insert = doc! {"insert":"c","documents":[{"_id":1,"n":0},{"_id":2}],"stmtId":17};
        assert_eq!(request(&mut ctx, &id, 1, insert).get_i32("n"), Ok(2));
        let retry = request(
            &mut ctx,
            &id,
            1,
            doc! {"insert":"c","documents":[{"_id":2},{"_id":3}],"stmtIds":[18,22]},
        );
        assert_eq!(retry.get_i32("n"), Ok(2));
        assert_eq!(
            retry.get_array("retriedStmtIds").unwrap(),
            &[Bson::Int32(18)]
        );
        let before = request(&mut ctx, &id, 2, change.clone());
        assert_eq!(before.get_document("value").unwrap().get_i32("n"), Ok(1));
        let other = crate::session::Id::new().to_client();
        let after = request(&mut ctx, &other, 2, change.clone());
        assert_eq!(after.get_document("value").unwrap().get_i32("n"), Ok(2));
    }
    let store = Store::open(dir.path()).unwrap();
    let mut ctx = Context::new(primary(store.clone())).unwrap();
    let position = store.cluster_time();
    let replay = request(&mut ctx, &id, 2, change.clone());
    assert_eq!(replay.get_i32("retriedStmtId"), Ok(9));
    assert_eq!(replay.get_document("value").unwrap().get_i32("n"), Ok(1));
    assert_eq!(store.cluster_time(), position);
    let stale = request(&mut ctx, &id, 1, change);
    assert_eq!(stale.get_i32("code"), Ok(225));
    let actual = ctx.execute(&doc! {"find":"c","filter":{"_id":1},"$db":"data"}, 1);
    assert_eq!(
        actual["cursor"]
            .as_document()
            .unwrap()
            .get_array("firstBatch")
            .unwrap(),
        &[Bson::Document(doc! {"_id":1,"n":2})]
    );
}

#[test]
fn simultaneous_retries_publish_once_in_memory() {
    let engine = primary(Store::in_memory().unwrap());
    let id = crate::session::Id::new().to_client();
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let threads=(0..8).map(|n|{
        let engine=engine.clone();
        let barrier=barrier.clone();
        let id=id.clone();
        std::thread::spawn(move||{
            let mut ctx=Context::new(engine).unwrap();
            barrier.wait();
            let reply=request(&mut ctx,&id,1,doc!{"update":"rows","updates":[{"q":{"_id":n},"u":{"$inc":{"n":1}},"upsert":true}]});
            assert_eq!(reply.get_i32("n"),Ok(1),"{reply:?}");
            (reply.get_array("upserted").unwrap().clone(),reply.contains_key("retriedStmtIds"))
        })
    }).collect::<Vec<_>>();
    let replies = threads
        .into_iter()
        .map(|t| t.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(replies.iter().filter(|r| r.1).count(), 7);
    assert!(replies.iter().all(|r| r.0 == replies[0].0));
}

fn transaction(ctx: &mut Context, id: &Document, n: i64, mut q: Document, start: bool) -> Document {
    q.insert("autocommit", false);
    if start {
        q.insert("startTransaction", true);
    }
    request(ctx, id, n, q)
}

#[test]
fn indirect_writes_cannot_replace_member_state() {
    let root = tempfile::tempdir().unwrap();
    for store in [
        Store::in_memory().unwrap(),
        Store::open(root.path()).unwrap(),
    ] {
        let engine = primary(store.clone());
        let mut ctx = Context::new(engine.clone()).unwrap();
        let before = run(&mut ctx, doc! {"replSetGetConfig":1});
        let config = before.get_document("config").unwrap();
        let start = ctx.execute(&doc! {"find":"oplog.rs","$db":"local"}, 1);
        let rows = start
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap();
        for collection in [OPLOG, COLLECTION] {
            let target = format!("local.{collection}");
            for cmd in [
                doc! {"insert":collection,"documents":[{"_id":20}],"$db":"local"},
                doc! {"createIndexes":collection,"indexes":[{"name":"x","key":{"x":1}}],"$db":"local"},
                doc! {"drop":collection,"$db":"local"},
                doc! {"update":collection,"updates":[{"q":{},"u":{"$set":{"bad":true}}}],"$db":"local"},
                doc! {"findAndModify":collection,"query":{},"remove":true,"$db":"local"},
                doc! {"delete":collection,"deletes":[{"q":{},"limit":0}],"$db":"local"},
                doc! {"bulkWrite":1,"ops":[{"insert":0,"document":{"_id":"bad"}}],"nsInfo":[{"ns":&target}],"$db":"admin"},
            ] {
                let result = ctx.execute(&cmd, 1);
                assert_eq!(result.get_i32("code"), Ok(20), "{cmd:?} {result:?}");
            }
        }
        let result = ctx.execute(&doc! {"dropDatabase":1,"$db":"local"}, 1);
        assert_eq!(result.get_i32("code"), Ok(20));
        let after = run(&mut ctx, doc! {"replSetGetConfig":1});
        assert_eq!(after.get_document("config"), Ok(config));
        let end = ctx.execute(&doc! {"find":"oplog.rs","$db":"local"}, 1);
        assert_eq!(
            end.get_document("cursor").unwrap().get_array("firstBatch"),
            Ok(rows)
        );
        run(
            &mut ctx,
            doc! {"setDefaultRWConcern":1,"defaultWriteConcern":{"w":"majority"}},
        );
        drop(ctx);
        let mut w = store.attach_worker().unwrap();
        for err in [
            store
                .transaction(&mut w, |tx| tx.drop_collection("config", "settings"))
                .unwrap_err(),
            store
                .transaction(&mut w, |tx| {
                    tx.rename_collection(("config", "other"), ("config", "settings"), true)
                })
                .unwrap_err(),
            store
                .transaction(&mut w, |tx| {
                    tx.rename_collection(("config", "settings"), ("config", "other"), true)
                })
                .unwrap_err(),
            store
                .transaction(&mut w, |tx| tx.start_output("config", "settings", None))
                .unwrap_err(),
        ] {
            assert_eq!(err.code, 20, "{err:?}");
        }
        for (db, coll) in [
            ("local", OPLOG),
            ("local", COLLECTION),
            ("config", "transactions"),
        ] {
            for err in [
                store
                    .transaction(&mut w, |tx| tx.drop_collection(db, coll))
                    .unwrap_err(),
                store
                    .transaction(&mut w, |tx| {
                        tx.rename_collection((db, "other"), (db, coll), true)
                    })
                    .unwrap_err(),
                store
                    .transaction(&mut w, |tx| {
                        tx.rename_collection((db, coll), (db, "other"), true)
                    })
                    .unwrap_err(),
                store
                    .transaction(&mut w, |tx| tx.start_output(db, coll, None))
                    .unwrap_err(),
                store
                    .transaction(&mut w, |tx| tx.insert(db, coll, &doc! {"_id":1}))
                    .unwrap_err(),
            ] {
                assert_eq!(err.code, 20, "{db}.{coll} {err:?}");
            }
        }
        let err = store
            .transaction(&mut w, |tx| {
                tx.insert(
                    "config",
                    "settings",
                    &doc! {"_id":"ReadWriteConcernDefaults"},
                )
            })
            .unwrap_err();
        assert_eq!(err.code, 20);
    }
}

#[test]
fn member_deltas_replay_to_the_same_bson() {
    let root = tempfile::tempdir().unwrap();
    for store in [
        Store::in_memory().unwrap(),
        Store::open(root.path()).unwrap(),
    ] {
        let mut ctx = Context::new(primary(store)).unwrap();
        let row = doc! {"_id":3,"doc":{"b":2,"a":1},"items":[{"v":1},{"v":2}],"z":"a".repeat(128)};
        let result = ctx.execute(&doc! {"insert":"rows","documents":[&row],"$db":"data"}, 1);
        assert_eq!(result.get_i32("n"), Ok(1), "{result:?}");
        let mut replayed = row;
        for update in [
            Bson::Document(doc! {"$inc":{"items.$[].v":1}}),
            doc! {"$set":{"items.2.a":5,"items.8":Bson::Null,"doc.b":2_i64}}.into(),
            doc! {"$set":{"doc":{"a":2,"b":2_i64}}}.into(),
            doc! {"$rename":{"doc.a":"doc.c"}}.into(),
            doc! {"$push":{"items":Bson::Null}}.into(),
            doc! {"$unset":{"items.1.v":1,"doc.c":1}}.into(),
            doc! {"$set":{"items.1.z":-0.0,"new.n":9}}.into(),
            doc! {"$set":{"items.1.z":0.0,"new.n":9_i64}}.into(),
            Bson::Array(vec![doc! {"$set":{"items":[1,2,3,4,5]}}.into()]),
            Bson::Array(vec![doc! {"$set":{"items":[1,2,3,4]}}.into()]),
        ] {
            let result = ctx.execute(
                &doc! {"update":"rows","updates":[{"q":{"_id":3},"u":&update}],"$db":"data"},
                1,
            );
            assert_eq!(result.get_i32("nModified"), Ok(1), "{update:?} {result:?}");
            let mut read = |cmd: Document| {
                let reply = ctx.execute(&cmd, 1);
                reply
                    .get_document("cursor")
                    .unwrap()
                    .get_array("firstBatch")
                    .unwrap()[0]
                    .as_document()
                    .unwrap()
                    .clone()
            };
            let op = read(
                doc! {"find":OPLOG,"filter":{"ns":"data.rows","op":"u"},"sort":{"$natural":-1},"limit":1,"$db":"local"},
            );
            let delta = op.get_document("o").unwrap().get_document("diff").unwrap();
            replayed = crate::document::apply_ops::replay_delta(replayed, delta).unwrap();
            let actual = read(doc! {"find":"rows","$db":"data"});
            assert_eq!(
                crate::codec::encode(&replayed).unwrap(),
                crate::codec::encode(&actual).unwrap(),
                "{update:?} {delta:?}"
            );
        }
    }
}

#[test]
fn idle_primary_notes_use_local_time_and_obey_write_settings() {
    let store = Store::in_memory().unwrap();
    let engine = primary(store.clone());
    let node = store.replica.get().unwrap();
    let mut worker = store.attach_worker().unwrap();
    let mut clock = Periodic::default();
    let start = Instant::now();
    let before = node.last();
    let observed = Timestamp {
        time: before.time + 20,
        increment: 1,
    };
    let meta = doc! {"$clusterTime":{"clusterTime":observed}};
    node.observe_time(&meta, true).unwrap();
    assert_eq!(node.logical_time(), before);
    node.observe_time(&meta, false).unwrap();
    assert_eq!(node.logical_time(), observed);
    for seconds in [0, 9] {
        clock
            .tick(
                node,
                &store,
                &mut worker,
                start + Duration::from_secs(seconds),
            )
            .unwrap();
        assert_eq!(node.last(), before);
    }
    clock
        .tick(node, &store, &mut worker, start + Duration::from_secs(10))
        .unwrap();
    let first = node.last();
    assert!(first > observed);
    let command = |cmd| {
        let engine = Arc::clone(&engine);
        std::thread::spawn(move || run(&mut Context::new(engine).unwrap(), cmd))
            .join()
            .unwrap()
    };
    command(doc! {"setParameter":1,"writePeriodicNoops":false});
    clock
        .tick(node, &store, &mut worker, start + Duration::from_secs(20))
        .unwrap();
    assert_eq!(node.last(), first);
    command(doc! {"setParameter":1,"writePeriodicNoops":true});
    clock
        .tick(node, &store, &mut worker, start + Duration::from_secs(21))
        .unwrap();
    command(doc! {"appendOplogNote":1,"data":{"writer":true}});
    let user = node.last();
    assert!(user > first);
    clock
        .tick(node, &store, &mut worker, start + Duration::from_secs(32))
        .unwrap();
    assert_eq!(node.last(), user);
    command(doc! {"replSetStepDown":60,"force":true});
    clock
        .tick(node, &store, &mut worker, start + Duration::from_secs(43))
        .unwrap();
    assert_eq!(node.last(), user);
}

#[test]
fn causal_write_bound_is_limited_to_supported_member_operations() {
    use crate::read_metadata::write_time_bound;
    let store = Store::in_memory().unwrap();
    let _engine = primary(store.clone());
    let node = store.replica.get().unwrap();
    let time = node.last();
    let mut cmd = doc! {"readConcern":{"afterClusterTime":time}};
    assert!(write_time_bound(&cmd, "create").is_none());
    let _member = Scope::enter(node);
    for name in [
        "insert",
        "bulkWrite",
        "create",
        "dropIndexes",
        "dropDatabase",
    ] {
        assert!(write_time_bound(&cmd, name).is_some());
    }
    for name in ["renameCollection", "listIndexes", "getMore", "collMod"] {
        assert!(write_time_bound(&cmd, name).is_none());
    }
    cmd.insert("autocommit", false);
    assert!(write_time_bound(&cmd, "insert").is_none());
    cmd.remove("autocommit");
    cmd.insert(
        "readConcern",
        doc! {"afterClusterTime":time,"level":"majority"},
    );
    assert!(write_time_bound(&cmd, "bulkWrite").is_none());
}

#[test]
fn causal_write_waits_for_application_and_leaves_no_effect_on_timeout() {
    let store = Store::in_memory().unwrap();
    let mut ctx = Context::new(primary(store.clone())).unwrap();
    let first = ctx.execute(
        &doc! {"insert":"c","documents":[{"_id":1,"v":0}],"$db":"data"},
        1,
    );
    let at = first.get_timestamp("operationTime").unwrap();
    let next = Timestamp {
        time: at.time,
        increment: at.increment + 1,
    };
    let mut change = doc! {
        "update":"c", "updates":[{"q":{"_id":1},"u":{"$inc":{"v":1}}}],
        "readConcern":{"afterClusterTime":next}, "$clusterTime":{"clusterTime":next},
        "maxTimeMS":20, "$db":"data"
    };
    // Learning a later logical time does not advance the applied position.
    assert_eq!(ctx.execute(&change, 1).get_i32("code"), Ok(50));
    assert_eq!(store.replica.get().unwrap().last(), at);
    change.remove("$clusterTime");
    change.remove("maxTimeMS");
    for invalid in [
        doc! {"afterClusterTime": Timestamp { time: 0, increment: 0 }},
        doc! {"afterClusterTime": "invalid"},
        doc! {"afterClusterTime": at, "unknown": 1},
    ] {
        change.insert("readConcern", invalid);
        assert_eq!(ctx.execute(&change, 1).get_f64("ok"), Ok(0.0));
    }
    change.insert("readConcern", doc! {"afterClusterTime":at});
    assert_eq!(ctx.execute(&change, 1).get_i32("nModified"), Ok(1));
    let result = ctx.execute(&doc! {"find":"c","$db":"data"}, 1);
    assert_eq!(
        result
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap(),
        &[Bson::Document(doc! {"_id":1,"v":1})]
    );
}

#[test]
fn causal_wait_precedes_the_transaction_snapshot_and_honors_deadlines() {
    let store = Store::in_memory().unwrap();
    let engine = primary(store.clone());
    let mut ctx = Context::new(engine.clone()).unwrap();
    let first = ctx.execute(&doc! {"insert":"c","documents":[{"_id":1}],"$db":"data"}, 1);
    let at = first.get_timestamp("operationTime").unwrap();
    let term = first.get_document("opTime").unwrap().get_i64("t").unwrap();
    let target = Timestamp {
        time: at.time,
        increment: at.increment + 1,
    };
    let mut read = doc! {"find":"c","filter":{"_id":2},"$db":"data","maxTimeMS":20,
    "readConcern":{"afterOpTime":{"ts":target,"t":term}}};
    assert_eq!(ctx.execute(&read, 1).get_i32("code"), Ok(50));
    read.insert("readConcern", doc! {"afterOpTime":{"ts":target,"t":term-1}});
    assert_eq!(ctx.execute(&read, 1).get_f64("ok"), Ok(1.0));
    read.insert("readConcern", doc! {"afterOpTime":{"ts":at,"t":term+1}});
    assert_eq!(ctx.execute(&read, 1).get_i32("code"), Ok(50));
    assert_eq!(store.replica.get().unwrap().last(), at);
    read.insert("maxTimeMS", 3000);
    read.insert("startTransaction", true);
    read.insert("autocommit", false);
    read.insert(
        "readConcern",
        doc! {"level":"snapshot","afterClusterTime":target},
    );
    read.insert("$clusterTime", doc! {"clusterTime":target});
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut ctx = Context::new(engine).unwrap();
        let id = crate::session::Id::new().to_client();
        tx.send(()).unwrap();
        let result = request(&mut ctx, &id, 1, read);
        assert_eq!(result.get_f64("ok"), Ok(1.0), "{result:?}");
        assert_eq!(
            result
                .get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap(),
            &[Bson::Document(doc! {"_id":2})]
        );
        let abort = request(
            &mut ctx,
            &id,
            1,
            doc! {"abortTransaction":1,"autocommit":false,"$db":"admin"},
        );
        assert_eq!(abort.get_f64("ok"), Ok(1.0));
    });
    rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(30));
    assert!(!reader.is_finished());
    let next = ctx.execute(&doc! {"insert":"c","documents":[{"_id":2}],"$db":"data"}, 1);
    assert_eq!(next.get_i32("n"), Ok(1));
    reader.join().unwrap();
}

#[test]
fn snapshot_window_releases_history_without_revoking_a_cursor() {
    let engine = primary(Store::in_memory().unwrap());
    let mut ctx = Context::new(engine.clone()).unwrap();
    let at = ctx
        .execute(
            &doc! {"insert":"c","documents":[{"_id":1},{"_id":2}],"$db":"data"},
            1,
        )
        .get_timestamp("operationTime")
        .unwrap();
    let query = doc! {"find":"c","batchSize":1,"readConcern":{"level":"snapshot","atClusterTime":at},"$db":"data"};
    let first = ctx.execute(&query, 1);
    let id = first.get_document("cursor").unwrap().get_i64("id").unwrap();
    let changed = ctx.execute(
        &doc! {"delete":"c","deletes":[{"q":{"_id":2},"limit":1}],"$db":"data"},
        1,
    );
    assert_eq!(changed.get_i32("n"), Ok(1));
    std::thread::spawn(move || {
        let mut other = Context::new(engine).unwrap();
        run(
            &mut other,
            doc! {"setParameter":1,"minSnapshotHistoryWindowInSeconds":0},
        );
    })
    .join()
    .unwrap();
    assert_eq!(ctx.execute(&query, 1).get_i32("code"), Ok(239));
    let more = ctx.execute(&doc! {"getMore":id,"collection":"c","$db":"data"}, 1);
    assert_eq!(
        more.get_document("cursor")
            .unwrap()
            .get_array("nextBatch")
            .unwrap(),
        &[Bson::Document(doc! {"_id":2})]
    );
}

#[test]
fn raft_promotion_parameters_reach_the_live_group() {
    let root = tempfile::tempdir().unwrap();
    let [bind, raft, other_bind, other_raft] =
        std::array::from_fn(|_| mako_test_ports::socket_addr());
    let peers = format!("{bind}@{raft},{other_bind}@{other_raft}");
    let parse = |client: std::net::SocketAddr, bytes: &str| {
        Startup::parse(vec![
            "mako-mongodb".into(),
            "--dbpath".into(),
            root.path()
                .join(client.port().to_string())
                .display()
                .to_string(),
            "--bind".into(),
            client.to_string(),
            "--replSet".into(),
            "rs".into(),
            "--makoRaftPeers".into(),
            peers.clone(),
            "--makoRaftBootstrap".into(),
            "72".into(),
            "--setParameter".into(),
            "makoRaftPromotionMaxEntries=0".into(),
            "--setParameter".into(),
            format!("makoRaftPromotionMaxBytes={bytes}"),
        ])
    };
    assert!(parse(bind, "-1").is_err());
    let startup = parse(bind, "4294967296").unwrap().unwrap();
    let other = parse(other_bind, "4294967296").unwrap().unwrap();
    let peer = std::thread::spawn(move || other.open_store().unwrap());
    let store = startup.open_store().unwrap();
    let peer = peer.join().unwrap();
    let group = store.group().unwrap();
    let initial = group.status().promotion;
    assert_eq!((initial.max_entries, initial.max_bytes), (0, 1 << 32));
    let engine = Engine::for_listener(store.clone(), startup, bind).unwrap();
    let mut ctx = Context::new(engine).unwrap();
    run(
        &mut ctx,
        doc! {
            "setParameter":1,"makoRaftPromotionMaxEntries":73,"makoRaftPromotionMaxBytes":0_i64
        },
    );
    let current = group.status().promotion;
    assert_eq!((current.max_entries, current.max_bytes), (73, 0));
    assert_eq!(peer.group().unwrap().status().promotion, initial);
    let values = run(
        &mut ctx,
        doc! {
            "getParameter":1,"makoRaftPromotionMaxEntries":1,"makoRaftPromotionMaxBytes":1
        },
    );
    assert_eq!(values.get_i64("makoRaftPromotionMaxEntries"), Ok(73));
    assert_eq!(values.get_i64("makoRaftPromotionMaxBytes"), Ok(0));
    let bad = ctx.execute(
        &doc! {
            "setParameter":1,"makoRaftPromotionMaxBytes":-1,"$db":"admin"
        },
        2,
    );
    assert_eq!(bad.get_f64("ok"), Ok(0.0));
    assert_eq!(group.status().promotion, current);
}

#[test]
fn startup_limits_are_shared_by_the_member_and_server_parameters() {
    let parse = |value: &str| {
        Startup::parse(
            [
                "mako-mongodb",
                "--dbpath",
                "unused",
                "--replSet",
                "rs",
                "--setParameter",
                "minSnapshotHistoryWindowInSeconds=20",
                "--setParameter",
                value,
            ]
            .map(String::from)
            .to_vec(),
        )
    };
    assert!(parse("transactionLifetimeLimitSeconds=0").is_err());
    assert!(parse("minSnapshotHistoryWindowInSeconds=-1").is_err());
    let startup = parse("transactionLifetimeLimitSeconds=5").unwrap().unwrap();
    let limits = startup.limits.clone();
    let engine = Engine::for_listener(
        Store::in_memory().unwrap(),
        startup,
        SocketAddr::from(([127, 0, 0, 1], 27018)),
    )
    .unwrap();
    let mut ctx = Context::new(engine).unwrap();
    run(&mut ctx, doc! {"replSetInitiate":1});
    let values = run(
        &mut ctx,
        doc! {"getParameter":1,"minSnapshotHistoryWindowInSeconds":1,"transactionLifetimeLimitSeconds":1},
    );
    assert_eq!(values.get_i32("minSnapshotHistoryWindowInSeconds"), Ok(20));
    assert_eq!(values.get_i32("transactionLifetimeLimitSeconds"), Ok(5));
    run(
        &mut ctx,
        doc! {"setParameter":1,"minSnapshotHistoryWindowInSeconds":0,"transactionLifetimeLimitSeconds":10},
    );
    assert_eq!(limits.window(), Duration::ZERO);
    assert_eq!(limits.lifetime(), Duration::from_secs(10));
}

#[test]
fn snapshot_cursor_outlives_history_eviction_on_both_backends() {
    let root = tempfile::tempdir().unwrap();
    for store in [
        Store::in_memory().unwrap(),
        Store::open(root.path()).unwrap(),
    ] {
        let engine = primary(store.clone());
        let mut ctx = Context::new(engine.clone()).unwrap();
        let before = ctx.execute(
            &doc! {"insert":"c","documents":[{"_id":1},{"_id":2}],"$db":"data"},
            1,
        );
        let at = before.get_timestamp("operationTime").unwrap();
        let query = doc! {"find":"c","batchSize":1,"readConcern":{"level":"snapshot","atClusterTime":at},"$db":"data"};
        let first = ctx.execute(&query, 1);
        let cursor = first.get_document("cursor").unwrap();
        let id = cursor.get_i64("id").unwrap();
        assert_ne!(id, 0);
        assert_eq!(cursor.get_timestamp("atClusterTime"), Ok(at));
        drop(ctx);
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let mut w = store.attach_worker().unwrap();
                    for i in 0..1025 {
                        store
                            .transaction(&mut w, |tx| {
                                let old = tx.get("data", "c", &2.into())?;
                                tx.find_modify_selected(
                                    "data",
                                    "c",
                                    old,
                                    Some(crate::update::Applied {
                                        log: crate::update::Log::Pipeline,
                                        document: doc! {"_id":2,"n":i},
                                        modified: true,
                                    }),
                                    false,
                                    false,
                                )?;
                                Ok(())
                            })
                            .unwrap();
                    }
                })
                .join()
                .unwrap()
        });
        let mut ctx = Context::new(engine).unwrap();
        let too_old = ctx.execute(&query, 2);
        assert_eq!(too_old.get_i32("code"), Ok(239));
        let more = ctx.execute(&doc! {"getMore":id,"collection":"c","$db":"data"}, 2);
        let cursor = more.get_document("cursor").unwrap();
        assert_eq!(cursor.get_timestamp("atClusterTime"), Ok(at));
        assert_eq!(
            cursor.get_array("nextBatch").unwrap(),
            &[Bson::Document(doc! {"_id":2})]
        );
    }
}

#[test]
fn transaction_crosses_connections_and_retries_commit_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let id = crate::session::Id::new().to_client();
    let commit = doc! {"commitTransaction":1,"$db":"admin","writeConcern":{"w":"majority"}};
    {
        let engine = primary(Store::open(root.path()).unwrap());
        let mut first = Context::new(engine.clone()).unwrap();
        let position = run(&mut first, doc! {"ping":1})
            .get_timestamp("operationTime")
            .unwrap();
        let write = transaction(
            &mut first,
            &id,
            1,
            doc! {"insert":"a","documents":[{"_id":1}],"readConcern":{"level":"snapshot"}},
            true,
        );
        assert_eq!(write.get_i32("n"), Ok(1), "{write:?}");
        assert_eq!(write.get_timestamp("operationTime"), Ok(position));
        drop(first);
        let mut second = Context::new(engine.clone()).unwrap();
        let visible = second.execute(&doc! {"find":"a","$db":"data"}, 2);
        assert!(visible
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap()
            .is_empty());
        let read = transaction(&mut second, &id, 1, doc! {"find":"a"}, false);
        assert_eq!(
            read.get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap()
                .len(),
            1
        );
        let write = transaction(
            &mut second,
            &id,
            1,
            doc! {"insert":"b","documents":[{"_id":2}],"$db":"other"},
            false,
        );
        assert_eq!(write.get_i32("n"), Ok(1));
        let committed = transaction(&mut second, &id, 1, commit.clone(), false);
        assert_eq!(committed.get_f64("ok"), Ok(1.0), "{committed:?}");
        assert!(committed.get_timestamp("operationTime").unwrap() > position);
        let uncommitted = crate::session::Id::new().to_client();
        let write = transaction(
            &mut second,
            &uncommitted,
            1,
            doc! {"insert":"b","documents":[{"_id":3}],"$db":"other"},
            true,
        );
        assert_eq!(write.get_i32("n"), Ok(1));
    }
    let store = Store::open(root.path()).unwrap();
    let engine = primary(store.clone());
    let mut ctx = Context::new(engine).unwrap();
    let time = store.cluster_time();
    let replay = transaction(&mut ctx, &id, 1, commit, false);
    assert_eq!(replay.get_f64("ok"), Ok(1.0), "{replay:?}");
    assert_eq!(store.cluster_time(), time);
    let abort = transaction(
        &mut ctx,
        &id,
        1,
        doc! {"abortTransaction":1,"$db":"admin"},
        false,
    );
    assert_eq!(abort.get_i32("code"), Ok(256));
    let retry = request(
        &mut ctx,
        &id,
        1,
        doc! {"insert":"a","documents":[{"_id":2}]},
    );
    assert_eq!(retry.get_i32("code"), Ok(217));
    drop(ctx);
    let mut w = store.attach_worker().unwrap();
    store
        .read_transaction(&mut w, |tx| {
            assert!(tx.get("data", "a", &1.into())?.is_some());
            assert!(tx.get("other", "b", &2.into())?.is_some());
            assert!(tx.get("other", "b", &3.into())?.is_none());
            assert_eq!(
                tx.scan("config", "transactions", None, 2)?[0]
                    .1
                    .get_str("state"),
                Ok("committed")
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn kill_sessions_ends_idle_transaction_and_preserves_earlier_commits() {
    let engine = primary(Store::in_memory().unwrap());
    let mut ctx = Context::new(engine).unwrap();
    let id = crate::session::Id::new().to_client();
    let first = request(
        &mut ctx,
        &id,
        1,
        doc! {"insert":"c","documents":[{"_id":1}]},
    );
    assert_eq!(first.get_i32("n"), Ok(1));
    let insert = transaction(
        &mut ctx,
        &id,
        2,
        doc! {"insert":"c","documents":[{"_id":2}]},
        true,
    );
    assert_eq!(insert.get_i32("n"), Ok(1));
    run(&mut ctx, doc! {"killSessions":[id.clone()]});
    let commit = transaction(
        &mut ctx,
        &id,
        2,
        doc! {"commitTransaction":1,"$db":"admin"},
        false,
    );
    assert_eq!(commit.get_i32("code"), Ok(251), "{commit:?}");
    assert_eq!(
        commit.get_array("errorLabels").unwrap(),
        &[Bson::String("TransientTransactionError".to_owned())]
    );
    let rows = ctx.execute(&doc! {"find":"c","$db":"data"}, 3);
    assert_eq!(
        rows.get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap(),
        &[Bson::Document(doc! {"_id":1})]
    );
}

#[cfg(target_os = "linux")]
#[test]
fn output_from_a_secondary_cannot_cross_an_election_with_the_same_leader() {
    let mut store = Store::in_memory().unwrap();
    drop(primary(store.clone()));
    let node = Arc::get_mut(&mut store).unwrap().replica.get_mut().unwrap();
    node.peers = Some(
        peers::Peers::parse(
            "127.0.0.1:27018@127.0.0.1:27118,127.0.0.1:27019@127.0.0.1:27119",
            "127.0.0.1:27018",
            None,
        )
        .unwrap(),
    );
    let first = node.log_term();
    let elect = |term: i64| {
        let mut state = node.lock().unwrap();
        state.group.leader = Some(1);
        state.role = Role::Secondary {
            until: Instant::now(),
            maintenance: 0,
        };
        Arc::get_mut(state.member.as_mut().unwrap()).unwrap().term = term as i32;
        node.log_term.store(-term, Ordering::Release);
    };
    elect(first);
    let address = "127.0.0.1:27019".parse::<SocketAddr>().unwrap();
    {
        let _term = Scope::enter(node);
        assert_eq!(node.output_primary().unwrap(), (address, first));
        elect(first + 1);
        assert_eq!(node.output_primary().unwrap_err().code, 189);
    }
    let _term = Scope::enter(node);
    assert_eq!(node.output_primary().unwrap(), (address, first + 1));
}

#[test]
fn old_term_cannot_publish_after_the_same_member_is_reelected() {
    let root = tempfile::tempdir().unwrap();
    for store in [
        Store::in_memory().unwrap(),
        Store::open(root.path()).unwrap(),
    ] {
        let engine = primary(store.clone());
        let mut ctx = Context::new(engine).unwrap();
        let id = crate::session::Id::new().to_client();
        let r = request(
            &mut ctx,
            &id,
            1,
            doc! {"insert":"c","documents":[{"_id":1}]},
        );
        assert_eq!(r.get_i32("n"), Ok(1), "{r:?}");
        let r = transaction(
            &mut ctx,
            &id,
            2,
            doc! {"insert":"c","documents":[{"_id":2}]},
            true,
        );
        assert_eq!(r.get_i32("n"), Ok(1), "{r:?}");
        let before = run(&mut ctx, doc! {"replSetGetStatus":1});
        let (ready, wait) = std::sync::mpsc::channel();
        let (resume, go) = std::sync::mpsc::channel();
        let writer = std::thread::spawn({
            let store = store.clone();
            move || {
                let mut worker = store.attach_worker().unwrap();
                let node = store.replica.get().unwrap();
                let _invocation = Scope::enter(node);
                ready.send(node.log_term()).unwrap();
                for n in [3, 4] {
                    go.recv_timeout(Duration::from_secs(10)).unwrap();
                    let failed = store
                        .transaction(&mut worker, |tx| tx.insert("data", "c", &doc! {"_id":n}));
                    ready.send(i64::from(failed.err().unwrap().code)).unwrap();
                }
            }
        });
        let term = wait.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(before.get_i64("term"), Ok(term));
        run(&mut ctx, doc! {"replSetStepDown":60,"force":true});
        resume.send(()).unwrap();
        assert_eq!(wait.recv_timeout(Duration::from_secs(10)).unwrap(), 10107);
        run(&mut ctx, doc! {"replSetFreeze":0});
        let status = run(&mut ctx, doc! {"replSetGetStatus":1});
        assert_eq!(status.get_i64("term"), Ok(term + 1));
        resume.send(()).unwrap();
        assert_eq!(wait.recv_timeout(Duration::from_secs(10)).unwrap(), 10107);
        writer.join().unwrap();
        let r = transaction(
            &mut ctx,
            &id,
            2,
            doc! {"commitTransaction":1,"$db":"admin"},
            false,
        );
        assert_eq!(r.get_i32("code"), Ok(251), "{r:?}");
        let r = request(
            &mut ctx,
            &id,
            3,
            doc! {"insert":"c","documents":[{"_id":5}]},
        );
        assert_eq!(r.get_i32("n"), Ok(1), "{r:?}");
        for (db, coll, filter) in [
            ("data", "c", doc! {}),
            ("local", "oplog.rs", doc! {"ns":"data.c","op":"i"}),
        ] {
            let r = ctx.execute(&doc! {"find":coll,"filter":filter,"$db":db}, 1);
            let batch = r
                .get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap();
            let mut ids = batch
                .iter()
                .map(|entry| {
                    let row = entry.as_document().unwrap();
                    row.get_document("o").unwrap_or(row).get_i32("_id").unwrap()
                })
                .collect::<Vec<_>>();
            ids.sort_unstable();
            assert_eq!(ids, [1, 5]);
        }
    }
}

#[test]
fn sampler_changes_commit_with_catalog_and_restore_by_uuid() {
    let dir = tempfile::tempdir().unwrap();
    for fresh in [true, false] {
        let store = Store::open(dir.path()).unwrap();
        let engine = primary(store.clone());
        let mut ctx = Context::new(engine.clone()).unwrap();
        let config =
            doc! {"configureQueryAnalyzer":"shop.events", "mode":"full", "samplesPerSecond":2.5};
        if fresh {
            let reply = ctx.execute(&doc! {"create":"events", "$db":"shop"}, 11);
            assert_eq!(reply.get_f64("ok"), Ok(1.0));
            assert!(!run(&mut ctx, config.clone()).contains_key("oldConfiguration"));
            drop(ctx);
            let mut worker = store.attach_worker().unwrap();
            let rollback = store.transaction(&mut worker, |tx| {
                tx.rename_collection(("shop", "events"), ("shop", "other"), false)?;
                Err::<(), _>(Error::bad_value("rollback the catalog change"))
            });
            assert_eq!(
                rollback.unwrap_err().message,
                b"rollback the catalog change"
            );
            drop(worker);
            ctx = Context::new(engine.clone()).unwrap();
        }
        let changed = run(&mut ctx, config.clone());
        assert_eq!(
            changed
                .get_document("oldConfiguration")
                .unwrap()
                .get_f64("samplesPerSecond"),
            Ok(2.5)
        );
        if !fresh {
            run(
                &mut ctx,
                doc! {"renameCollection":"shop.events","to":"shop.archive"},
            );
            run(
                &mut ctx,
                doc! {"renameCollection":"shop.archive","to":"shop.events"},
            );
            assert!(!run(&mut ctx, config.clone()).contains_key("oldConfiguration"));
            let disabled = run(
                &mut ctx,
                doc! {"configureQueryAnalyzer":"shop.events","mode":"off"},
            );
            assert_eq!(
                disabled
                    .get_document("newConfiguration")
                    .unwrap()
                    .get_str("mode"),
                Ok("off")
            );
            assert!(!run(&mut ctx, config).contains_key("oldConfiguration"));
        }
    }
}
