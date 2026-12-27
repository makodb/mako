//! Regression checks for the bounded owners.member and owners.admit profile.
use super::*;
use crate::wire;
use std::net::TcpListener;

fn parse(tail: &str) -> std::result::Result<Option<Startup>, String> {
    Startup::parse(
        format!("server --dbpath test {tail}")
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
    )
}

#[test]
fn shard_peers_must_be_distinct_loopback_members_with_complementary_roles() {
    let router = "--replSet cfg --makoRouter 127.0.0.1:0 --makoShard";
    assert!(parse(&format!("{router} a/localhost:12345")).is_ok());
    assert!(parse("--replSet a --shardsvr --makoConfig cfg/127.0.0.1:27017").is_ok());
    for value in [
        "cfg/localhost:12345",
        "a/localhost:0",
        "a/localhost:001",
        "a/localhost:65536",
        "a/server.invalid:12345",
        "a/0.0.0.0:12345",
        "a/localhost:12345,localhost:23456",
        "a/localhost:12345 --bind 0.0.0.0:31000",
        "a/localhost:12345 --bind 127.0.0.1:12345",
        "a/localhost:12345 --auth",
        "a/localhost:12345 --shardsvr",
        "a/localhost:12345 --makoConfig other/localhost:32456",
    ] {
        assert!(parse(&format!("{router} {value}")).is_err(), "{value}");
    }
    for args in [
        "--shardsvr",
        "--replSet a --makoShard b/localhost:3210",
        "--replSet a --makoConfig cfg/localhost:3456",
        "--replSet a --shardsvr --makoShard b/localhost:3210",
    ] {
        assert!(parse(args).is_err(), "{args}");
    }
}

fn paired_router(peer: &str) -> Context {
    paired_context(peer, Store::in_memory_config().unwrap())
}

fn paired_context(peer: &str, store: Arc<Store>) -> Context {
    let config = parse(&format!(
        "--replSet cfg --makoRouter 127.0.0.1:0 --makoShard {peer}"
    ))
    .unwrap()
    .unwrap();
    let engine = Engine::for_listener(store, config, "127.0.0.1:27017".parse().unwrap()).unwrap();
    let mut router = Context::new(engine).unwrap();
    ok(
        &mut router,
        doc! {"replSetInitiate":{"_id":"cfg","configsvr":true,
        "members":[{"_id":0,"host":"localhost:27017"}]}},
    );
    router.endpoint = Endpoint::FirstRouter;
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    router
}

#[test]
fn causal_shard_read_requires_an_applied_time_before_promoting_a_snapshot() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let member = listener.local_addr().unwrap().to_string();
    let mut router = paired_router(&format!("data/{member}"));
    let seed = ok(
        &mut router,
        doc! {"insert":"items","documents":[{"_id":1}],"$db":"shop"},
    );
    let at = seed.get_timestamp("operationTime").unwrap();
    let floor = bson::Timestamp {
        time: at.time + 20,
        increment: 1,
    };
    let (sent, received) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        // First neither member has applied the time, then the remote
        // voter has. Finally it needs to catch up to a newer local cut.
        for (i, applied) in [at, floor, floor].into_iter().enumerate() {
            let (mut socket, _) = listener.accept().unwrap();
            let mut respond = |name: &str, reply, id| {
                let req = wire::read_request(&mut socket).unwrap().unwrap();
                assert_eq!(req.command.keys().next().unwrap().as_str(), Some(name));
                wire::write_response(&mut socket, &req, id, &reply).unwrap();
                req.command
            };
            respond(
                "hello",
                doc! {"ok":1.0,"isWritablePrimary":true,"setName":"data",
                "me":&member,"hosts":[&member]},
                10,
            );
            respond(
                "getCmdLineOpts",
                doc! {"ok":1.0,"parsed":{"sharding":{"clusterRole":"shardsvr",
                "makoConfig":"cfg/localhost:27017"}}},
                11,
            );
            respond("hello", doc! {"ok":1.0,"operationTime":applied}, 12);
            if i == 2 {
                let newer = bson::Timestamp {
                    time: floor.time + 1,
                    increment: 1,
                };
                let note = respond("appendOplogNote", doc! {"ok":1.0,"operationTime":newer}, 13);
                sent.send(
                    note.get_document("$clusterTime")
                        .unwrap()
                        .get_timestamp("clusterTime")
                        .unwrap(),
                )
                .unwrap();
            }
        }
    });
    let mut find = doc! {"find":"items","$db":"shop","maxTimeMS":200,
    "$clusterTime":{"clusterTime":floor},"readConcern":{"level":"majority","afterClusterTime":floor}};
    let timeout = run(&mut router, find.clone());
    assert_eq!(timeout.get_i32("code"), Ok(50), "{timeout:?}");
    assert_eq!(timeout.get_timestamp("operationTime"), Ok(at));
    find.insert("maxTimeMS", 2000);
    let applied = ok(&mut router, find.clone())
        .get_timestamp("operationTime")
        .unwrap();
    assert!(applied > floor);
    let session = ok(&mut router, doc! {"startSession":1});
    find.insert("lsid", session.get_document("id").unwrap().clone());
    find.insert("autocommit", false);
    find.insert("txnNumber", 1_i64);
    find.insert("startTransaction", true);
    find.insert("$clusterTime", doc! {"clusterTime":applied});
    find.insert(
        "readConcern",
        doc! {"level":"snapshot","afterClusterTime":applied},
    );
    ok(&mut router, find);
    assert_eq!(
        received
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap(),
        applied
    );
    worker.join().unwrap();
}

