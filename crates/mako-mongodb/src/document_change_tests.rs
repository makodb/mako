//! Exercise cursor pinning and notifications without the network layer.
use super::super::*;

fn primary(store: Arc<Store>) -> Arc<Engine> {
    member(store, false)
}

fn member(store: Arc<Store>, controls: bool) -> Arc<Engine> {
    let mut args = vec!["mako-mongodb", "--dbpath", "unused", "--replSet", "rs"];
    if controls {
        args.extend(["--setParameter", "enableTestCommands=1"]);
    }
    let options = crate::startup::Startup::parse(args.into_iter().map(String::from).collect())
        .unwrap()
        .unwrap();
    let engine = Engine::for_listener(store, options, "127.0.0.1:27018".parse().unwrap()).unwrap();
    let mut ctx = Context::new(engine.clone()).unwrap();
    let r = ctx.execute(&doc! {"replSetInitiate":1,"$db":"admin"}, 1);
    assert_eq!(r.get_f64("ok"), Ok(1.0), "{r:?}");
    engine
}

fn open(ctx: &mut Context) -> i64 {
    let r=ctx.execute(&doc!{"aggregate":"c","pipeline":[{"$changeStream":{}}],"cursor":{"batchSize":0},"$db":"db"},1);
    let cursor = r.get_document("cursor").unwrap_or_else(|_| panic!("{r:?}"));
    assert!(cursor.contains_key("postBatchResumeToken"));
    cursor.get_i64("id").unwrap()
}

fn get(ctx: &mut Context, id: i64) -> Document {
    ctx.execute(
        &doc! {"getMore":id,"collection":"c","maxTimeMS":5000,"$db":"db"},
        2,
    )
}

fn pinned(engine: &Engine, id: i64) {
    let until = Instant::now() + Duration::from_secs(4);
    loop {
        if engine.cursors.lock().unwrap().pinned.contains_key(&id) {
            return;
        }
        assert!(Instant::now() < until, "getMore did not acquire a pin");
        std::thread::yield_now();
    }
}

#[test]
fn interruptions_require_a_checked_out_cursor_and_only_label_change_streams() {
    let engine = member(Store::in_memory().unwrap(), true);
    let mut ctx = Context::new(engine.clone()).unwrap();
    let stream = open(&mut ctx);
    let point = "failGetMoreAfterCursorCheckout";
    let mut arm = doc! {"configureFailPoint":point,"mode":{"times":2},
    "data":{"errorCode":6,"closeConnection":false},"$db":"admin"};
    assert_eq!(ctx.execute(&arm, 1).get_i64("count"), Ok(0));
    arm.insert("data", doc! {"errorCode":6,"closeConnection":true});
    assert_eq!(ctx.execute(&arm, 1).get_i32("code"), Ok(2));
    assert_eq!(get(&mut ctx, stream + 1).get_i32("code"), Ok(43));
    let wrong = doc! {"getMore":stream,"collection":"other","$db":"db"};
    assert_eq!(ctx.execute(&wrong, 1).get_i32("code"), Ok(13));
    let failed = get(&mut ctx, stream);
    assert_eq!(failed.get_i32("code"), Ok(6));
    assert_eq!(
        failed.get_array("errorLabels").unwrap(),
        &[Bson::from("ResumableChangeStreamError")]
    );
    assert!(!engine.cursors.lock().unwrap().pinned.contains_key(&stream));
    let insert = doc! {"insert":"c","documents":[{"_id":1}],"$db":"db"};
    assert_eq!(ctx.execute(&insert, 1).get_f64("ok"), Ok(1.0));
    let start = ctx.execute(&doc! {"find":"c","filter":{},"batchSize":0,"$db":"db"}, 1);
    let cursor = start.get_document("cursor").unwrap().get_i64("id").unwrap();
    assert_ne!(cursor, 0);
    let failed = ctx.execute(&doc! {"getMore":cursor,"collection":"c","$db":"db"}, 1);
    assert_eq!(failed.get_i32("code"), Ok(6));
    assert!(!failed.contains_key("errorLabels"));
    assert!(!engine.cursors.lock().unwrap().pinned.contains_key(&cursor));
    let off = doc! {"configureFailPoint":point,"mode":"off","$db":"admin"};
    assert_eq!(ctx.execute(&off, 1).get_i64("count"), Ok(2));
}

