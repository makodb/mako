use super::*;
use crate::router::collection::ShardCollection;

const LOCAL: &str = "cfg/localhost:1";
const PEER: &str = "data/localhost:2";

fn setup(tx: &mut DocumentTransaction<'_>) -> Result<()> {
    tx.init_router(LOCAL)?;
    tx.activate_shard(LOCAL)?;
    tx.register_data_shard(PEER, "east")?;
    tx.assign_database("shop", Some("config"))?;
    tx.set_balancing(false)?;
    for id in [4, -3, 5] {
        tx.insert("shop", "items", &doc! {"_id":id,"value":10_i64})?;
    }
    let cmd = doc! {"shardCollection":"shop.items","key":{"_id":1}};
    tx.shard_collection(&ShardCollection::parse(&cmd, "shardCollection")?)?;
    assert!(tx.evacuation(LOCAL, PEER)?.is_none());
    Ok(())
}

fn initialize(tx: &mut DocumentTransaction<'_>) -> Result<()> {
    setup(tx)?;
    tx.drain_config_shard(LOCAL, PEER)?;
    assert!(tx.evacuation(LOCAL, PEER)?.is_none());
    tx.set_balancing(true)?;
    Ok(())
}

#[test]
fn acknowledged_copy_survives_retry_before_ownership_changes() -> Result<()> {
    let store = Store::in_memory_config()?;
    let mut worker = store.attach_worker()?;
    store.transaction(&mut worker, initialize)?;
    let plan =
        store.read_transaction(&mut worker, |tx| Ok(tx.evacuation(LOCAL, PEER)?.unwrap()))?;
    let image = Image::parse(&plan.image()?)?;
    assert!(plan.image == image);
    let raw = plan.image()?;
    let recipient = std::thread::spawn(move || {
        let copy = Image::parse(&raw)?;
        let peer = Store::in_memory()?;
        let mut worker = peer.attach_worker()?;
        peer.transaction(&mut worker, |tx| tx.receive_evacuation(&copy))?;
        peer.transaction(&mut worker, |tx| tx.receive_evacuation(&copy))?;
        peer.read_transaction(&mut worker, |tx| {
            assert_eq!(tx.catalog_entry("shop", "items")?.unwrap().uuid, copy.uuid);
            assert_eq!(tx.bounded_rows("shop", "items")?, copy.rows);
            Ok::<_, Error>(())
        })
    });
    recipient.join().unwrap()?;
    store.transaction(&mut worker, |tx| {
        assert!(tx.remote_target("shop", Some("items"))?.is_none());
        tx.publish_evacuation(LOCAL, PEER, &plan, 0)
    })?;
    store.transaction(&mut worker, |tx| {
        assert!(tx.evacuation(LOCAL, PEER)?.is_none());
        assert!(tx.lookup_collection("shop", "items")?.is_none());
        assert_eq!(
            tx.remote_target("shop", Some("items"))?,
            Some((PEER.to_owned(), true))
        );
        assert!(tx.remote_target("shop", Some("other"))?.is_none());
        assert!(tx.distributed("shop", "items")?.is_none());
        let row = tx.sharded_entry("shop", "items")?.unwrap();
        assert_eq!(round::uuid(&row)?, image.uuid.bytes());
        let chunks = tx.routing_chunks(&row)?;
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].get_str("shard"), Ok("east"));
        let history = chunks[0].get_array("history").unwrap();
        assert_eq!(history[0]["shard"].as_str(), Some("east"));
        assert_eq!(history[1]["shard"].as_str(), Some("config"));
        let mut remote = PeerCollections::new();
        remote.insert("items".into(), image.uuid.bytes());
        assert!(!tx.orphan_wait_complete(LOCAL, "shop", "items")?);
        tx.move_primary("shop", "east", PEER, &remote)?;
        let waiting = tx.drain_config_shard(LOCAL, PEER)?;
        assert_eq!(waiting.get_str("state"), Ok("pendingDataCleanup"));
        assert_eq!(waiting.get_i64("pendingRangeDeletions"), Ok(1));
        Ok(())
    })?;
    while store.reclaim_batch(&mut worker)? {}
    store.transaction(&mut worker, |tx| {
        assert!(tx.orphan_wait_complete(LOCAL, "shop", "items")?);
        assert_eq!(
            tx.drain_config_shard(LOCAL, PEER)?.get_str("state"),
            Ok("completed")
        );
        assert_eq!(
            tx.remote_target("shop", Some("items"))?,
            Some((PEER.to_owned(), true))
        );
        Ok(())
    })
}