#[test]
fn never_use_a_seed_from_the_command_to_choose_a_new_endpoint() {
    let candidate = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("other/{}", candidate.local_addr().unwrap());
    let mut router = paired_router("data/localhost:27019");
    let result = run(&mut router, doc! {"addShard":address, "name":"east"});
    assert_eq!(result.get_f64("ok"), Ok(0.0));
    candidate.set_nonblocking(true).unwrap();
    assert_eq!(
        candidate.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(
        first_batch(&mut router, "config", "shards", doc! {}).len(),
        1
    );
}

#[test]
fn failed_admission_and_duplicate_registration_preserve_catalog_cardinality() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let member = listener.local_addr().unwrap().to_string();
    let peer = format!("data/{member}");
    let mut router = paired_router(&peer);
    let worker = std::thread::spawn(move || {
        for mode in ["other", "nonempty", "empty"] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut respond = |name: &str, reply, id| {
                let req = wire::read_request(&mut socket).unwrap().unwrap();
                assert_eq!(req.command.keys().next().unwrap().as_str(), Some(name));
                wire::write_response(&mut socket, &req, id, &reply).unwrap();
            };
            let set = if mode == "other" { "wrong" } else { "data" };
            respond(
                "hello",
                doc! {"ok":1.0,"isWritablePrimary":true,"setName":set,"me":&member,
                "hosts":[&member]},
                10,
            );
            if mode == "other" {
                continue;
            }
            respond(
                "getCmdLineOpts",
                doc! {"ok":1.0,"parsed":{"sharding":{"clusterRole":"shardsvr",
                "makoConfig":"cfg/localhost:27017"}}},
                11,
            );
            let mut databases = vec![doc! {"name":"local"}];
            if mode == "nonempty" {
                databases.push(doc! {"name":"occupied"});
            }
            respond("listDatabases", doc! {"ok":1.0, "databases":databases}, 12);
        }
    });
    let add = doc! {"addShard":&peer,"name":"east"};
    for _ in 0..2 {
        code(&mut router, add.clone(), 96);
        assert_eq!(
            first_batch(&mut router, "config", "shards", doc! {}).len(),
            1
        );
    }
    ok(&mut router, add.clone());
    worker.join().unwrap();
    ok(&mut router, add);
    code(&mut router, doc! {"addShard":peer,"name":"west"}, 20);
    let before = first_batch(&mut router, "config", "shards", doc! {});
    assert_eq!(before.len(), 2);
    // The registered peer is now offline. Do not mark the only live
    // member draining until the peer has been verified again.
    code(&mut router, doc! {"transitionToDedicatedConfigServer":1}, 6);
    assert_eq!(
        first_batch(&mut router, "config", "shards", doc! {}),
        before
    );
}

