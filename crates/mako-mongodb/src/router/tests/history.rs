use super::*;

const NS: &str = "warehouse.orders";
const HISTORY: &str = "placementHistory";

fn test_data(router: &mut Context) {
    ok(router, doc! {"transitionFromDedicatedConfigServer":1});
    ok(router, doc! {"balancerStop":1});
    ok(router, doc! {"shardCollection":NS,"key":{"_id":1}});
    ok(
        router,
        doc! {"insert":"orders","documents":[{"_id":7}],"$db":"warehouse"},
    );
    ok(router, doc! {"split":NS,"middle":{"_id":0}});
    ok(router, doc! {"repairShardedCollectionChunksHistory":NS});
}

#[test]
fn history_repair_and_reset_roll_back_with_chunk_writes() {
    let store = Store::in_memory_config().unwrap();
    let mut router = context(store.clone(), true);
    test_data(&mut router);
    let original = first_batch(&mut router, "config", "chunks", doc! {});
    let log = first_batch(&mut router, "config", HISTORY, doc! {});
    assert_eq!(log.len(), 2);
    assert_eq!(original.len(), 2);
    ok(
        &mut router,
        doc! {"repairShardedCollectionChunksHistory":NS},
    );
    assert_eq!(
        original,
        first_batch(&mut router, "config", "chunks", doc! {})
    );
    code(&mut router, doc! {"untrackUnshardedCollection":NS}, 73);
    ok(
        &mut router,
        doc! {"recreateRangeDeletionTasks":"orders","skipEmptyRanges":false,"$db":"warehouse"},
    );
    assert!(first_batch(&mut router, "config", "rangeDeletions", doc! {}).is_empty());
    std::thread::spawn(move || {
        let mut worker = store.attach_worker().unwrap();
        let failure: Result<()> = store.transaction(&mut worker, |tx| {
            tx.repair_history("warehouse", "orders", true)?;
            tx.reset_placement_history()?;
            assert_eq!(tx.routing_rows(HISTORY, |_| true)?.len(), 4);
            for chunk in tx.routing_rows("chunks", |_| true)? {
                assert_eq!(chunk.get_timestamp("lastmod").unwrap().time, 3);
            }
            Err(Error::bad_value(
                "injected failure after history replacement",
            ))
        });
        assert_eq!(failure.unwrap_err().code, 2);
    })
    .join()
    .unwrap();
    assert_eq!(
        original,
        first_batch(&mut router, "config", "chunks", doc! {})
    );
    assert_eq!(log, first_batch(&mut router, "config", HISTORY, doc! {}));
    for name in ["rangeDeletions", HISTORY] {
        code(&mut router, doc! {"drop":name,"$db":"config"}, 20);
        router.endpoint = Endpoint::Member;
        code(&mut router, doc! {"drop":name,"$db":"config"}, 20);
        router.endpoint = Endpoint::FirstRouter;
    }
}

#[test]
fn placement_markers_and_repaired_ranges_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (log, ranges) = {
        let mut router = context(Store::open_config_server(dir.path(), "cfg").unwrap(), true);
        test_data(&mut router);
        ok(&mut router, doc! {"split":NS,"middle":{"_id":10}});
        let before = first_batch(&mut router, "config", "chunks", doc! {"historyIsAt40":true});
        assert_eq!(before.len(), 1);
        ok(
            &mut router,
            doc! {"repairShardedCollectionChunksHistory":NS},
        );
        let ranges = first_batch(&mut router, "config", "chunks", doc! {"historyIsAt40":true});
        assert_eq!(ranges.len(), 3);
        assert!(ranges.contains(&before[0]));
        ok(&mut router, doc! {"resetPlacementHistory":1});
        let log = first_batch(&mut router, "config", HISTORY, doc! {});
        assert_eq!(log.len(), 4);
        (log, ranges)
    };
    let mut router = context(Store::open_config_server(dir.path(), "cfg").unwrap(), false);
    assert_eq!(log, first_batch(&mut router, "config", HISTORY, doc! {}));
    assert_eq!(
        ranges,
        first_batch(&mut router, "config", "chunks", doc! {})
    );
    ok(&mut router, doc! {"dropDatabase":1,"$db":"warehouse"});
    assert_eq!(
        first_batch(&mut router, "config", HISTORY, doc! {"nss":NS}).len(),
        2
    );
    ok(&mut router, doc! {"resetPlacementHistory":1});
    assert_eq!(
        first_batch(&mut router, "config", HISTORY, doc! {}).len(),
        2
    );
}