#[test]
fn backup_lock_defers_publication_until_another_round() -> Result<()> {
    let store = Store::in_memory_config()?;
    let mut worker = store.attach_worker()?;
    store.transaction(&mut worker, initialize)?;
    let plan =
        store.read_transaction(&mut worker, |tx| Ok(tx.evacuation(LOCAL, PEER)?.unwrap()))?;
    store.backup_command(
        "fsync",
        "",
        &doc! {"fsync":1,"lock":true,"$db":"admin"},
        None,
        false,
    )?;
    let attempt = store.evacuation_write(&mut worker, |tx| {
        tx.publish_evacuation(LOCAL, PEER, &plan, 900_000)
    });
    assert_eq!(attempt.unwrap_err().code, 117);
    store.backup_command(
        "fsyncUnlock",
        "",
        &doc! {"fsyncUnlock":1,"$db":"admin"},
        None,
        false,
    )?;
    store.evacuation_write(&mut worker, |tx| {
        tx.publish_evacuation(LOCAL, PEER, &plan, 900_000)
    })
}

#[test]
fn an_oversized_namespace_does_not_block_a_smaller_one() -> Result<()> {
    let store = Store::in_memory_config()?;
    let mut worker = store.attach_worker()?;
    store.transaction(&mut worker, |tx| {
        setup(tx)?;
        for id in 10..10 + movement::COPY_ROWS as i32 {
            tx.insert("shop", "items", &doc! {"_id":id})?;
        }
        tx.insert("shop", "other", &doc! {"_id":1})?;
        let cmd = doc! {"shardCollection":"shop.other","key":{"_id":1}};
        tx.shard_collection(&ShardCollection::parse(&cmd, "shardCollection")?)?;
        tx.drain_config_shard(LOCAL, PEER)?;
        tx.set_balancing(true)?;
        assert_eq!(tx.evacuation(LOCAL, PEER)?.unwrap().image.ns, "shop.other");
        Ok(())
    })
}

#[test]
fn changed_index_blocks_publication_even_with_the_same_rows() -> Result<()> {
    let store = Store::in_memory_config()?;
    let mut worker = store.attach_worker()?;
    store.transaction(&mut worker, initialize)?;
    let original =
        store.read_transaction(&mut worker, |tx| Ok(tx.evacuation(LOCAL, PEER)?.unwrap()))?;
    let index = crate::index_spec::normalize(&doc! {"name":"values","key":{"value":1}})?;
    store.transaction(&mut worker, |tx| {
        tx.build_placement_index("shop", "items", &index)
    })?;
    let stale = store.evacuation_write(&mut worker, |tx| {
        tx.publish_evacuation(LOCAL, PEER, &original, 900_000)
    });
    assert_eq!(stale.unwrap_err().code, 117);
    store.read_transaction(&mut worker, |tx| {
        let current = tx.evacuation(LOCAL, PEER)?.unwrap();
        assert_eq!(current.image.indexes, vec![index]);
        assert_eq!(current.image.rows, original.image.rows);
        assert!(tx.remote_target("shop", Some("items"))?.is_none());
        Ok(())
    })
}