#[test]
fn remote_primary_is_transactional_and_a_missing_peer_never_falls_back_locally() {
    let store = Store::in_memory_config().unwrap();
    let mut router = context(store.clone(), true);
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    std::thread::spawn(move || {
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.register_data_shard("data/localhost:20364", "east")
            })
            .unwrap();
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.assign_database("inventory", Some("east"))?;
            assert_eq!(
                tx.remote_database("inventory")?,
                Some(("east".into(), "data/localhost:20364".into()))
            );
            Err(Error::bad_value("abort placement"))
        });
        assert!(aborted.is_err());
        store
            .read_transaction(&mut worker, |tx| {
                assert!(!tx.known_database("inventory")?);
                Ok(())
            })
            .unwrap();
    })
    .join()
    .unwrap();
    ok(
        &mut router,
        doc! {"enableSharding":"inventory","primaryShard":"east"},
    );
    let original = first_batch(&mut router, "config", "databases", doc! {"_id":"inventory"});
    assert_eq!(original[0]["primary"].as_str(), Some("east"));
    ok(&mut router, doc! {"enableSharding":"inventory"});
    ok(
        &mut router,
        doc! {"enableSharding":"inventory","primaryShard":"east"},
    );
    code(
        &mut router,
        doc! {"enableSharding":"inventory","primaryShard":"config"},
        20,
    );
    assert_eq!(
        original,
        first_batch(&mut router, "config", "databases", doc! {"_id":"inventory"})
    );
    let history = first_batch(
        &mut router,
        "config",
        "placementHistory",
        doc! {"nss":"inventory"},
    );
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["shards"], Bson::Array(vec!["east".into()]));
    code(
        &mut router,
        doc! {"insert":"items","documents":[{"_id":23}],"$db":"inventory"},
        96,
    );
    code(&mut router, doc! {"find":"items","$db":"inventory"}, 96);
    let session = ok(&mut router, doc! {"startSession":1})["id"].clone();
    code(
        &mut router,
        doc! {"insert":"items","documents":[{"_id":24}],"$db":"inventory",
        "lsid":session.clone(),"txnNumber":1_i64,"autocommit":false,"startTransaction":true},
        96,
    );
    code(
        &mut router,
        doc! {"commitTransaction":1,"lsid":session,"txnNumber":1_i64,"autocommit":false,
        "recoveryToken":{"recoveryShardId":"config"}},
        251,
    );
    router.endpoint = Endpoint::Member;
    assert!(first_batch(&mut router, "inventory", "items", doc! {}).is_empty());
}

#[test]
fn dedicated_routing_requires_a_verified_peer_to_assign_a_new_primary() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let peer = format!("data/{}", listener.local_addr().unwrap());
    let store = Store::in_memory_config().unwrap();
    let mut router = paired_context(&peer, store.clone());
    std::thread::spawn(move || {
        let local = "cfg/localhost:27017";
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.register_data_shard(&peer, "east")?;
                assert!(tx.new_remote_primary("new")?.is_none());
                tx.drain_config_shard(local, &peer)?;
                tx.drain_config_shard(local, &peer)?;
                assert_eq!(
                    tx.new_remote_primary("new")?,
                    Some(("east".into(), peer.clone()))
                );
                Ok(())
            })
            .unwrap();
    })
    .join()
    .unwrap();
    drop(listener);
    let find = doc! {"find":"items", "$db":"new"};
    ok(&mut router, find);
    code(
        &mut router,
        doc! {"insert":"items", "documents":[{"_id":1}], "$db":"new"},
        6,
    );
    assert!(first_batch(&mut router, "config", "databases", doc! {"_id":"new"}).is_empty());
}