#[test]
fn waiting_stream_sees_committed_writes_and_releases_cancelled_pins() {
    let root = tempfile::tempdir().unwrap();
    for store in [
        Store::in_memory().unwrap(),
        Store::open(root.path()).unwrap(),
    ] {
        let engine = primary(store);
        let mut ctx = Context::new(engine.clone()).unwrap();
        let id = open(&mut ctx);
        let wait = std::thread::spawn({
            let engine = engine.clone();
            move || get(&mut Context::new(engine).unwrap(), id)
        });
        pinned(&engine, id);
        let written = ctx.execute(&doc! {"insert":"c","documents":[{"_id":3}],"$db":"db"}, 1);
        let r = wait.join().unwrap();
        let cursor = r.get_document("cursor").unwrap_or_else(|_| panic!("{r:?}"));
        let batch = cursor.get_array("nextBatch").unwrap();
        assert_eq!(batch.len(), 1);
        let event = batch[0].as_document().unwrap();
        assert_eq!(event.get_document("fullDocument"), Ok(&doc! {"_id":3}));
        assert_eq!(event.get("clusterTime"), written.get("operationTime"));
        assert_eq!(event.get("_id"), cursor.get("postBatchResumeToken"));
        let wait = std::thread::spawn({
            let engine = engine.clone();
            move || get(&mut Context::new(engine).unwrap(), id)
        });
        pinned(&engine, id);
        let r = ctx.execute(&doc! {"killCursors":"c","cursors":[id],"$db":"db"}, 1);
        assert_eq!(
            r.get_array("cursorsKilled").unwrap(),
            &vec![Bson::Int64(id)]
        );
        let interrupted = wait.join().unwrap();
        assert_eq!(interrupted.get_i32("code"), Ok(237), "{interrupted:?}");
        assert_eq!(get(&mut ctx, id).get_i32("code"), Ok(43));
        assert!(engine.cursors.lock().unwrap().pinned.is_empty());
    }
}

#[test]
fn filtered_stream_survives_many_log_pages_and_preserves_resume_position() {
    let engine = primary(Store::in_memory().unwrap());
    let mut ctx = Context::new(engine.clone()).unwrap();
    let id = open(&mut ctx);
    let docs = (0..280)
        .map(|i| Bson::Document(doc! {"_id":i}))
        .collect::<Vec<_>>();
    let written = ctx.execute(&doc! {"insert":"other","documents":docs,"$db":"db"}, 1);
    assert_eq!(written.get_i32("n"), Ok(280), "{written:?}");
    let written = ctx.execute(
        &doc! {"insert":"c","documents":[{"_id":1},{"_id":2}],"$db":"db"},
        1,
    );
    assert_eq!(written.get_i32("n"), Ok(2));
    let r = get(&mut ctx, id);
    let batch = r
        .get_document("cursor")
        .unwrap()
        .get_array("nextBatch")
        .unwrap();
    assert_eq!(batch.len(), 2);
    let token = batch[0].as_document().unwrap().get_document("_id").unwrap();
    let r=ctx.execute(&doc!{"aggregate":"c","pipeline":[{"$changeStream":{"resumeAfter":token}}],"cursor":{},"$db":"db"},1);
    let resumed = r
        .get_document("cursor")
        .unwrap()
        .get_array("firstBatch")
        .unwrap();
    assert_eq!(resumed, &batch[1..]);
}

#[test]
fn expanded_catalog_events_follow_commits_without_exposing_system_views() {
    let engine = primary(Store::in_memory().unwrap());
    let mut ctx = Context::new(engine).unwrap();
    let create = ctx.execute(&doc! {"create":"rows","$db":"db"}, 1);
    assert_eq!(create.get_f64("ok"), Ok(1.0), "{create:?}");
    let mut watches = Vec::new();
    for expanded in [false, true] {
        let r = ctx.execute(
            &doc! {"aggregate":1, "pipeline":[{"$changeStream":{
            "showExpandedEvents":expanded}}], "cursor":{"batchSize":0}, "$db":"db"},
            1,
        );
        let cursor = r.get_document("cursor").unwrap_or_else(|_| panic!("{r:?}"));
        let ns = cursor.get_str("ns").unwrap().strip_prefix("db.").unwrap();
        watches.push((cursor.get_i64("id").unwrap(), ns.to_owned()));
    }
    let view = doc! {"create":"v","viewOn":"rows","pipeline":[],"$db":"db"};
    for command in [
        view.clone(),
        view,
        doc! {"collMod":"rows","$db":"db"},
        doc! {"insert":"rows","documents":[{"_id":1}],"$db":"db"},
    ] {
        let reply = ctx.execute(&command, 1);
        assert_eq!(reply.get_f64("ok"), Ok(1.0), "{reply:?}");
    }
    for (i, (id, coll)) in watches.into_iter().enumerate() {
        let r = ctx.execute(
            &doc! {"getMore":id,"collection":coll,"maxTimeMS":1000,"$db":"db"},
            1,
        );
        let batch = r
            .get_document("cursor")
            .unwrap_or_else(|_| panic!("{r:?}"))
            .get_array("nextBatch")
            .unwrap();
        let events: Vec<_> = batch.iter().map(|v| v.as_document().unwrap()).collect();
        assert_eq!(events.len(), if i == 0 { 1 } else { 3 }, "{batch:?}");
        let inserted = events.last().unwrap();
        assert_eq!(inserted.get_str("operationType"), Ok("insert"));
        if i == 0 {
            continue;
        }
        let created = events[0];
        assert_eq!(created.get_str("operationType"), Ok("create"));
        assert_eq!(created.get_str("nsType"), Ok("view"));
        assert_eq!(
            created.get_document("ns").unwrap(),
            &doc! {"db":"db","coll":"v"}
        );
        assert_eq!(
            created.get_document("operationDescription").unwrap(),
            &doc! {"viewOn":"rows","pipeline":[]}
        );
        assert!(!created.contains_key("collectionUUID") && !created.contains_key("documentKey"));
        let modified = events[1];
        assert_eq!(modified.get_str("operationType"), Ok("modify"));
        assert!(modified
            .get_document("operationDescription")
            .unwrap()
            .is_empty());
        assert_eq!(
            modified.get("collectionUUID"),
            Some(&inserted["collectionUUID"])
        );
        let token = created.get_document("_id").unwrap();
        let resumed = ctx.execute(
            &doc! {"aggregate":1,"pipeline":[{"$changeStream":{
            "showExpandedEvents":true,"resumeAfter":token}}],"cursor":{},"$db":"db"},
            1,
        );
        assert_eq!(
            resumed
                .get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap(),
            &batch[1..]
        );
    }
}