#[test]
fn populated_receiver_merges_once_without_replacing_prior_ranges() -> Result<()> {
    let store = Store::in_memory()?;
    let mut worker = store.attach_worker()?;
    let uuid = Uuid::new();
    let seed = Image::parse(&doc! {"ns":"orders.lines","uuid":uuid,"indexes":[],
    "documents":[{"_id":0, "qty":1}, {"_id":9, "qty":2}]})?;
    let mut body = doc! {"ns":"orders.lines","uuid":uuid,"indexes":[],
    "previous":[{"min":0, "max":10}], "documents":[{"_id":10, "qty":3}]};
    let copy = Image::parse(&body)?;
    let result = store.transaction(&mut worker, |tx| tx.receive_evacuation(&copy));
    assert_eq!(result.unwrap_err().code, 117);
    store.transaction(&mut worker, |tx| tx.receive_evacuation(&seed))?;
    for _ in 0..2 {
        store.transaction(&mut worker, |tx| tx.receive_evacuation(&copy))?;
    }
    body.insert("documents", vec![doc! {"_id":10,"qty":4}]);
    let altered = Image::parse(&body)?;
    let result = store.transaction(&mut worker, |tx| tx.receive_evacuation(&altered));
    assert_eq!(result.unwrap_err().code, 117);
    body.insert("documents", vec![doc! {"_id":11}]);
    let different = Image::parse(&body)?;
    let result = store.transaction(&mut worker, |tx| tx.receive_evacuation(&different));
    assert_eq!(result.unwrap_err().code, 117);
    store.read_transaction(&mut worker, |tx| {
        assert_eq!(tx.bounded_rows("orders", "lines")?.len(), 3);
        for (id, qty) in [(0, 1), (9, 2), (10, 3)] {
            assert_eq!(
                tx.get("orders", "lines", &id.into())?
                    .unwrap()
                    .get_i32("qty"),
                Ok(qty)
            );
        }
        Ok(())
    })
}

#[test]
fn prior_intervals_are_disjoint_and_exclude_the_incoming_rows() -> Result<()> {
    let mut body = doc! {"ns":"orders.lines","uuid":Uuid::new(),"indexes":[],
    "previous":[{"min":Bson::MinKey, "max":0},{"min":10, "max":Bson::MaxKey}],
    "documents":[{"_id":0}, {"_id":9}]};
    let image = Image::parse(&body)?;
    assert!(Image::parse(&image.document()?)? == image);
    for ranges in [
        vec![doc! {"min":0, "max":10}],
        vec![doc! {"min":9_i64, "max":11}],
        vec![doc! {"min":10, "max":10}],
        vec![doc! {"min":10, "max":21}, doc! {"min":20, "max":24}],
        vec![doc! {"min":10, "max":21}, doc! {"min":-10, "max":0}],
        vec![doc! {"min":0, "other":100}],
        vec![],
    ] {
        body.insert("previous", ranges);
        assert!(Image::parse(&body).is_err());
    }
    Ok(())
}

#[test]
fn indexed_copy_rejects_an_altered_ttl_on_retry() -> Result<()> {
    let store = Store::in_memory()?;
    let mut worker = store.attach_worker()?;
    let regular = crate::index_spec::normalize(&doc! {"name":"values","key":{"value":1}})?;
    let ttl = crate::index_spec::normalize(
        &doc! {"name":"expiry","key":{"reviewed":1},"expireAfterSeconds":600},
    )?;
    let mut raw = doc! {"ns":"shop.items","uuid":Uuid::new(),
    "indexes":[regular,ttl],"documents":[{"_id":1,"value":4},{"_id":2,"value":7}]};
    let image = Image::parse(&raw)?;
    for _ in 0..2 {
        store.evacuation_write(&mut worker, |tx| tx.receive_evacuation(&image))?;
    }
    let spec = raw.get_array_mut("indexes").unwrap()[1]
        .as_document_mut()
        .unwrap();
    spec.insert("expireAfterSeconds", 601);
    let changed = Image::parse(&raw)?;
    let retry = store.evacuation_write(&mut worker, |tx| tx.receive_evacuation(&changed));
    assert_eq!(retry.unwrap_err().code, 117);
    store.evacuation_write(&mut worker, |tx| tx.receive_evacuation(&image))?;
    raw.get_array_mut("indexes").unwrap()[0]
        .as_document_mut()
        .unwrap()
        .insert("unique", true);
    assert!(Image::parse(&raw).is_err());
    Ok(())
}