#[test]
fn shard_maps_keep_the_config_endpoint_and_reject_ambiguous_addresses() {
    let host = "localhost:27017";
    let cfg = "cfg/localhost:27017";
    let data = "data/localhost:27018";
    let east = doc! {"_id":"east", "host":data};
    let combined = doc! {"_id":"config","host":cfg};
    let map = registration::shard_map(cfg, host, vec![east.clone()]).unwrap();
    let active = registration::shard_map(cfg, host, vec![east, combined]).unwrap();
    assert_eq!(map, active);
    assert_eq!(map["map"]["east"].as_str(), Some(data));
    assert_eq!(map["connStrings"][cfg].as_str(), Some("config"));
    assert_eq!(map["hosts"]["localhost:27018"].as_str(), Some("east"));
    for row in [
        doc! {"_id":"east", "host":"data/localhost:27017"},
        doc! {"_id":"config", "host":data},
        doc! {"_id":"east", "host":cfg},
        doc! {"_id":"east", "host":"localhost:27018"},
    ] {
        assert!(registration::shard_map(cfg, host, vec![row]).is_err());
    }
}

#[test]
fn config_drain_preserves_the_recipient_and_revalidates_every_phase() {
    let store = Store::in_memory_config().unwrap();
    let mut router = context(store.clone(), true);
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    code(
        &mut router,
        doc! {"transitionToDedicatedConfigServer":1},
        20,
    );
    std::thread::spawn(move || {
        let local = "cfg/127.0.0.1:27017";
        let peer = "data/localhost:20364";
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.register_data_shard(peer, "east")?;
                tx.assign_database("sample", Some("config"))?;
                assert!(tx
                    .drain_config_shard(local, "other/localhost:12345")
                    .is_err());
                assert!(tx.drain_config_shard("wrong", peer).is_err());
                Ok(())
            })
            .unwrap();
        let abort: Result<()> = store.transaction(&mut worker, |tx| {
            tx.insert("untracked", "items", &doc! {"_id":1})?;
            assert_eq!(tx.drain_config_shard(local, peer).unwrap_err().code, 20);
            Err(Error::bad_value("roll back local collection"))
        });
        assert_eq!(abort.unwrap_err().code, 2);
        store
            .transaction(&mut worker, |tx| {
                let started = tx.drain_config_shard(local, peer)?;
                assert_eq!(started["state"].as_str(), Some("started"));
                assert_eq!(started["dbsToMove"], Bson::Array(vec!["sample".into()]));
                assert_eq!(tx.drain_empty_shard("east", peer).unwrap_err().code, 20);
                assert!(tx.assign_database("new", Some("config")).is_err());
                tx.enable_database("sample", None)?;
                assert!(tx.remote_database("sample")?.is_none());
                let blocked = tx.drain_config_shard(local, peer)?;
                assert_eq!(blocked["remaining"]["dbs"].as_i64(), Some(1));
                tx.move_primary("sample", "east", peer, &Default::default())?;
                tx.set_balancing(false)?;
                assert_eq!(
                    tx.drain_config_shard(local, peer)?.get_str("state"),
                    Ok("ongoing")
                );
                tx.set_balancing(true)
            })
            .unwrap();
        let abort: Result<()> = store.transaction(&mut worker, |tx| {
            assert_eq!(
                tx.drain_config_shard(local, peer)?.get_str("state"),
                Ok("completed")
            );
            assert!(tx.config_shard()?.is_none());
            Err(Error::bad_value("roll back dedication"))
        });
        assert_eq!(abort.unwrap_err().code, 2);
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(tx.config_shard()?.unwrap().get_bool("draining"), Ok(true));
                assert_eq!(
                    tx.drain_config_shard(local, peer)?.get_str("state"),
                    Ok("completed")
                );
                assert_eq!(tx.drain_config_shard(local, peer).unwrap_err().code, 70);
                assert_eq!(tx.drain_empty_shard("east", peer).unwrap_err().code, 20);
                tx.enable_database("new", None)?;
                assert!(tx.assign_database("local_only", None).is_err());
                assert_eq!(tx.remote_database("new")?, tx.remote_database("sample")?);
                tx.activate_shard(local)?;
                assert_eq!(
                    tx.remote_database("new")?,
                    Some(("east".into(), peer.into()))
                );
                tx.enable_database("restored", None)?;
                assert!(tx.remote_database("restored")?.is_none());
                Ok(())
            })
            .unwrap();
    })
    .join()
    .unwrap();
    assert_eq!(
        first_batch(&mut router, "config", "shards", doc! {}).len(),
        2
    );
}

