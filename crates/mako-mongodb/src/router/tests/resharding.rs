use super::*;

const NS: &str = "shop.events";

fn prepare(store: &Arc<Store>) -> Context {
    let mut router = context(store.clone(), true);
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    ok(&mut router, doc! {"shardCollection":NS,"key":{"x":1}});
    let rows: Vec<_> = (0..12).map(|i| doc! {"_id":i,"x":i,"y":i}).collect();
    ok(
        &mut router,
        doc! {"insert":"events","documents":rows,"$db":"shop"},
    );
    router
}

fn placement(ctx: &mut Context) -> Document {
    first_batch(ctx, "config", "collections", doc! {"_id":NS})[0]
        .as_document()
        .unwrap()
        .clone()
}

fn begin(store: &Arc<Store>, options: Document) -> Document {
    let store = store.clone();
    std::thread::spawn(move || {
        let mut worker = store.attach_worker().unwrap();
        let request = reshard::Reshard::parse(&options).unwrap();
        let outcome = store
            .transaction(&mut worker, |tx| {
                tx.begin_reshard("shop", "events", &request, 0)
            })
            .unwrap();
        match outcome {
            replacement::Admission::Pending(record) => record,
            replacement::Admission::Done(doc) => panic!("expected a pending job: {doc:?}"),
        }
    })
    .join()
    .unwrap()
}

fn indexes(router: &mut Context) -> Vec<String> {
    ok(router, doc! {"listIndexes":"events","$db":"shop"})["cursor"]["firstBatch"]
        .as_array()
        .unwrap()
        .iter()
        .map(|spec| spec["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn reversed_distribution_leaves_no_coordinator_and_a_followup_can_proceed() {
    let store = Store::in_memory_config().unwrap();
    let mut router = prepare(&store);
    let original = placement(&mut router);
    let a = doc! {"shard":"config","min":{"y":Bson::MinKey},"max":{"y":5}};
    let b = doc! {"shard":"config","min":{"y":5},"max":{"y":Bson::MaxKey}};
    let mut cmd = doc! {"reshardCollection":NS,"key":{"y":1},"shardDistribution":[&b,&a]};
    code(&mut router, cmd.clone(), 9);
    assert_eq!(placement(&mut router), original);
    assert!(first_batch(&mut router, "config", "reshardingOperations", doc! {}).is_empty());
    cmd.insert("shardDistribution", vec![a, b]);
    let job = begin(&store, cmd);
    let store2 = store.clone();
    std::thread::spawn(move || {
        let mut worker = store2.attach_worker().unwrap();
        store2
            .transaction(&mut worker, |tx| tx.finish_replacement(&job))
            .unwrap();
    })
    .join()
    .unwrap();
    let current = placement(&mut router);
    assert_ne!(current["uuid"], original["uuid"]);
    assert_eq!(current.get_document("key").unwrap(), &doc! {"y":1});
    assert_eq!(indexes(&mut router), ["_id_", "x_1", "y_1"]);
    let hinted = ok(
        &mut router,
        doc! {"find":"events","hint":"y_1","filter":{"y":{"$gte":6}},"$db":"shop"},
    );
    assert_eq!(hinted["cursor"]["firstBatch"].as_array().unwrap().len(), 6);
}

#[test]
fn restart_preserves_sampled_bounds_and_rebuilds_the_index_over_late_writes() {
    let dir = tempfile::tempdir().unwrap();
    let request = doc! {"reshardCollection":NS,"key":{"y":1},"numInitialChunks":3};
    let job = {
        let store = Store::open_config_server(dir.path(), "cfg").unwrap();
        let mut router = prepare(&store);
        let old = placement(&mut router);
        let job = begin(&store, request.clone());
        assert_eq!(job, begin(&store, request));
        let points = job.get_array("splitPoints").unwrap();
        assert_eq!(points[1]["y"], Bson::Int32(9));
        assert_eq!(points[2]["y"], Bson::Int32(11));
        ok(
            &mut router,
            doc! {"insert":"events","documents":[{"_id":99,"x":99,"y":99}],"$db":"shop"},
        );
        let copy = job.clone();
        std::thread::spawn(move || {
            let mut worker = store.attach_worker().unwrap();
            let failed: Result<()> = store.transaction(&mut worker, |tx| {
                tx.finish_replacement(&copy)?;
                Err(Error::bad_value("roll back the built shard key index"))
            });
            assert_eq!(failed.unwrap_err().code, 2);
        })
        .join()
        .unwrap();
        assert_eq!(placement(&mut router)["uuid"], old["uuid"]);
        assert_eq!(indexes(&mut router), ["_id_", "x_1"]);
        assert_eq!(
            first_batch(&mut router, "config", "reshardingOperations", doc! {}).len(),
            1
        );
        job
    };
    let store = Store::open_config_server(dir.path(), "cfg").unwrap();
    let mut router = context(store.clone(), false);
    tick_replacement(&store);
    tick_replacement(&store);
    assert_eq!(placement(&mut router)["uuid"], job["_id"]);
    assert!(first_batch(&mut router, "config", "reshardingOperations", doc! {}).is_empty());
    let chunks = first_batch(&mut router, "config", "chunks", doc! {"uuid":&job["_id"]});
    assert_eq!(chunks.len(), 3);
    for pair in job.get_array("splitPoints").unwrap().windows(2) {
        assert!(chunks
            .iter()
            .any(|c| c["min"] == pair[0] && c["max"] == pair[1]));
    }
    let result = ok(
        &mut router,
        doc! {"find":"events","filter":{"y":99},"hint":"y_1","$db":"shop"},
    );
    assert_eq!(
        result["cursor"]["firstBatch"].as_array().unwrap()[0]["_id"],
        Bson::Int32(99)
    );
    assert_eq!(
        first_batch(&mut router, "shop", "events", doc! {}).len(),
        13
    );
}