#[test]
fn changed_donor_cannot_publish_a_stale_image() -> Result<()> {
    let store = Store::in_memory_config()?;
    let mut worker = store.attach_worker()?;
    store.transaction(&mut worker, initialize)?;
    let plan =
        store.read_transaction(&mut worker, |tx| Ok(tx.evacuation(LOCAL, PEER)?.unwrap()))?;
    store.transaction(&mut worker, |tx| {
        tx.insert("shop", "items", &doc! {"_id":0})?;
        Ok(())
    })?;
    let result = store.transaction(&mut worker, |tx| {
        tx.publish_evacuation(LOCAL, PEER, &plan, 900_000)
    });
    assert_eq!(result.unwrap_err().code, 117);
    store.read_transaction(&mut worker, |tx| {
        assert!(tx.remote_target("shop", Some("items"))?.is_none());
        assert_eq!(tx.bounded_rows("shop", "items")?.len(), 4);
        Ok(())
    })
}

#[test]
fn receiver_rejects_a_name_collision_and_an_altered_retry() -> Result<()> {
    let store = Store::in_memory()?;
    let mut worker = store.attach_worker()?;
    let mut image = Image {
        ns: "shop.items".into(),
        uuid: Uuid::new(),
        indexes: Vec::new(),
        previous: Vec::new(),
        rows: vec![codec::encode(&doc! {"_id":1})?],
    };
    store.transaction(&mut worker, |tx| tx.receive_evacuation(&image))?;
    image.rows.clear();
    assert_eq!(
        store
            .transaction(&mut worker, |tx| tx.receive_evacuation(&image))
            .unwrap_err()
            .code,
        117
    );
    image.ns = "shop.other".into();
    assert_eq!(
        store
            .transaction(&mut worker, |tx| tx.receive_evacuation(&image))
            .unwrap_err()
            .code,
        117
    );
    image.ns = "shop.items".into();
    image.uuid = Uuid::new();
    assert_eq!(
        store
            .transaction(&mut worker, |tx| tx.receive_evacuation(&image))
            .unwrap_err()
            .code,
        117
    );
    store.read_transaction(&mut worker, |tx| {
        assert!(tx.catalog_entry("shop", "other")?.is_none());
        assert!(tx.get("shop", "items", &1.into())?.is_some());
        Ok(())
    })
}