#[test]
fn primary_changes_and_draining_commit_as_catalog_operations() {
    let store = Store::in_memory_config().unwrap();
    let mut router = context(store.clone(), true);
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    std::thread::spawn(move || {
        let peer = "data/localhost:20364";
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.register_data_shard(peer, "east")?;
                tx.assign_database("sample", Some("east"))?;
                tx.set_balancing(false)
            })
            .unwrap();
        let route = peer::TransactionRoute::resolve(
            &store,
            &mut worker,
            "find",
            &doc! {"find":"items","$db":"sample"},
        )
        .unwrap();
        assert!(route.remote());
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.move_primary("sample", "config", peer, &Default::default())?;
            assert!(tx.remote_database("sample")?.is_none());
            Err(Error::bad_value("rolled back"))
        });
        assert!(aborted.is_err());
        route.verify(&store, &mut worker).unwrap();
        store
            .transaction(&mut worker, |tx| {
                let started = tx.drain_empty_shard("east", peer)?;
                assert_eq!(started.get_str("state"), Ok("started"));
                assert_eq!(started["dbsToMove"], Bson::Array(vec!["sample".into()]));
                Ok(())
            })
            .unwrap();
        assert!(store
            .transaction(&mut worker, |tx| tx.assign_database("second", Some("east")))
            .is_err());
        store
            .transaction(&mut worker, |tx| {
                tx.set_balancing(true)?;
                let ongoing = tx.drain_empty_shard("east", peer)?;
                assert_eq!(ongoing.get_str("state"), Ok("ongoing"));
                assert_eq!(ongoing["remaining"]["dbs"].as_i64(), Some(1));
                tx.move_primary("sample", "config", peer, &Default::default())?;
                tx.set_balancing(false)?;
                let paused = tx.drain_empty_shard("east", peer)?;
                assert_eq!(paused.get_str("state"), Ok("ongoing"));
                assert_eq!(paused["remaining"]["dbs"].as_i64(), Some(0));
                Ok(())
            })
            .unwrap();
        assert_eq!(route.verify(&store, &mut worker).unwrap_err().code, 117);
        store
            .transaction(&mut worker, |tx| {
                tx.set_balancing(true)?;
                assert_eq!(
                    tx.drain_empty_shard("east", peer)?.get_str("state"),
                    Ok("completed")
                );
                Ok(())
            })
            .unwrap();
    })
    .join()
    .unwrap();
    assert_eq!(
        first_batch(&mut router, "config", "shards", doc! {}).len(),
        1
    );
    let dbs = first_batch(&mut router, "config", "databases", doc! {});
    assert_eq!(dbs.len(), 1);
    assert_eq!(dbs[0]["primary"].as_str(), Some("config"));
    assert_eq!(dbs[0]["version"]["lastMod"].as_i32(), Some(2));
}

#[test]
fn stale_or_rolled_back_collection_copy_keeps_the_donor_and_placement() {
    use crate::storage::routing::movement::Source;
    let store = Store::in_memory_config().unwrap();
    let mut router = context(store.clone(), true);
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    std::thread::spawn(move || {
        let mut worker = store.attach_worker().unwrap();
        let s = Source {
            db: "sample",
            coll: "books",
            owner: "east",
            peer: "data/localhost:20364",
        };
        let id = store
            .transaction(&mut worker, |tx| {
                tx.register_data_shard(s.peer, s.owner)?;
                tx.assign_database(s.db, Some("config"))?;
                tx.insert(s.db, s.coll, &doc! {"_id":12})?;
                tx.move_source(&s)
            })
            .unwrap();
        let copy = store
            .read_transaction(&mut worker, |tx| tx.copy_source(&s, id))
            .unwrap();
        store
            .transaction(&mut worker, |tx| tx.insert(s.db, s.coll, &doc! {"_id":13}))
            .unwrap();
        let other = bson::Uuid::new();
        let stale = store.transaction(&mut worker, |tx| tx.publish_copy(&s, &copy, other));
        assert_eq!(stale.unwrap_err().code, 117);
        let current = store
            .read_transaction(&mut worker, |tx| tx.copy_source(&s, id))
            .unwrap();
        assert_eq!(current.rows.len(), 2);
        let rollback: Result<()> = store.transaction(&mut worker, |tx| {
            tx.publish_copy(&s, &current, other)?;
            assert_eq!(
                tx.remote_target(s.db, Some(s.coll))?,
                Some((s.peer.into(), true))
            );
            Err(Error::bad_value("rollback"))
        });
        assert_eq!(rollback.unwrap_err().code, 2);
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.remote_target(s.db, Some(s.coll))?.is_none());
                assert_eq!(tx.copy_source(&s, id)?.rows, current.rows);
                tx.publish_copy(&s, &current, other)
            })
            .unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                assert!(tx.scan(s.db, s.coll, None, 1)?.is_empty());
                assert_eq!(
                    tx.remote_target(s.db, Some(s.coll))?,
                    Some((s.peer.into(), true))
                );
                assert!(tx.remote_target(s.db, Some("sibling"))?.is_none());
                assert!(tx.remote_database(s.db)?.is_none());
                Ok(())
            })
            .unwrap();
    })
    .join()
    .unwrap();
}