#[test]
fn change_stream_images_expire_in_bounded_batches_without_removing_the_oplog() {
    let root = tempfile::tempdir().unwrap();
    for store in [
        Store::in_memory().unwrap(),
        Store::open(root.path()).unwrap(),
    ] {
        let engine = primary(store.clone());
        let mut ctx = Context::new(engine).unwrap();
        let created = ctx.execute(
            &doc! {"create":"rows","changeStreamPreAndPostImages":{"enabled":true},"$db":"db"},
            1,
        );
        assert_eq!(created.get_f64("ok"), Ok(1.0), "{created:?}");
        let docs = (0..35)
            .map(|i| Bson::Document(doc! {"_id":i,"v":0}))
            .collect::<Vec<_>>();
        let written = ctx.execute(&doc! {"insert":"rows","documents":docs,"$db":"db"}, 1);
        assert_eq!(written.get_i32("n"), Ok(35), "{written:?}");
        let update=ctx.execute(&doc!{"update":"rows","updates":[{"q":{},"u":{"$inc":{"v":1}},"multi":true}],"$db":"db"},1);
        assert_eq!(update.get_i32("nModified"), Ok(35), "{update:?}");
        let set=ctx.execute(&doc!{"setClusterParameter":{"changeStreamOptions":{"preAndPostImages":{"expireAfterSeconds":5}}},"$db":"admin"},1);
        assert_eq!(set.get_f64("ok"), Ok(1.0), "{set:?}");
        let rows = |ctx: &mut Context, db: &str, name: &str| {
            let result = ctx.execute(&doc! {"find":name,"$db":db}, 1);
            result
                .get_document("cursor")
                .unwrap_or_else(|_| panic!("{result:?}"))
                .get_array("firstBatch")
                .unwrap()
                .clone()
        };
        let images = rows(&mut ctx, "config", "system.preimages");
        assert_eq!(images.len(), 35);
        let log = rows(&mut ctx, "local", "oplog.rs");
        let ms = images
            .iter()
            .map(|v| {
                v.as_document()
                    .unwrap()
                    .get_datetime("operationTime")
                    .unwrap()
                    .timestamp_millis()
            })
            .max()
            .unwrap();
        let mut run = |now| {
            let mut pass = crate::storage::ttl::Pass::new();
            for _ in 0..100 {
                if !store
                    .ttl_batch(&mut ctx.worker, &mut pass, bson::DateTime::from_millis(now))
                    .unwrap()
                {
                    return rows(&mut ctx, "config", "system.preimages");
                }
            }
            panic!("TTL pass never ended")
        };
        assert_eq!(run(ms), images);
        assert!(run(ms + 5000).is_empty());
        assert_eq!(rows(&mut ctx, "local", "oplog.rs"), log);
    }
}