#[test]
fn first_manual_interval_carries_indexes_and_rechecks_their_identity() -> Result<()> {
    let store = Store::in_memory_config()?;
    let mut worker = store.attach_worker()?;
    let source = movement::Source {
        db: "shop",
        coll: "items",
        owner: "east",
        peer: PEER,
    };
    let index = crate::index_spec::normalize(&doc! {"name":"values","key":{"value":1}})?;
    store.transaction(&mut worker, |tx| {
        setup(tx)?;
        tx.build_placement_index("shop", "items", &index)
    })?;
    let prepare = |tx: &mut DocumentTransaction<'_>, lower: i32, upper: i32| {
        let map = ChunkMap::load(tx, "shop.items", false)?;
        tx.prepare_interval(
            &source,
            map,
            Some(&doc! {"_id":lower}),
            Some(&doc! {"_id":upper}),
        )
    };
    let migration = store.read_transaction(&mut worker, |tx| {
        let map = ChunkMap::load(tx, "shop.items", false)?;
        assert!(matches!(tx.prepare_range(&source, map, 0), Err(e) if e.code == 115));
        let empty = prepare(tx, 0, 4)?;
        assert!(empty.copy.rows.is_empty());
        let selected = prepare(tx, 4, 5)?;
        assert_eq!(selected.copy.rows.len(), 1);
        assert_eq!(selected.copy.indexes, empty.copy.indexes);
        assert_eq!(selected.copy.indexes, [index]);
        Ok(selected)
    })?;
    let second = crate::index_spec::normalize(&doc! {"name":"extra","key":{"other":-1}})?;
    store.transaction(&mut worker, |tx| {
        tx.build_placement_index("shop", "items", &second)
    })?;
    let stale = store.transaction(&mut worker, |tx| {
        tx.publish_range(&source, &migration, None)
    });
    assert_eq!(stale.unwrap_err().code, 117);
    store.transaction(&mut worker, |tx| {
        assert_eq!(ChunkMap::load(tx, "shop.items", false)?.chunks.len(), 1);
        assert_eq!(tx.bounded_rows("shop", "items")?.len(), 3);
        let retry = prepare(tx, 4, 5)?;
        assert_eq!(retry.copy.indexes.len(), 2);
        tx.publish_range(&source, &retry, None)?;
        assert_eq!(tx.bounded_rows("shop", "items")?.len(), 2);
        Ok(())
    })
}

#[test]
fn manual_permission_is_checked_before_copy_and_at_publication() -> Result<()> {
    use crate::router::balancing::Change;

    let ns = "shop.items";
    let store = Store::in_memory_config()?;
    let mut worker = store.attach_worker()?;
    let source = movement::Source {
        db: "shop",
        coll: "items",
        owner: "east",
        peer: PEER,
    };
    store.transaction(&mut worker, setup)?;
    let prepare = |tx: &mut DocumentTransaction<'_>| {
        let map = ChunkMap::load(tx, ns, false)?;
        tx.prepare_range(&source, map, 0)
    };
    let first = store.read_transaction(&mut worker, prepare)?;
    store.transaction(&mut worker, |tx| {
        tx.collection_balancing(&Change::Migrations { ns, allow: false })?;
        Ok(())
    })?;
    assert!(matches!(store.read_transaction(&mut worker, prepare), Err(e) if e.code == 117));
    let stale = store.transaction(&mut worker, |tx| {
        tx.publish_range(&source, &first, Some(900_000))
    });
    assert_eq!(stale.unwrap_err().code, 117);
    store.transaction(&mut worker, |tx| {
        let map = ChunkMap::load(tx, ns, false)?;
        assert_eq!(map.chunks[0].get_str("shard"), Ok("config"));
        assert_eq!(tx.pending_retirements(None)?, 0);
        assert_eq!(tx.scan("shop", "items", None, 10)?.len(), 3);
        tx.collection_balancing(&Change::Migrations { ns, allow: true })?;
        tx.collection_balancing(&Change::Configure {
            ns,
            size: None,
            merge: None,
            balance: Some(false),
            defrag: None,
        })?;
        let retry = prepare(tx)?;
        tx.publish_range(&source, &retry, None)?;
        assert!(tx.orphan_wait_complete(LOCAL, source.db, source.coll)?);
        Ok(())
    })
}