#[test]
fn chunk_publication_revalidates_the_map_and_rolls_back_documents_and_history() {
    use crate::storage::routing::movement::Source;
    let store = Store::in_memory_config().unwrap();
    let mut router = context(store.clone(), true);
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    ok(&mut router, doc! {"balancerStop":1});
    ok(
        &mut router,
        doc! {"insert":"parts","documents":[{"_id":-1},{"_id":0},{"_id":3},{"_id":4}],"$db":"db"},
    );
    ok(
        &mut router,
        doc! {"shardCollection":"db.parts","key":{"_id":1}},
    );
    for k in [0, 4] {
        ok(&mut router, doc! {"split":"db.parts","middle":{"_id":k}});
    }
    std::thread::spawn(move || {
        let mut worker = store.attach_worker().unwrap();
        let s = Source {
            db: "db",
            coll: "parts",
            owner: "east",
            peer: "data/localhost:20368",
        };
        store
            .transaction(&mut worker, |tx| tx.register_data_shard(s.peer, s.owner))
            .unwrap();
        let prepare = |tx: &mut crate::storage::DocumentTransaction<'_>| {
            let map = chunk::ChunkMap::load(tx, "db.parts", false)?;
            tx.prepare_range(&s, map, 1)
        };
        let initial = store.read_transaction(&mut worker, prepare).unwrap();
        assert_eq!(initial.copy.rows.len(), 2);
        store
            .transaction(&mut worker, |tx| {
                let mut map = chunk::ChunkMap::load(tx, "db.parts", false)?;
                tx.split_chunk(&mut map, 2, doc! {"_id":6})
            })
            .unwrap();
        let stale = store.transaction(&mut worker, |tx| tx.publish_range(&s, &initial, None));
        assert_eq!(stale.unwrap_err().code, 117);
        let ready = store.read_transaction(&mut worker, prepare).unwrap();
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.publish_range(&s, &ready, None)?;
            assert!(tx.get("db", "parts", &0.into())?.is_none());
            Err(Error::bad_value("rollback migration"))
        });
        assert_eq!(aborted.unwrap_err().code, 2);
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(tx.scan("db", "parts", None, 6)?.len(), 4);
                assert!(tx.distributed("db", "parts")?.is_none());
                assert!(tx
                    .routing_rows("placementHistory", |r| r
                        .get_array("shards")
                        .is_ok_and(|v| v.len() > 1))?
                    .is_empty());
                tx.publish_range(&s, &ready, None)
            })
            .unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                let map = tx.distributed("db", "parts")?.unwrap();
                assert_eq!(map.address, s.peer);
                for key in [-1, 0, 3, 4, 6] {
                    assert_eq!(map.remote(&key.into())?, (0..4).contains(&key));
                }
                assert_eq!(tx.scan("db", "parts", None, 6)?.len(), 2);
                assert_eq!(
                    tx.routing_rows("placementHistory", |r| r
                        .get_array("shards")
                        .is_ok_and(|v| v.len() > 1))?
                        .len(),
                    1
                );
                Ok(())
            })
            .unwrap();
    })
    .join()
    .unwrap();
    assert_eq!(
        first_batch(&mut router, "db", "parts", doc! {"_id":4}).len(),
        1
    );
    code(
        &mut router,
        doc! {"find":"parts","filter":{"_id":0},"$db":"db"},
        96,
    );
    code(
        &mut router,
        doc! {"insert":"parts","documents":[{"_id":2}],"$db":"db"},
        96,
    );
    router.endpoint = Endpoint::Member;
    assert_eq!(first_batch(&mut router, "db", "parts", doc! {}).len(), 2);
}