/// Exercise the production eviction path using a test-only byte limit. The
/// public resize command enforces a 990 MiB minimum even on tiny test stores.
#[test]
fn rollover_preserves_the_retention_floor_and_rejects_lost_history() {
    let root = tempfile::tempdir().unwrap();
    for store in [
        Store::in_memory().unwrap(),
        Store::open(root.path()).unwrap(),
    ] {
        let engine = primary(store.clone());
        let mut ctx = Context::new(engine).unwrap();
        let status = |ctx: &mut Context| {
            let r = ctx.execute(
                &doc! {"serverStatus":1,"none":1,"oplog":1,"oplogTruncation":1,"$db":"admin"},
                1,
            );
            assert_eq!(r.get_f64("ok"), Ok(1.0), "{r:?}");
            r
        };
        let bounds = |r: &Document| {
            let log = r.get_document("oplog").unwrap();
            (
                log.get_timestamp("earliestOptime").unwrap(),
                log.get_timestamp("latestOptime").unwrap(),
            )
        };
        let initial = status(&mut ctx);
        let (start, end) = bounds(&initial);
        assert_eq!(start, end);
        let cold = doc! {"aggregate":"c","pipeline":[{"$changeStream":{"startAtOperationTime":start}}],"cursor":{},"$db":"db"};
        let waited = open(&mut ctx);
        store
            .transaction(&mut ctx.worker, |tx| tx.resize_oplog(Some(1), Some(2.5)))
            .unwrap();
        let written = ctx.execute(&doc! {"insert":"c","documents":[{"_id":1}],"$db":"db"}, 1);
        assert_eq!(written.get_i32("n"), Ok(1), "{written:?}");
        let retained = status(&mut ctx);
        let (first, last) = bounds(&retained);
        assert_eq!(first, start);
        assert!(last > start);
        assert_eq!(
            retained
                .get_document("oplogTruncation")
                .unwrap()
                .get_i64("truncateCount"),
            Ok(0)
        );
        let aborted: Result<()> = store.transaction(&mut ctx.worker, |tx| {
            tx.resize_oplog(Some(1024 * 1024), Some(0.0))?;
            Err(Error::bad_value("rollback resize"))
        });
        assert!(aborted.is_err());
        assert_eq!(
            status(&mut ctx)
                .get_document("oplogTruncation")
                .unwrap()
                .get_f64("oplogMinRetentionHours"),
            Ok(2.5)
        );
        let reset = ctx.execute(
            &doc! {"replSetResizeOplog":1,"minRetentionHours":0,"$db":"admin"},
            1,
        );
        assert_eq!(reset.get_f64("ok"), Ok(1.0), "{reset:?}");
        let note = ctx.execute(
            &doc! {"appendOplogNote":1,"data":{"msg":"initiating set"},"$db":"admin"},
            1,
        );
        assert_eq!(note.get_f64("ok"), Ok(1.0), "{note:?}");
        let after = status(&mut ctx);
        let (first, newest) = bounds(&after);
        assert!(first > last);
        assert_eq!(first, newest);
        assert_eq!(
            after
                .get_document("oplogTruncation")
                .unwrap()
                .get_i64("truncateCount"),
            Ok(1)
        );
        for err in [ctx.execute(&cold, 1), get(&mut ctx, waited)] {
            assert_eq!(err.get_i32("code"), Ok(286), "{err:?}");
            assert_eq!(err.get_str("codeName"), Ok("ChangeStreamHistoryLost"));
            assert_eq!(
                err.get_array("errorLabels").unwrap(),
                &[Bson::from("NonResumableChangeStreamError")]
            );
        }
        let current=ctx.execute(&doc!{"aggregate":"c","pipeline":[{"$changeStream":{"startAtOperationTime":first}}],"cursor":{},"$db":"db"},1);
        assert_eq!(current.get_f64("ok"), Ok(1.0), "{current:?}");
    }
}

#[test]
fn rollover_drops_only_the_images_owned_by_evicted_records() {
    let root = tempfile::tempdir().unwrap();
    for store in [
        Store::in_memory().unwrap(),
        Store::open(root.path()).unwrap(),
    ] {
        let mut ctx = Context::new(primary(store.clone())).unwrap();
        for q in [
            doc! {"create":"c","changeStreamPreAndPostImages":{"enabled":true},"$db":"db"},
            doc! {"insert":"c","documents":[{"_id":1,"n":0}],"$db":"db"},
        ] {
            let r = ctx.execute(&q, 1);
            assert_eq!(r.get_f64("ok"), Ok(1.0), "{r:?}");
        }
        store
            .transaction(&mut ctx.worker, |tx| tx.resize_oplog(Some(1), None))
            .unwrap();
        for n in 0..3 {
            let r = ctx.execute(
                &doc! {"update":"c","updates":[{"q":{"_id":1},"u":{"$inc":{"n":1}}}],"$db":"db"},
                1,
            );
            assert_eq!(r.get_i32("nModified"), Ok(1), "{r:?}");
            let images = ctx.execute(&doc! {"find":"system.preimages","$db":"config"}, 1);
            let batch = images
                .get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap();
            assert_eq!(batch.len(), 1, "{images:?}");
            let image = batch[0].as_document().unwrap();
            assert_eq!(image.get_document("preImage"), Ok(&doc! {"_id":1,"n":n}));
            assert_eq!(
                image.get_document("_id").unwrap().get("ts"),
                r.get("operationTime")
            );
        }
    }
}