#[test]
fn manual_range_cleanup_commits_with_the_move_and_keeps_prior_tasks() -> Result<()> {
    let store = Store::in_memory_config()?;
    let mut worker = store.attach_worker()?;
    let source = movement::Source {
        db: "shop",
        coll: "items",
        owner: "east",
        peer: PEER,
    };
    let uuid = store.transaction(&mut worker, |tx| {
        setup(tx)?;
        let mut map = ChunkMap::load(tx, "shop.items", false)?;
        tx.split_at(&mut map, 0, &[doc! {"_id":0}, doc! {"_id":5}])?;
        round::uuid(&map.row)
    })?;
    for (index, delay, expected) in [(1, Some(900_000), 1), (0, None, 1), (2, Some(900_000), 2)] {
        let migration = store.read_transaction(&mut worker, |tx| {
            let map = ChunkMap::load(tx, "shop.items", false)?;
            tx.prepare_range(&source, map, index)
        })?;
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.publish_range(&source, &migration, delay)?;
            assert_eq!(tx.pending_retirements(Some(uuid))?, expected);
            Err(Error::bad_value("abort after queuing deletion"))
        });
        assert_eq!(aborted.unwrap_err().code, 2);
        store.transaction(&mut worker, |tx| {
            assert_eq!(
                tx.pending_retirements(Some(uuid))?,
                expected - i64::from(delay.is_some())
            );
            tx.publish_range(&source, &migration, delay)?;
            assert_eq!(tx.pending_retirements(Some(uuid))?, expected);
            assert!(!tx.orphan_wait_complete(LOCAL, source.db, source.coll)?);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn successive_rounds_move_one_interval_and_never_reoffer_retained_rows() -> Result<()> {
    let store = Store::in_memory_config()?;
    let mut worker = store.attach_worker()?;
    let uuid = store.transaction(&mut worker, |tx| {
        setup(tx)?;
        let mut map = ChunkMap::load(tx, "shop.items", false)?;
        tx.split_at(&mut map, 0, &[doc! {"_id":0}, doc! {"_id":5}])?;
        tx.drain_config_shard(LOCAL, PEER)?;
        tx.set_balancing(true)?;
        round::uuid(&map.row)
    })?;
    let mut offers = Vec::new();
    for (i, expected) in [-3, 4, 5].into_iter().enumerate() {
        let plan =
            store.read_transaction(&mut worker, |tx| Ok(tx.evacuation(LOCAL, PEER)?.unwrap()))?;
        assert_eq!(plan.image.previous.len(), i);
        assert_eq!(plan.image.rows.len(), 1);
        assert_eq!(
            codec::decode(&plan.image.rows[0])?.get_i32("_id"),
            Ok(expected)
        );
        offers.push(plan.image()?);
        store.transaction(&mut worker, |tx| {
            tx.publish_evacuation(LOCAL, PEER, &plan, 900_000)
        })?;
        let retry = store.transaction(&mut worker, |tx| {
            tx.publish_evacuation(LOCAL, PEER, &plan, 900_000)
        });
        assert_eq!(retry.unwrap_err().code, 117);
        store.read_transaction(&mut worker, |tx| {
            assert_eq!(tx.pending_retirements(Some(uuid))?, (i + 1) as i64);
            let map = ChunkMap::load(tx, "shop.items", false)?;
            for (position, row) in map.chunks.iter().enumerate() {
                let owner = if position <= i { "east" } else { "config" };
                assert_eq!(row.get_str("shard"), Ok(owner));
            }
            if i < 2 {
                assert_eq!(tx.bounded_rows("shop", "items")?.len(), 2 - i);
                assert!(tx.get("shop", "items", &expected.into())?.is_none());
            } else {
                assert!(tx.lookup_collection("shop", "items")?.is_none());
                assert!(tx.evacuation(LOCAL, PEER)?.is_none());
            }
            Ok(())
        })?;
    }
    std::thread::spawn(move || {
        let store = Store::in_memory()?;
        let mut worker = store.attach_worker()?;
        for (i, offer) in offers.into_iter().enumerate() {
            let image = Image::parse(&offer)?;
            for _ in 0..2 {
                store.transaction(&mut worker, |tx| tx.receive_evacuation(&image))?;
            }
            store.read_transaction(&mut worker, |tx| {
                assert_eq!(
                    tx.lookup_collection("shop", "items")?.unwrap().uuid.bytes(),
                    uuid
                );
                assert_eq!(tx.bounded_rows("shop", "items")?.len(), i + 1);
                Ok::<_, Error>(())
            })?;
        }
        Ok::<_, Error>(())
    })
    .join()
    .unwrap()
}