#[test]
fn subrange_splits_and_removals_commit_or_roll_back_together() {
    use crate::storage::routing::movement::Source;
    let store = Store::in_memory_config().unwrap();
    let mut router = context(store.clone(), true);
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    ok(&mut router, doc! {"balancerStop":1});
    let docs: Vec<Document> = [0, 9, 10, 29, 30, 99, 100]
        .into_iter()
        .map(|id| doc! {"_id":id})
        .collect();
    ok(
        &mut router,
        doc! {"insert":"ranges","documents":docs,"$db":"sample"},
    );
    ok(
        &mut router,
        doc! {"shardCollection":"sample.ranges","key":{"_id":1}},
    );
    for k in [0, 100] {
        ok(
            &mut router,
            doc! {"split":"sample.ranges","middle":{"_id":k}},
        );
    }
    std::thread::spawn(move || {
        let mut worker = store.attach_worker().unwrap();
        let s = Source {
            db: "sample",
            coll: "ranges",
            owner: "east",
            peer: "data/localhost:20378",
        };
        store
            .transaction(&mut worker, |tx| tx.register_data_shard(s.peer, s.owner))
            .unwrap();
        let migration = store
            .read_transaction(&mut worker, |tx| {
                let ns = "sample.ranges";
                let min = doc! {"_id":10_i64};
                let max = doc! {"_id":30};
                for (low, high) in [
                    (None, None),
                    (Some(&max), Some(&min)),
                    (Some(&min), Some(&min)),
                    (Some(&min), Some(&doc! {"_id":101})),
                ] {
                    let map = chunk::ChunkMap::load(tx, ns, false)?;
                    assert!(tx.prepare_interval(&s, map, low, high).is_err());
                }
                let map = chunk::ChunkMap::load(tx, ns, false)?;
                assert_eq!(
                    tx.prepare_interval(&s, map, None, Some(&doc! {"_id":100_i64}))?
                        .copy
                        .rows
                        .len(),
                    6
                );
                let map = chunk::ChunkMap::load(tx, ns, false)?;
                let slice = tx.prepare_interval(&s, map, Some(&min), Some(&max))?;
                assert_eq!(slice.copy.rows.len(), 2);
                Ok(slice)
            })
            .unwrap();
        let abort: Result<()> = store.transaction(&mut worker, |tx| {
            tx.publish_range(&s, &migration, Some(900_000))?;
            assert_eq!(
                chunk::ChunkMap::load(tx, "sample.ranges", false)?
                    .chunks
                    .len(),
                5
            );
            assert_eq!(tx.scan(s.db, s.coll, None, 10)?.len(), 5);
            Err(Error::bad_value("abort after splitting"))
        });
        assert_eq!(abort.unwrap_err().code, 2);
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(
                    chunk::ChunkMap::load(tx, "sample.ranges", false)?
                        .chunks
                        .len(),
                    3
                );
                assert_eq!(tx.scan(s.db, s.coll, None, 10)?.len(), 7);
                tx.publish_range(&s, &migration, None)
            })
            .unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                let map = tx.distributed(s.db, s.coll)?.unwrap();
                for key in [0, 9, 10, 29, 30, 99, 100] {
                    let remote = (10..30).contains(&key);
                    assert_eq!(map.remote(&key.into())?, remote);
                    assert_eq!(tx.get(s.db, s.coll, &key.into())?.is_none(), remote);
                }
                Ok(())
            })
            .unwrap();
    })
    .join()
    .unwrap();
}
