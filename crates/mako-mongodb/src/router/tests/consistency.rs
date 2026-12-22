use super::*;

fn setup() -> (Arc<Store>, Context) {
    let store = Store::in_memory_config().unwrap();
    let mut client = context(store.clone(), true);
    ok(&mut client, doc! {"transitionFromDedicatedConfigServer":1});
    ok(&mut client, doc! {"shardCollection":"shop.a","key":{"x":1}});
    ok(&mut client, doc! {"shardCollection":"shop.b","key":{"x":1}});
    ok(&mut client, doc! {"split":"shop.a","middle":{"x":3}});
    (store, client)
}

fn edit(
    store: &Arc<Store>,
    change: impl FnOnce(&mut crate::storage::DocumentTransaction<'_>) -> Result<()> + Send + 'static,
) {
    let store = store.clone();
    std::thread::spawn(move || {
        let mut worker = store.attach_worker().unwrap();
        store.transaction(&mut worker, change).unwrap();
    })
    .join()
    .unwrap();
}

fn batch(ctx: &mut Context, db: &str, cmd: Bson) -> Vec<Bson> {
    ok(ctx, doc! {"checkMetadataConsistency":cmd,"$db":db})["cursor"]["firstBatch"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn snapshot_pages_keep_the_original_findings_and_owner_namespace() {
    let (store, mut router) = setup();
    assert!(batch(&mut router, "admin", 1.into()).is_empty());
    edit(&store, |tx| {
        let row = tx.routing_entry("shop", "a")?.unwrap();
        let mut chunks = tx.routing_chunks(&row)?;
        chunks[0].insert("min", doc! {"x":-10});
        chunks[0].insert("max", doc! {"x":2});
        chunks[1].insert("max", doc! {"x":12});
        for chunk in chunks {
            tx.update_routing_row("chunks", &chunk)?;
        }
        Ok(())
    });
    let cursor = ok(
        &mut router,
        doc! {"checkMetadataConsistency":"a","cursor":{"batchSize":0},"$db":"shop"},
    );
    assert_eq!(cursor["cursor"]["ns"], Bson::String("shop.a".into()));
    assert!(cursor["cursor"]["firstBatch"]
        .as_array()
        .unwrap()
        .is_empty());
    let mut id = cursor["cursor"]["id"].as_i64().unwrap();
    assert_ne!(id, 0);
    assert!(batch(&mut router, "shop", "b".into()).is_empty());
    assert_eq!(batch(&mut router, "shop", 1.into()).len(), 3);
    edit(&store, |tx| {
        let row = tx.routing_entry("shop", "a")?.unwrap();
        let mut chunks = tx.routing_chunks(&row)?;
        chunks[0].insert("max", doc! {"x":5});
        tx.update_routing_row("chunks", &chunks[0])
    });
    let mut found = Vec::new();
    while id != 0 {
        let next = ok(
            &mut router,
            doc! {"getMore":id,"collection":"a","batchSize":1,"$db":"shop"},
        );
        let results = next["cursor"]["nextBatch"].as_array().unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0]["details"]["namespace"],
            Bson::String("shop.a".into())
        );
        found.push(results[0]["type"].as_str().unwrap().to_string());
        id = next["cursor"]["id"].as_i64().unwrap();
    }
    assert_eq!(
        found,
        [
            "RoutingTableRangeGap",
            "RoutingTableMissingMinKey",
            "RoutingTableMissingMaxKey"
        ]
    );
    assert_eq!(
        batch(&mut router, "admin", 1.into())[0]["type"],
        Bson::String("RoutingTableRangeOverlap".into())
    );
}

#[test]
fn compare_physical_identity_required_index_and_tracked_collection_layout() {
    let (store, mut router) = setup();
    edit(&store, |tx| {
        let mut row = tx.routing_entry("shop", "a")?.unwrap();
        let id = bson::Uuid::new();
        for mut chunk in tx.routing_chunks(&row)? {
            chunk.insert("uuid", id);
            tx.update_routing_row("chunks", &chunk)?;
        }
        row.insert("uuid", id);
        row.insert("unsplittable", true);
        row.insert("key", doc! {"y":1});
        tx.update_routing_row("collections", &row)?;
        let mut b = tx.routing_entry("shop", "b")?.unwrap();
        b.insert("uuid", bson::Uuid::new());
        tx.update_routing_row("collections", &b)
    });
    let a = batch(&mut router, "shop", "a".into());
    let kinds: Vec<_> = a.iter().map(|r| r["type"].as_str().unwrap()).collect();
    for expected in [
        "TrackedUnshardedCollectionHasInvalidKey",
        "TrackedUnshardedCollectionHasMultipleChunks",
        "CorruptedChunkShardKey",
        "CollectionUUIDMismatch",
        "MissingShardKeyIndex",
    ] {
        assert!(kinds.contains(&expected), "{kinds:?}");
    }
    let b = batch(&mut router, "shop", "b".into());
    assert_eq!(b.len(), 1);
    assert_eq!(b[0]["type"].as_str(), Some("MissingRoutingTable"));
    assert_eq!(b[0]["details"]["namespace"].as_str(), Some("shop.b"));
    assert!(matches!(
        &b[0]["details"]["collectionUUID"],
        Bson::Binary(_)
    ));

    // A tracked collection with multiple chunks cannot be routed as a
    // single-owner collection. The diagnostic cursor still belongs here.
    let open = doc! {"checkMetadataConsistency":"a","cursor":{"batchSize":0},"$db":"shop"};
    let cursor_id = |r: &Document| r["cursor"]["id"].as_i64().unwrap();
    let id = cursor_id(&ok(&mut router, open.clone()));
    assert_ne!(id, 0);
    let next = ok(
        &mut router,
        doc! {"getMore":id,"collection":"a","$db":"shop"},
    );
    assert_eq!(next["cursor"]["nextBatch"].as_array().unwrap(), &a);
    let id = cursor_id(&ok(&mut router, open));
    let killed = ok(
        &mut router,
        doc! {"killCursors":"a","cursors":[id],"$db":"shop"},
    );
    assert_eq!(
        killed["cursorsKilled"].as_array().unwrap(),
        &[Bson::Int64(id)]
    );
}

#[test]
fn nested_chunks_report_both_overlaps_without_inventing_a_gap() {
    let (store, mut router) = setup();
    ok(&mut router, doc! {"split":"shop.a","middle":{"x":5}});
    edit(&store, |tx| {
        let row = tx.routing_entry("shop", "a")?.unwrap();
        let mut chunks = tx.routing_chunks(&row)?;
        chunks[0].insert("max", doc! {"x":Bson::MaxKey});
        chunks[1].insert("max", doc! {"x":4});
        chunks[2].insert("max", doc! {"x":6});
        for chunk in &chunks {
            tx.update_routing_row("chunks", chunk)?;
        }
        Ok(())
    });
    let issues = batch(&mut router, "shop", "a".into());
    assert_eq!(issues.len(), 2, "{issues:?}");
    for (issue, lower) in issues.iter().zip([3, 5]) {
        assert_eq!(issue["type"].as_str(), Some("RoutingTableRangeOverlap"));
        assert_eq!(issue["details"]["chunkA"]["max"]["x"], Bson::MaxKey);
        assert_eq!(issue["details"]["chunkB"]["min"]["x"], Bson::Int32(lower));
    }
}

#[test]
fn malformed_zones_and_missing_local_data_are_reported_without_mutating_the_catalog() {
    let (store, mut router) = setup();
    edit(&store, |tx| {
        let row = tx.routing_entry("shop", "a")?.unwrap();
        let mut chunk = tx.routing_chunks(&row)?.remove(0);
        let mut fake = row;
        fake.insert("_id", "shop.gone");
        let id = bson::Uuid::new();
        fake.insert("uuid", id);
        chunk.insert("uuid", id);
        chunk.insert("_id", bson::oid::ObjectId::new());
        chunk.insert("max", doc! {"x":Bson::MaxKey});
        tx.internal_write(|tx| {
            tx.insert("config", "collections", &fake)?;
            tx.insert("config", "chunks", &chunk)?;
            for (i, (min, max)) in [
                (doc! {"x":1}, doc! {"x":5}),
                (doc! {"x":3}, doc! {"x":8}),
                (doc! {"y":9}, doc! {"y":10}),
            ]
            .into_iter()
            .enumerate()
            {
                tx.insert(
                    "config",
                    "tags",
                    &doc! {"_id":i as i32,"ns":"shop.a","tag":"test","min":min,"max":max},
                )?;
            }
            Ok(())
        })
    });
    let before = first_batch(&mut router, "config", "tags", doc! {});
    let notes = batch(&mut router, "shop", 1.into());
    for expected in [
        "ZonesRangeOverlap",
        "CorruptedZoneShardKey",
        "MissingLocalCollection",
    ] {
        assert!(
            notes
                .iter()
                .any(|note| note["type"].as_str() == Some(expected)),
            "{notes:?}"
        );
    }
    assert_eq!(first_batch(&mut router, "config", "tags", doc! {}), before);
}

#[test]
fn a_missing_database_hides_sharded_collections_from_regular_lookups() {
    let (store, mut router) = setup();
    edit(&store, |tx| {
        tx.internal_write(|tx| {
            assert!(tx.delete("config", "databases", &"shop".into())?);
            Ok(())
        })
    });
    let found = batch(&mut router, "admin", 1.into());
    assert_eq!(found.len(), 2, "{found:?}");
    for entry in found {
        assert_eq!(entry["type"].as_str(), Some("HiddenShardedCollection"));
        let details = &entry["details"];
        assert_eq!(details["namespace"], details["collection"]["_id"]);
        assert!(matches!(details["collection"]["uuid"], Bson::Binary(_)));
        assert_eq!(details["collection"]["key"], Bson::Document(doc! {"x":1}));
    }
}

#[test]
fn untracked_local_collections_only_belong_on_the_primary() {
    let (store, mut router) = setup();
    edit(&store, |tx| {
        tx.insert("shop", "stray", &doc! {"_id":1})?;
        let mut db = tx.get("config", "databases", &"shop".into())?.unwrap();
        db.insert("primary", "data");
        tx.update_routing_row("databases", &db)
    });
    assert!(batch(&mut router, "shop", "a".into()).is_empty());
    let found = batch(&mut router, "shop", "stray".into());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["type"].as_str(), Some("MisplacedCollection"));
    assert_eq!(
        found[0]["details"]["namespace"].as_str(),
        Some("shop.stray")
    );
    assert_eq!(found[0]["details"]["shard"].as_str(), Some("config"));
    assert!(matches!(found[0]["details"]["localUUID"], Bson::Binary(_)));
    assert_eq!(batch(&mut router, "admin", 1.into()), found);
}

#[test]
fn only_a_requested_cross_shard_audit_requires_an_approved_peer() {
    let (store, mut router) = setup();
    edit(&store, |tx| {
        let row = tx.routing_entry("shop", "a")?.unwrap();
        let mut chunks = tx.routing_chunks(&row)?;
        chunks[1].insert("shard", "data");
        tx.update_routing_row("chunks", &chunks[1])?;
        tx.internal_write(|tx| {
            tx.insert(
                "config",
                "shards",
                &doc! {"_id":"data","host":"other/localhost:27019","state":1},
            )?;
            Ok(())
        })
    });
    assert!(batch(&mut router, "shop", "a".into()).is_empty());
    ok(
        &mut router,
        doc! {"checkMetadataConsistency":"b","$db":"shop","checkIndexes":true},
    );
    code(
        &mut router,
        doc! {"checkMetadataConsistency":"a","$db":"shop","checkIndexes":true},
        96,
    );
}
