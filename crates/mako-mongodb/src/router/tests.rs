use super::*;
use crate::{
    document::{Context, Engine},
    startup::Startup,
};
use std::sync::Arc;
mod consistency;
mod history;
mod paired;
mod resharding;

fn startup() -> Startup {
    Startup::parse(
        [
            "mako-mongodb",
            "--dbpath",
            "test",
            "--replSet",
            "cfg",
            "--makoRouter",
            "127.0.0.1:27018",
        ]
        .map(String::from)
        .to_vec(),
    )
    .unwrap()
    .unwrap()
}

fn context(store: Arc<Store>, fresh: bool) -> Context {
    let engine =
        Engine::for_listener(store, startup(), "127.0.0.1:27017".parse().unwrap()).unwrap();
    let mut router = Context::new(engine).unwrap();
    if fresh {
        ok(&mut router, doc! {"replSetInitiate":1});
    }
    router.endpoint = Endpoint::FirstRouter;
    router
}

fn run(ctx: &mut Context, mut cmd: Document) -> Document {
    if !cmd.contains_key("$db") {
        cmd.insert("$db", "admin");
    }
    ctx.execute(&cmd, 42)
}
fn ok(ctx: &mut Context, cmd: Document) -> Document {
    let reply = run(ctx, cmd);
    assert_eq!(reply.get_f64("ok"), Ok(1.0), "{reply:?}");
    reply
}
fn code(ctx: &mut Context, cmd: Document, expected: i32) {
    let reply = run(ctx, cmd);
    assert_eq!(reply.get_i32("code"), Ok(expected), "{reply:?}");
}

#[test]
fn routed_parameters_and_help_stay_local_to_the_listener() {
    let mut ctx = context(Store::in_memory_config().unwrap(), true);
    ok(&mut ctx, doc! {"transitionFromDedicatedConfigServer":1});
    // Initialize the process-wide descriptor cache from the router first.
    let commands = ok(&mut ctx, doc! {"listCommands":1});
    let advertised = &commands["commands"];
    let parameter = "ttlMonitorEnabled";
    assert!(!advertised["getParameter"]["help"]
        .as_str()
        .unwrap()
        .contains(parameter));
    assert_eq!(
        advertised["collMod"]["help"].as_str(),
        Some("no help defined")
    );
    code(
        &mut ctx,
        doc! {"setParameter":1,"ttlMonitorEnabled":false},
        72,
    );
    for name in ["allowDiskUseByDefault", "writePeriodicNoops"] {
        let mut set = doc! {"setParameter":1};
        set.insert(name, false);
        assert_eq!(ok(&mut ctx, set).get_bool("was"), Ok(true));
    }
    let get = doc! {"getParameter":1,"allowDiskUseByDefault":1,"writePeriodicNoops":1,"ttlMonitorEnabled":1};
    let changes = ok(&mut ctx, get.clone());
    assert_eq!(changes.get_bool("allowDiskUseByDefault"), Ok(false));
    assert_eq!(changes.get_bool("writePeriodicNoops"), Ok(false));
    assert!(!changes.contains_key(parameter));
    let help = doc! {"collMod":"orders","help":true,"validator":{"key":7},"$db":"shop"};
    ok(&mut ctx, doc! {"create":"orders","$db":"shop"});
    assert!(ok(&mut ctx, help.clone()).contains_key("help"));
    ctx.endpoint = Endpoint::Member;
    let direct = ok(&mut ctx, get);
    for name in ["allowDiskUseByDefault", "writePeriodicNoops", parameter] {
        assert_eq!(direct.get_bool(name), Ok(true));
    }
    let commands = ok(&mut ctx, doc! {"listCommands":1});
    let listed = &commands["commands"];
    assert!(listed["getParameter"]["help"]
        .as_str()
        .unwrap()
        .contains(parameter));
    assert_eq!(
        listed["mapReduce"]["secondaryOverrideOk"].as_bool(),
        Some(true)
    );
    let reply = ok(&mut ctx, help);
    assert!(reply
        .get_str("help")
        .unwrap()
        .ends_with(crate::index_modify::HELP));
    let reply = ok(
        &mut ctx,
        doc! {"insert":"orders","documents":[{"_id":1}],"$db":"shop"},
    );
    assert!(!reply.contains_key("writeErrors"));
}

#[test]
fn config_shard_registration_is_idempotent_and_never_dials_unknown_seeds() {
    let mut router = context(Store::in_memory_config().unwrap(), true);
    let address = "cfg/127.0.0.1:27017";
    assert_eq!(
        ok(&mut router, doc! {"netstat":1}).get_str("configserver"),
        Ok(address)
    );
    code(&mut router, doc! {"addShard":address}, 96);
    code(&mut router, doc! {"addShard":"127.0.0.1:27017"}, 96);
    code(
        &mut router,
        doc! {"addShard":"unknown/127.0.0.1:29001"},
        115,
    );
    assert!(ok(&mut router, doc! {"listShards":1})
        .get_array("shards")
        .unwrap()
        .is_empty());
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    let before = ok(&mut router, doc! {"listShards":1});
    for seed in [
        address,
        "cfg/127.0.0.1",
        "cfg/localhost:27018,127.0.0.1:027017",
    ] {
        assert_eq!(
            ok(&mut router, doc! {"addshard":seed,"name":"config"}).get_str("shardAdded"),
            Ok("config")
        );
    }
    for (q, expected) in [
        (doc! {"addShard":address,"name":"conflict"}, 20),
        (doc! {"addShard":"other/127.0.0.1"}, 20),
        (doc! {"addShard":"cfg/localhost:29001"}, 20),
        (doc! {"addShard":"cfg/127.0.0.1,other"}, 72),
        (doc! {"addShard":"cfg/127.0.0.1,"}, 9),
        (doc! {"addShard":"cfg/[::1]:0"}, 9),
        (doc! {"addShard":address,"name":null,"maxSize":0}, 14),
        (doc! {"addShard":address,"name":"","maxSize":0}, 72),
        (doc! {"addShard":address,"name":""}, 2),
        (doc! {"addShard":"other/127.0.0.1:29001"}, 115),
    ] {
        code(&mut router, q, expected);
    }
    assert_eq!(
        before["shards"],
        ok(&mut router, doc! {"listShards":1})["shards"]
    );
    router.endpoint = Endpoint::Member;
    code(&mut router, doc! {"addShard":address}, 59);
    code(&mut router, doc! {"netstat":1}, 59);
}

#[test]
fn separate_listener_identity_and_catalog_visibility() {
    let mut router = context(Store::in_memory_config().unwrap(), true);
    router.endpoint = Endpoint::Member;
    assert_eq!(
        ok(&mut router, doc! {"hello":1}).get_i32("configsvr"),
        Ok(2)
    );
    code(&mut router, doc! {"listShards":1}, 59);
    router.endpoint = Endpoint::FirstRouter;
    let hello = ok(&mut router, doc! {"hello":1});
    assert_eq!(hello.get_str("msg"), Ok("isdbgrid"));
    assert!(!hello.contains_key("setName"));
    code(&mut router, doc! {"replSetGetConfig":1}, 59);
    code(&mut router, doc! {"find":"oplog.rs","$db":"local"}, 20);
    let commands = ok(&mut router, doc! {"listCommands":1});
    let listed = commands.get_document("commands").unwrap();
    assert!(listed.contains_key("listShards"));
    assert!(!listed.contains_key("replSetReconfig"));
    assert!(catalog::ROUTER_NAMES.windows(2).all(|a| a[0] < a[1]));
    assert!(ok(&mut router, doc! {"listShards":1})
        .get_array("shards")
        .unwrap()
        .is_empty());
    code(&mut router, doc! {"enableSharding":"shop"}, 70);
    code(
        &mut router,
        doc! {"insert":"orders","documents":[{"_id":1}],"$db":"shop"},
        70,
    );
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    assert_eq!(
        ok(&mut router, doc! {"listShards":1})
            .get_array("shards")
            .unwrap()
            .len(),
        1
    );
    code(
        &mut router,
        doc! {"transitionToDedicatedConfigServer":1},
        20,
    );
    for routed in [false, true] {
        let ctx = &mut router;
        ctx.endpoint = if routed {
            Endpoint::FirstRouter
        } else {
            Endpoint::Member
        };
        code(ctx, doc! {"drop":"shards","$db":"config"}, 20);
        code(ctx, doc! {"dropDatabase":1,"$db":"config"}, 20);
        let r = run(
            ctx,
            doc! {"delete":"version","deletes":[{"q":{},"limit":0}],"$db":"config"},
        );
        assert!(
            r.get_i32("code") == Ok(20) || r.get_array("writeErrors").is_ok(),
            "{r:?}"
        );
    }
    ok(&mut router, doc! {"flushRouterConfig":1});
    assert!(!active());
}

#[test]
fn database_assignment_rolls_back_and_releases_case_claims() {
    let store = Store::in_memory_config().unwrap();
    let mut router = context(store.clone(), true);
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    let error = std::thread::spawn(move || {
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("shop", "products", &doc! {"_id":1})?;
                tx.insert("shop", "products", &doc! {"_id":1})
            })
            .unwrap_err()
    })
    .join()
    .unwrap();
    assert_eq!(error.code, 11000);
    code(&mut router, doc! {"getDatabaseVersion":"shop"}, 26);
    ok(
        &mut router,
        doc! {"insert":"products","documents":[{"_id":1}],"$db":"Shop"},
    );
    code(&mut router, doc! {"enableSharding":"shop"}, 13297);
    let first = ok(&mut router, doc! {"getDatabaseVersion":"Shop"});
    ok(&mut router, doc! {"enableSharding":"Shop"});
    let second = ok(&mut router, doc! {"getDatabaseVersion":"Shop"});
    assert_eq!(first.get("dbVersion"), second.get("dbVersion"));
    ok(&mut router, doc! {"dropDatabase":1,"$db":"Shop"});
    code(&mut router, doc! {"getDatabaseVersion":"Shop"}, 26);
    ok(&mut router, doc! {"enableSharding":"shop"});
    assert_ne!(
        first.get("dbVersion"),
        ok(&mut router, doc! {"getDatabaseVersion":"shop"}).get("dbVersion")
    );
}

#[test]
fn config_role_is_durable_and_cannot_adopt_an_existing_catalog() {
    let root = tempfile::tempdir().unwrap();
    let first = {
        let mut router = context(Store::open_config_server(root.path(), "cfg").unwrap(), true);
        ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
        ok(&mut router, doc! {"balancerStop":1});
        ok(&mut router, doc! {"enableSharding":"shop"});
        ok(&mut router, doc! {"getDatabaseVersion":"shop"})
    };
    assert!(Store::open(root.path()).is_err());
    assert!(Store::open_config_server(root.path(), "other").is_err());
    let mut router = context(
        Store::open_config_server(root.path(), "cfg").unwrap(),
        false,
    );
    assert_eq!(
        first.get("dbVersion"),
        ok(&mut router, doc! {"getDatabaseVersion":"shop"}).get("dbVersion")
    );
    assert_eq!(
        ok(&mut router, doc! {"balancerStatus":1}).get_str("mode"),
        Ok("off")
    );
    let regular = tempfile::tempdir().unwrap();
    {
        let store = Store::open(regular.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| tx.insert("records", "a", &doc! {"_id":1}))
            .unwrap();
    }
    assert!(Store::open_config_server(regular.path(), "cfg").is_err());
    assert!(Store::open(regular.path()).is_ok());
}

#[test]
fn startup_rejects_incompatible_router_profiles() {
    for flags in [
        "--makoRouter 127.0.0.1:9000",
        "--replSet cfg --makoRouter 0.0.0.0:28000",
        "--replSet cfg --makoRouter 127.0.0.1:9000 --makoRouter 127.0.0.1:8000",
        "--replSet cfg --makoRouter bad",
        "--replSet cfg --makoSecondRouter 127.0.0.1:9001",
        "--replSet cfg --makoRouter 127.0.0.1:9000 --makoSecondRouter 127.0.0.1:9000",
        "--replSet cfg --makoRouter 127.0.0.1:0 --makoSecondRouter 0.0.0.0:9001",
        "--replSet cfg --makoRouter 127.0.0.1:0 --makoSecondRouter 127.0.0.1:0 --makoSecondRouter 127.0.0.1:0",
    ] {
        let args = format!("mako-mongodb --dbpath test {flags}");
        assert!(Startup::parse(args.split_whitespace().map(String::from).collect()).is_err());
    }
}

#[test]
fn two_private_router_addresses_report_the_requested_ports() {
    for (a, b) in [(0, 0), (9000, 9001)] {
        let args = format!("mako-mongodb --dbpath test --replSet cfg --makoRouter 127.0.0.1:{a} --makoSecondRouter 127.0.0.1:{b}");
        let startup = Startup::parse(args.split_whitespace().map(String::from).collect())
            .unwrap()
            .unwrap();
        assert_eq!(startup.router.unwrap().port(), a);
        assert_eq!(startup.second_router.unwrap().port(), b);
        assert_eq!(
            startup.response["parsed"]["sharding"],
            bson::Bson::Document(doc! {
                "clusterRole": "configsvr", "makoRouter": format!("127.0.0.1:{a}"),
                "makoSecondRouter": format!("127.0.0.1:{b}"),
            })
        );
    }
}

fn config_shard() -> Context {
    let mut router = context(Store::in_memory_config().unwrap(), true);
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    router
}

fn first_batch(ctx: &mut Context, db: &str, coll: &str, filter: Document) -> Vec<Bson> {
    ok(ctx, doc! {"find":coll,"filter":filter,"$db":db})
        .get_document("cursor")
        .unwrap()
        .get_array("firstBatch")
        .unwrap()
        .clone()
}

#[test]
fn expanded_sharding_event_is_committed_once_and_resumable() {
    let mut ctx = config_shard();
    ok(&mut ctx, doc! {"create":"items","$db":"shop"});
    let mut watches = Vec::new();
    for enabled in [false, true] {
        let reply = ok(
            &mut ctx,
            doc! {"aggregate":"items","pipeline":[{"$changeStream":{
            "showExpandedEvents":enabled}}],"cursor":{"batchSize":0},"$db":"shop"},
        );
        watches.push(reply.get_document("cursor").unwrap().get_i64("id").unwrap());
    }
    let shard = doc! {"shardCollection":"shop.items","key":{"_id":1}};
    ok(&mut ctx, shard.clone());
    ok(&mut ctx, shard);
    code(
        &mut ctx,
        doc! {"shardCollection":"shop.items","key":{"other":1}},
        23,
    );
    ok(
        &mut ctx,
        doc! {"insert":"items","documents":[{"_id":1}],"$db":"shop"},
    );
    for (index, id) in watches.into_iter().enumerate() {
        let reply = ok(
            &mut ctx,
            doc! {"getMore":id,"collection":"items","maxTimeMS":1000,"$db":"shop"},
        );
        let batch = reply
            .get_document("cursor")
            .unwrap()
            .get_array("nextBatch")
            .unwrap();
        assert_eq!(batch.len(), 1 + index, "{batch:?}");
        let insert = batch.last().unwrap().as_document().unwrap();
        assert_eq!(insert.get_str("operationType"), Ok("insert"));
        if index == 0 {
            continue;
        }
        let created = batch[0].as_document().unwrap();
        assert_eq!(created.get_str("operationType"), Ok("shardCollection"));
        assert_eq!(
            created.get_document("ns").unwrap(),
            &doc! {"db":"shop","coll":"items"}
        );
        assert_eq!(
            created.get("collectionUUID"),
            Some(&insert["collectionUUID"])
        );
        assert_eq!(
            created.get_document("operationDescription").unwrap(),
            &doc! {"shardKey":{"_id":1},"unique":false,"presplitHashedZones":false}
        );
        let token = created.get_document("_id").unwrap();
        let again = ok(
            &mut ctx,
            doc! {"aggregate":"items","pipeline":[{"$changeStream":{
            "showExpandedEvents":true, "resumeAfter":token}}],"cursor":{},"$db":"shop"},
        );
        assert_eq!(
            again
                .get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap(),
            &batch[1..]
        );
    }
}

#[test]
fn routed_transaction_recovery_belongs_to_the_receiving_listener() {
    let mut ctx = config_shard();
    let session = ok(&mut ctx, doc! {"startSession": 1})
        .get_document("id")
        .unwrap()
        .clone();
    let reply = ok(
        &mut ctx,
        doc! {
            "insert":"items", "documents":[{"_id":1}], "$db":"shop",
            "lsid":&session, "txnNumber":1_i64, "autocommit":false, "startTransaction":true,
        },
    );
    let terminal = doc! {
        "commitTransaction":1, "lsid":session, "txnNumber":1_i64,
        "autocommit":false, "recoveryToken":reply.get_document("recoveryToken").unwrap(),
        "writeConcern":{"w":"majority"}
    };
    let committed = ok(&mut ctx, terminal.clone());
    let writer = committed.get_document("recoveryToken").unwrap();
    assert_eq!(writer.get_str("recoveryShardId"), Ok("config"));
    let recovery = |ctx: &mut Context| {
        let reply = ok(ctx, doc! {"serverStatus":1});
        let categories = reply
            .get_document("transactions")
            .unwrap()
            .get_document("commitTypes")
            .unwrap();
        let recovered = categories.get_document("recoverWithToken").unwrap();
        assert!(recovered.get_i64("successfulDurationMicros").unwrap() >= 0);
        (
            recovered.get_i64("initiated").unwrap(),
            recovered.get_i64("successful").unwrap(),
            categories
                .get_document("singleShard")
                .unwrap()
                .get_i64("successful")
                .unwrap(),
        )
    };
    assert_eq!(recovery(&mut ctx), (0, 0, 1));
    let mut repeat = terminal.clone();
    repeat.insert("recoveryToken", doc! {"recoveryShardId":"untrusted"});
    assert_eq!(
        ok(&mut ctx, repeat).get_document("recoveryToken").unwrap(),
        writer
    );
    assert_eq!(recovery(&mut ctx), (0, 0, 1));
    ctx.endpoint = Endpoint::SecondRouter;
    assert_eq!(recovery(&mut ctx), (0, 0, 0));
    let mut wrong_number = terminal.clone();
    wrong_number.insert("txnNumber", 2_i64);
    code(&mut ctx, wrong_number, 251);
    assert_eq!(recovery(&mut ctx), (0, 0, 0));
    assert_eq!(
        ok(&mut ctx, terminal)
            .get_document("recoveryToken")
            .unwrap(),
        writer
    );
    assert_eq!(recovery(&mut ctx), (1, 1, 0));
    ctx.endpoint = Endpoint::FirstRouter;
    assert_eq!(recovery(&mut ctx), (0, 0, 1));
}

#[test]
fn routed_transaction_reports_the_writer_until_completion() {
    let mut router = config_shard();
    ok(&mut router, doc! {"create":"items","$db":"shop"});
    let session = ok(&mut router, doc! {"startSession":1})
        .get_document("id")
        .unwrap()
        .clone();
    let statement = |number: i64, start: bool, mut command: Document| {
        command.insert("lsid", session.clone());
        command.insert("txnNumber", number);
        command.insert("autocommit", false);
        if start {
            command.insert("startTransaction", true);
        }
        command
    };
    let find = doc! {"find":"items","$db":"shop"};
    for (number, commit) in [(1, true), (2, false)] {
        let read = ok(&mut router, statement(number, true, find.clone()));
        assert!(read.get_document("recoveryToken").unwrap().is_empty());
        let insert = doc! {"insert":"items","documents":[{"_id":number}],"$db":"shop"};
        let write = ok(&mut router, statement(number, false, insert));
        let writer = write.get_document("recoveryToken").unwrap();
        assert_eq!(writer.get_str("recoveryShardId"), Ok("config"));
        let after = ok(&mut router, statement(number, false, find.clone()));
        assert_eq!(after.get_document("recoveryToken").unwrap(), writer);
        let name = if commit {
            "commitTransaction"
        } else {
            "abortTransaction"
        };
        let completed = ok(
            &mut router,
            statement(number, false, doc! {name:1,"recoveryToken":writer.clone()}),
        );
        if commit {
            assert_eq!(completed.get_document("recoveryToken").unwrap(), writer);
        }
        let outside = ok(&mut router, find.clone());
        assert!(!outside.contains_key("recoveryToken"));
        let rows = outside
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap();
        assert_eq!(rows, &vec![Bson::Document(doc! {"_id":1_i64})]);
    }
    ok(&mut router, statement(3, true, find.clone()));
    let end = statement(3, false, doc! {"commitTransaction":1});
    for _ in 0..2 {
        let receipt = ok(&mut router, end.clone());
        assert!(receipt.get_document("recoveryToken").unwrap().is_empty());
    }
    router.endpoint = Endpoint::Member;
    let direct = ok(&mut router, statement(4, true, find));
    assert!(!direct.contains_key("recoveryToken"));
    let direct = ok(
        &mut router,
        statement(4, false, doc! {"commitTransaction":1}),
    );
    assert!(!direct.contains_key("recoveryToken"));
}

#[test]
fn cluster_catalog_reads_current_routing_metadata() {
    let mut router = config_shard();
    let ns = "shop.events";
    let catalog = |ctx: &mut Context| {
        ok(
            ctx,
            doc! {"aggregate":1,"pipeline":[
                {"$listClusterCatalog":{"shards":true,"balancingConfiguration":true}},
                {"$match":{"ns":ns}}
            ],"cursor":{},"$db":"shop"},
        )
        .get_document("cursor")
        .unwrap()
        .get_array("firstBatch")
        .unwrap()[0]
            .as_document()
            .unwrap()
            .clone()
    };
    ok(&mut router, doc! {"create":"events","$db":"shop"});
    let before = catalog(&mut router);
    assert_eq!(before.get_bool("sharded"), Ok(false));
    assert!(!before.contains_key("chunkSize"));
    ok(&mut router, doc! {"shardCollection":ns,"key":{"account":1}});
    ok(&mut router, doc! {"split":ns,"middle":{"account":2}});
    ok(
        &mut router,
        doc! {"configureCollectionBalancing":ns,"enableBalancing":false,"chunkSize":256},
    );
    let after = catalog(&mut router);
    assert_eq!(after["info"], before["info"]);
    assert_eq!(after.get_bool("sharded"), Ok(true));
    assert_eq!(after.get_document("shardKey"), Ok(&doc! {"account":1}));
    assert_eq!(after.get_array("shards").unwrap(), &[Bson::from("config")]);
    assert_eq!(after.get_bool("balancingEnabled"), Ok(false));
    assert_eq!(after.get_bool("autoMergingEnabled"), Ok(true));
    assert_eq!(after.get_i64("chunkSize"), Ok(256));
    ok(&mut router, doc! {"drop":"events","$db":"shop"});
    ok(&mut router, doc! {"create":"events","$db":"shop"});
    let recreated = catalog(&mut router);
    assert_ne!(recreated["info"], after["info"]);
    assert!(!recreated.contains_key("shardKey"));
    assert!(!recreated.contains_key("balancingEnabled"));
}

#[test]
fn sharding_preserves_previous_state_on_index_failure() {
    let mut router = config_shard();
    let key = doc! {"account":1};
    let request = doc! {"shardCollection":"shop.events","key":&key};
    ok(
        &mut router,
        doc! {"insert":"events","documents":[{"_id":1,"account":5}],"$db":"shop"},
    );
    code(&mut router, request.clone(), 72);
    code(&mut router, doc! {"getShardVersion":"shop.events"}, 26);
    assert!(first_batch(
        &mut router,
        "config",
        "collections",
        doc! {"_id":"shop.events"}
    )
    .is_empty());
    assert!(first_batch(&mut router, "config", "chunks", doc! {}).is_empty());
    ok(
        &mut router,
        doc! {"createIndexes":"events","indexes":[{"key":{"account":1,"n":1},"name":"acct"}],"$db":"shop"},
    );
    ok(&mut router, request.clone());
    let rows = first_batch(
        &mut router,
        "config",
        "collections",
        doc! {"_id":"shop.events"},
    );
    let row = rows[0].as_document().unwrap();
    assert_eq!(row.get_document("key"), Ok(&key));
    let filter = doc! {"uuid":&row["uuid"]};
    let mut chunks = first_batch(&mut router, "config", "chunks", filter.clone());
    assert_eq!(chunks.len(), 1);
    ok(&mut router, request);
    code(
        &mut router,
        doc! {"shardCollection":"shop.events","key":{"else":1}},
        23,
    );
    code(
        &mut router,
        doc! {"dropIndexes":"events","index":"acct","$db":"shop"},
        370,
    );
    code(
        &mut router,
        doc! {"collMod":"events","index":{"name":"acct","hidden":true},"$db":"shop"},
        72,
    );
    chunks[0].as_document_mut().unwrap().insert(
        "lastmod",
        bson::Timestamp {
            time: 1,
            increment: 2,
        },
    );
    assert_eq!(
        first_batch(&mut router, "config", "chunks", filter.clone()),
        chunks
    );
    assert_eq!(
        first_batch(
            &mut router,
            "config",
            "collections",
            doc! {"_id":"shop.events"}
        ),
        rows
    );
    ok(
        &mut router,
        doc! {"renameCollection":"shop.events","to":"shop.logs"},
    );
    code(&mut router, doc! {"getShardVersion":"shop.events"}, 26);
    ok(&mut router, doc! {"getShardVersion":"shop.logs"});
    ok(&mut router, doc! {"dropDatabase":1,"$db":"shop"});
    assert!(first_batch(
        &mut router,
        "config",
        "collections",
        doc! {"_id":"shop.logs"}
    )
    .is_empty());
    assert!(first_batch(&mut router, "config", "chunks", filter).is_empty());
}

#[test]
fn shard_key_constraints_survive_bypass_and_direct_writes() {
    let mut router = config_shard();
    ok(
        &mut router,
        doc! {"shardCollection":"shop.nested","key":{"user.name":1,"region":1}},
    );
    for routed in [true, false] {
        router.endpoint = if routed {
            Endpoint::FirstRouter
        } else {
            Endpoint::Member
        };
        let reply = ok(
            &mut router,
            doc! {"insert":"nested","bypassDocumentValidation":true,"ordered":false,
            "documents":[{"user":[{}]},{"user":{"name":[1]}},{"region":[]},{"_id":routed,"region":null}],"$db":"shop"},
        );
        let errors = reply.get_array("writeErrors").unwrap();
        assert_eq!(errors.len(), 3);
        assert!(errors
            .iter()
            .all(|e| e.as_document().unwrap().get_i32("code") == Ok(61)));
        let update = ok(
            &mut router,
            doc! {"update":"nested","updates":[{"q":{"_id":routed},"u":{"$set":{"region":1}}}],
            "bypassDocumentValidation":true,"$db":"shop"},
        );
        assert_eq!(
            update.get_array("writeErrors").unwrap()[0]["code"],
            Bson::Int32(20)
        );
    }
    router.endpoint = Endpoint::FirstRouter;
    let rows = first_batch(&mut router, "shop", "nested", doc! {});
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r["region"] == Bson::Null));
}

#[test]
fn ranged_size_and_count_use_the_router_view() {
    let mut router = config_shard();
    ok(
        &mut router,
        doc! {"shardCollection":"shop.log","key":{"x":1,"y":1}},
    );
    let rows = (0..8)
        .map(|i| doc! {"_id":i,"x":i,"y":i})
        .collect::<Vec<_>>();
    ok(
        &mut router,
        doc! {"insert":"log","documents":rows,"$db":"shop"},
    );
    let counted = ok(
        &mut router,
        doc! {"count":"log","limit":-3,"skip":2,"$db":"shop"},
    );
    assert_eq!(counted["n"], Bson::Int32(3));
    assert_eq!(counted["shards"]["config"], Bson::Int32(5));
    code(
        &mut router,
        doc! {"dataSize":"shop.log","keyPattern":{"_id":1},"$db":"shop"},
        2,
    );
    code(
        &mut router,
        doc! {"dataSize":"shop.log","min":{"x":2},"max":{"x":5},"$db":"shop"},
        2,
    );
    let size = ok(
        &mut router,
        doc! {"dataSize":"shop.log","min":{"x":1,"y":1},"max":{"x":5,"y":5},"maxObjects":2,"$db":"shop"},
    );
    assert_eq!(size.get_i64("numObjects"), Ok(3));
    assert!(!size.contains_key("maxReached") && !size.contains_key("estimate"));
    router.endpoint = Endpoint::Member;
    let size = ok(
        &mut router,
        doc! {"dataSize":"shop.log","maxObjects":2,"$db":"shop"},
    );
    assert_eq!(size.get_bool("maxReached"), Ok(true));
}

#[test]
fn routing_does_not_mutate_an_unregistered_member_database() {
    let mut ctx = config_shard();
    ctx.endpoint = Endpoint::Member;
    let db = "unregistered";
    let ns = "unregistered.rows";
    let row = doc! {"_id":10, "k":3};
    let database = doc! {"getDatabaseVersion":db};
    let placement = doc! {"getShardVersion":ns,"fullMetadata":true};
    assert_eq!(
        ok(&mut ctx, placement.clone()).get_str("global"),
        Ok("UNKNOWN")
    );
    ok(
        &mut ctx,
        doc! {"insert":"rows","documents":[row.clone()],"$db":db},
    );
    assert!(ok(&mut ctx, database.clone())
        .get_document("dbVersion")
        .unwrap()
        .is_empty());
    assert_eq!(
        ok(&mut ctx, placement.clone()).get_timestamp("global"),
        Ok(bson::Timestamp {
            time: 0,
            increment: 0
        })
    );

    ctx.endpoint = Endpoint::FirstRouter;
    code(&mut ctx, doc! {"create":"new","capped":true,"$db":db}, 72);
    code(
        &mut ctx,
        doc! {"listIndexes":"rows","invalid":1,"$db":db},
        40415,
    );
    code(
        &mut ctx,
        doc! {"createIndexes":"rows","indexes":2,"$db":db},
        14,
    );
    for cmd in [
        doc! {"collMod":"rows","validator":{"k":9},"$db":db},
        doc! {"convertToCapped":"rows","size":4096,"$db":db},
        doc! {"renameCollection":ns,"to":"unregistered.new"},
        doc! {"dropIndexes":"rows","index":"*","$db":db},
    ] {
        code(&mut ctx, cmd, 26);
    }
    for stage in [
        doc! {"$out":"rows"},
        doc! {"$facet":{"rows":[]}},
        doc! {"$merge":"rows"},
    ] {
        let result = ok(
            &mut ctx,
            doc! {"aggregate":"rows","pipeline":[stage],"cursor":{"batchSize":0},"$db":db},
        );
        assert_eq!(result["cursor"]["id"].as_i64(), Some(0));
        assert!(result["cursor"]["firstBatch"]
            .as_array()
            .unwrap()
            .is_empty());
    }
    assert!(first_batch(&mut ctx, db, "rows", doc! {}).is_empty());
    ok(&mut ctx, doc! {"drop":"rows","$db":db});
    ok(&mut ctx, doc! {"dropDatabase":1,"$db":db});
    code(&mut ctx, database.clone(), 26);
    ctx.endpoint = Endpoint::Member;
    assert_eq!(
        first_batch(&mut ctx, db, "rows", doc! {}),
        vec![Bson::Document(row)]
    );
    ctx.endpoint = Endpoint::FirstRouter;
    let reply = ok(
        &mut ctx,
        doc! {"update":"rows","updates":[{"q":{"_id":10},"u":{"$set":{"k":4}}}],"$db":db},
    );
    assert_eq!(reply.get_i32("n"), Ok(1));
    let db_version = ok(&mut ctx, database.clone());
    ok(&mut ctx, doc! {"shardCollection":ns,"key":{"_id":1}});
    let before = version(&mut ctx, ns);
    ctx.endpoint = Endpoint::Member;
    let info = ok(&mut ctx, placement);
    assert_eq!(info["global"], before["version"]);
    assert_eq!(info["metadata"]["chunks"], before["chunks"]);
    ok(&mut ctx, doc! {"dropDatabase":1,"$db":db});
    assert_eq!(
        ok(&mut ctx, database.clone())["dbVersion"],
        db_version["dbVersion"]
    );
    ctx.endpoint = Endpoint::FirstRouter;
    let result = ok(&mut ctx, doc! {"checkMetadataConsistency":1,"$db":db});
    assert_eq!(
        result["cursor"]["firstBatch"].as_array().unwrap()[0]["type"].as_str(),
        Some("MissingLocalCollection")
    );
    ok(&mut ctx, doc! {"dropDatabase":1,"$db":db});
    code(&mut ctx, database, 26);
    ctx.endpoint = Endpoint::Member;
    assert_eq!(
        ok(&mut ctx, doc! {"getShardVersion":ns}).get_str("global"),
        Ok("UNKNOWN")
    );
}

fn version(ctx: &mut Context, ns: &str) -> Document {
    let info = ok(ctx, doc! {"getShardVersion":ns,"fullMetadata":true});
    ["version", "versionEpoch", "versionTimestamp", "chunks"]
        .into_iter()
        .map(|field| (field.to_owned(), info[field].clone()))
        .collect()
}

#[test]
fn split_and_merge_keep_contiguous_bounds_with_monotonic_versions() {
    let mut router = config_shard();
    let ns = "shop.events";
    ok(&mut router, doc! {"shardCollection":ns,"key":{"x":1}});
    let values = [1, 1, 1, 1, 1, 1, 1, 2, 3];
    let rows = values
        .into_iter()
        .enumerate()
        .map(|(i, x)| doc! {"_id":i as i32,"x":x})
        .collect::<Vec<_>>();
    ok(
        &mut router,
        doc! {"insert":"events","documents":rows,"$db":"shop"},
    );
    ok(&mut router, doc! {"split":ns,"find":{"x":{"$eq":1}}});
    let current = version(&mut router, ns);
    assert_eq!(
        current.get_timestamp("version"),
        Ok(bson::Timestamp {
            time: 1,
            increment: 2
        })
    );
    let ranges = current.get_array("chunks").unwrap();
    assert_eq!(ranges.len(), 2);
    assert_eq!(
        ranges[0].as_array().unwrap()[1],
        Bson::Document(doc! {"x":2})
    );
    let duplicate = run(&mut router, doc! {"split":ns,"middle":{"x":2}});
    assert_eq!(duplicate.get_f64("ok"), Ok(0.0));
    assert!(!duplicate.contains_key("code"));
    code(&mut router, doc! {"split":ns,"find":{"x":1}}, 87);
    code(
        &mut router,
        doc! {"mergeChunks":ns,"bounds":[{"x":1},{"x":3}]},
        13388,
    );
    assert_eq!(version(&mut router, ns), current);
    ok(
        &mut router,
        doc! {"mergeChunks":ns,"bounds":[{"x":Bson::MinKey},{"x":Bson::MaxKey}]},
    );
    let merged = version(&mut router, ns);
    assert_eq!(
        merged.get_timestamp("version"),
        Ok(bson::Timestamp {
            time: 1,
            increment: 3
        })
    );
    assert_eq!(merged.get_array("chunks").unwrap().len(), 1);
    assert_eq!(first_batch(&mut router, "shop", "events", doc! {}).len(), 9);
}

#[test]
fn rollback_after_chunk_or_refinement_writes_restores_the_entire_catalog() {
    let store = Store::in_memory_config().unwrap();
    let mut router = context(store.clone(), true);
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    let ns = "shop.events";
    ok(&mut router, doc! {"shardCollection":ns,"key":{"x":1}});
    ok(
        &mut router,
        doc! {"createIndexes":"events","indexes":[{"name":"xy","key":{"x":1,"y":1}}],"$db":"shop"},
    );
    ok(&mut router, doc! {"split":ns,"middle":{"x":10}});
    let original = version(&mut router, ns);
    let rows = first_batch(&mut router, "config", "chunks", doc! {});
    std::thread::spawn(move || {
        let mut worker = store.attach_worker().unwrap();
        let failure: Result<()> = store.transaction(&mut worker, |tx| {
            let mut map = chunk::ChunkMap::load(tx, ns, false)?;
            tx.split_chunk(&mut map, 0, doc! {"x":5})?;
            let key = doc! {"x":1,"y":1};
            tx.refine(&collection::Refine {
                ns,
                key: &key,
                enforce: true,
            })?;
            let after = chunk::ChunkMap::load(tx, ns, false)?;
            assert_eq!(after.key()?, &key);
            assert_eq!(after.chunks.len(), 3);
            Err(Error::bad_value("injected abort after metadata edits"))
        });
        assert_eq!(failure.unwrap_err().code, 2);
    })
    .join()
    .unwrap();
    assert_eq!(original, version(&mut router, ns));
    assert_eq!(rows, first_batch(&mut router, "config", "chunks", doc! {}));
    ok(
        &mut router,
        doc! {"refineCollectionShardKey":ns,"key":{"x":1,"y":1}},
    );
    let refined = version(&mut router, ns);
    assert_ne!(refined.get("versionEpoch"), original.get("versionEpoch"));
    assert_eq!(
        refined.get_timestamp("version"),
        Ok(bson::Timestamp {
            time: 1,
            increment: 4
        })
    );
    let ranges = refined.get_array("chunks").unwrap();
    assert_eq!(
        ranges[0].as_array().unwrap()[1],
        Bson::Document(doc! {"x":10,"y":Bson::MinKey})
    );
    assert_eq!(
        ranges[1].as_array().unwrap()[1],
        Bson::Document(doc! {"x":Bson::MaxKey,"y":Bson::MaxKey})
    );
}

fn balance(store: &Arc<Store>) {
    let store = store.clone();
    std::thread::spawn(move || {
        let mut worker = store.attach_worker().unwrap();
        let node = store.replica.get().unwrap();
        node.balancer.round(&store, &mut worker, node).unwrap()
    })
    .join()
    .unwrap()
}

#[test]
fn placement_waits_for_balancer_start_and_last_backup_unlock() {
    let store = Store::in_memory_config().unwrap();
    let mut router = context(store.clone(), true);
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    ok(&mut router, doc! {"balancerStop":1});
    let ns = "shop.stock";
    ok(&mut router, doc! {"shardCollection":ns,"key":{"x":1}});
    ok(&mut router, doc! {"addShardToZone":"config","zone":"west"});
    for i in [1, 2] {
        ok(
            &mut router,
            doc! {"updateZoneKeyRange":ns,"min":{"x":i},"max":{"x":i+1},"zone":"west"},
        );
    }
    let before = version(&mut router, ns);
    code(
        &mut router,
        doc! {"removeShardFromZone":"config","zone":"west"},
        163,
    );
    code(
        &mut router,
        doc! {"updateZoneKeyRange":ns,"min":{"x":1},"max":{"x":3},"zone":"west"},
        178,
    );
    assert_eq!(
        first_batch(&mut router, "config", "tags", doc! {"ns":ns}).len(),
        2
    );
    assert_eq!(
        ok(&mut router, doc! {"balancerCollectionStatus":ns}).get_str("firstComplianceViolation"),
        Ok("zoneViolation")
    );
    balance(&store);
    assert_eq!(version(&mut router, ns), before);
    ok(&mut router, doc! {"balancerStart":1});
    router.endpoint = Endpoint::Member;
    for _ in 0..2 {
        ok(&mut router, doc! {"fsync":1,"lock":true});
    }
    for _ in 0..2 {
        balance(&store);
        router.endpoint = Endpoint::FirstRouter;
        assert_eq!(version(&mut router, ns), before);
        router.endpoint = Endpoint::Member;
        ok(&mut router, doc! {"fsyncUnlock":1});
    }
    router.endpoint = Endpoint::FirstRouter;
    balance(&store);
    let after = version(&mut router, ns);
    assert_eq!(after.get_timestamp("version").unwrap().increment, 4);
    assert_eq!(after.get_array("chunks").unwrap().len(), 4);
    assert_eq!(
        ok(&mut router, doc! {"balancerCollectionStatus":ns}).get_bool("balancerCompliant"),
        Ok(true)
    );
    balance(&store);
    assert_eq!(version(&mut router, ns), after);
}

#[test]
fn defragmentation_merges_past_target_size_but_respects_zone_edges_and_cancellation() {
    let store = Store::in_memory_config().unwrap();
    let mut router = context(store.clone(), true);
    ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
    let ns = "shop.readings";
    ok(&mut router, doc! {"shardCollection":ns,"key":{"x":1}});
    ok(&mut router, doc! {"addShardToZone":"config","zone":"west"});
    ok(
        &mut router,
        doc! {"updateZoneKeyRange":ns,"min":{"x":2},"max":{"x":4},"zone":"west"},
    );
    let payload = "a".repeat(530_000);
    ok(
        &mut router,
        doc! {"insert":"readings","documents":[{"_id":1,"x":0,"s":&payload},{"_id":2,"x":1,"s":&payload}],"$db":"shop"},
    );
    for i in 1..=4 {
        ok(&mut router, doc! {"split":ns,"middle":{"x":i}});
    }
    let configure = doc! {"configureCollectionBalancing":ns,"chunkSize":1,"defragmentCollection":true,"enableAutoMerger":false};
    ok(&mut router, configure.clone());
    let before = version(&mut router, ns);
    ok(
        &mut router,
        doc! {"configureCollectionBalancing":ns,"defragmentCollection":false},
    );
    balance(&store);
    assert_eq!(version(&mut router, ns), before);
    ok(&mut router, configure);
    balance(&store);
    let current = version(&mut router, ns);
    let ranges = current.get_array("chunks").unwrap();
    assert_eq!(ranges.len(), 3);
    for (i, bound) in [2, 4].iter().enumerate() {
        assert_eq!(
            ranges[i].as_array().unwrap()[1],
            Bson::Document(doc! {"x":*bound})
        );
    }
    assert_eq!(
        ok(&mut router, doc! {"balancerCollectionStatus":ns}).get_bool("balancerCompliant"),
        Ok(true)
    );
    assert_eq!(
        first_batch(&mut router, "shop", "readings", doc! {}).len(),
        2
    );
}

#[test]
fn failed_zone_presplit_preserves_ranges_and_index_catalog() {
    let mut router = config_shard();
    let ns = "shop.buckets";
    ok(&mut router, doc! {"addShardToZone":"config","zone":"west"});
    ok(
        &mut router,
        doc! {"updateZoneKeyRange":ns,"min":{"x":Bson::MinKey},"max":{"x":5},"zone":"west"},
    );
    let tags = first_batch(&mut router, "config", "tags", doc! {"ns":ns});
    for key in [doc! {"y":1}, doc! {"x":"hashed"}] {
        code(&mut router, doc! {"shardCollection":ns,"key":key}, 72);
        assert_eq!(
            tags,
            first_batch(&mut router, "config", "tags", doc! {"ns":ns})
        );
        assert!(first_batch(&mut router, "config", "collections", doc! {"_id":ns}).is_empty());
        code(&mut router, doc! {"listIndexes":"buckets","$db":"shop"}, 26);
    }
    ok(&mut router, doc! {"shardCollection":ns,"key":{"x":1}});
    assert_eq!(
        version(&mut router, ns).get_array("chunks").unwrap().len(),
        2
    );
    ok(&mut router, doc! {"drop":"buckets","$db":"shop"});
    assert!(first_batch(&mut router, "config", "tags", doc! {"ns":ns}).is_empty());
    ok(
        &mut router,
        doc! {"removeShardFromZone":"config","zone":"west"},
    );
}

#[test]
fn same_owner_moves_validate_bounds_and_never_rewrite_chunks() {
    let mut router = config_shard();
    let ns = "shop.shipments";
    ok(
        &mut router,
        doc! {"shardCollection":ns,"key":{"region":1,"x":"hashed"}},
    );
    let mid = doc! {"region":"west","x":Bson::MinKey};
    ok(&mut router, doc! {"split":ns,"middle":&mid});
    let previous = first_batch(&mut router, "config", "chunks", doc! {});
    let find = doc! {"region":"west","x":{"$eq":1}};
    ok(&mut router, doc! {"moveChunk":ns,"to":"config","find":find});
    ok(
        &mut router,
        doc! {"movechunk":ns,"to":"config","bounds":[&mid,{"region":Bson::MaxKey,"x":Bson::MaxKey}]},
    );
    code(
        &mut router,
        doc! {"moveChunk":ns,"to":"config","find":{"region":"west"}},
        656450,
    );
    code(
        &mut router,
        doc! {"moveChunk":ns,"to":"config","bounds":[&mid,{}]},
        656451,
    );
    code(
        &mut router,
        doc! {"moveChunk":ns,"to":"config","bounds":[&mid,&mid]},
        656452,
    );
    code(
        &mut router,
        doc! {"moveChunk":ns,"to":"elsewhere","find":{}},
        70,
    );
    ok(
        &mut router,
        doc! {"moveRange":ns,"toShard":"config","min":&mid},
    );
    code(
        &mut router,
        doc! {"moveRange":ns,"toShard":"config","min":&mid,"writeConcern":{"w":2}},
        100,
    );
    code(
        &mut router,
        doc! {"moveCollection":ns,"toShard":"config"},
        20,
    );
    code(&mut router, doc! {"removeShard":"config"}, 20);
    code(&mut router, doc! {"removeShard":"missing"}, 70);
    assert_eq!(
        previous,
        first_batch(&mut router, "config", "chunks", doc! {})
    );
    assert_eq!(
        first_batch(&mut router, "config", "shards", doc! {}).len(),
        1
    );
}

fn tick_replacement(store: &Arc<Store>) {
    let store = store.clone();
    std::thread::spawn(move || {
        let mut worker = store.attach_worker().unwrap();
        store
            .replica
            .get()
            .unwrap()
            .replacements
            .tick(&store, &mut worker)
            .unwrap()
    })
    .join()
    .unwrap()
}

#[test]
fn pending_unshard_survives_restart_and_preserves_writes_indexes_and_identity() {
    let dir = tempfile::tempdir().unwrap();
    let ns = "shop.orders";
    let before = {
        let store = Store::open_config_server(dir.path(), "cfg").unwrap();
        let mut router = context(store.clone(), true);
        ok(&mut router, doc! {"transitionFromDedicatedConfigServer":1});
        ok(&mut router, doc! {"shardCollection":ns,"key":{"x":1}});
        ok(
            &mut router,
            doc! {"insert":"orders","documents":[{"_id":1,"x":1}],"$db":"shop"},
        );
        let original = first_batch(&mut router, "config", "collections", doc! {"_id":ns})
            .pop()
            .unwrap();
        let pending = std::thread::spawn(move || {
            let mut worker = store.attach_worker().unwrap();
            let record = store
                .transaction(&mut worker, |tx| {
                    let row = tx.routing_entry("shop", "orders")?.unwrap();
                    let replacement::Admission::Pending(request) =
                        tx.begin_unshard(row, Document::new(), 0)?
                    else {
                        panic!("missing request")
                    };
                    Ok(request)
                })
                .unwrap();
            // Inject a transaction abort after replacing the physical UUID,
            // catalog row and all chunks. The persisted request must remain.
            let failure: Result<()> = store.transaction(&mut worker, |tx| {
                tx.finish_replacement(&record)?;
                Err(Error::bad_value(
                    "rollback after installing unsharded placement",
                ))
            });
            assert_eq!(failure.unwrap_err().code, 2);
            record
        })
        .join()
        .unwrap();
        let row = first_batch(&mut router, "config", "collections", doc! {"_id":ns})
            .pop()
            .unwrap();
        assert_eq!(original["uuid"], row["uuid"]);
        assert_eq!(row["reshardingFields"]["uuid"], pending["_id"]);
        ok(&mut router, doc! {"split":ns,"middle":{"x":1}});
        code(
            &mut router,
            doc! {"createIndexes":"orders","indexes":[{"name":"z_1","key":{"z":1}}],"$db":"shop"},
            338,
        );
        code(&mut router, doc! {"drop":"orders","$db":"shop"}, 117);
        let denied = ok(
            &mut router,
            doc! {"delete":"reshardingOperations","deletes":[{"q":{},"limit":0}],"$db":"config"},
        );
        assert_eq!(denied.get_i32("n"), Ok(0));
        assert_eq!(
            denied.get_array("writeErrors").unwrap()[0]
                .as_document()
                .unwrap()
                .get_i32("code"),
            Ok(20)
        );
        assert_eq!(
            first_batch(&mut router, "config", "reshardingOperations", doc! {}),
            vec![Bson::Document(pending.clone())]
        );
        ok(
            &mut router,
            doc! {"insert":"orders","documents":[{"_id":2,"x":2}],"$db":"shop"},
        );
        pending
    };
    let store = Store::open_config_server(dir.path(), "cfg").unwrap();
    let mut router = context(store.clone(), false);
    tick_replacement(&store);
    tick_replacement(&store);
    let now = first_batch(&mut router, "config", "collections", doc! {"_id":ns})
        .pop()
        .unwrap();
    assert_eq!(now["uuid"], before["_id"]);
    assert_eq!(now["unsplittable"], Bson::Boolean(true));
    assert!(now.as_document().unwrap().get("reshardingFields").is_none());
    assert!(first_batch(&mut router, "config", "reshardingOperations", doc! {}).is_empty());
    assert!(first_batch(
        &mut router,
        "config",
        "chunks",
        doc! {"uuid":&before["sourceUUID"]}
    )
    .is_empty());
    assert_eq!(first_batch(&mut router, "shop", "orders", doc! {}).len(), 2);
    let list = ok(&mut router, doc! {"listIndexes":"orders","$db":"shop"});
    assert_eq!(list["cursor"]["firstBatch"].as_array().unwrap().len(), 2);
    let stats = ok(&mut router, doc! {"collStats":"orders","$db":"shop"});
    assert_eq!(stats.get_bool("sharded"), Ok(false));
    code(&mut router, doc! {"split":ns,"middle":{"_id":1}}, 118);
    ok(&mut router, doc! {"unshardCollection":ns});
    ok(&mut router, doc! {"shardCollection":ns,"key":{"x":1}});
    let again = first_batch(&mut router, "config", "collections", doc! {"_id":ns})
        .pop()
        .unwrap();
    assert_eq!(again["uuid"], now["uuid"]);
    assert!(again.as_document().unwrap().get("unsplittable").is_none());
    assert_eq!(
        version(&mut router, ns)
            .get_timestamp("version")
            .unwrap()
            .increment,
        0
    );
}

#[test]
fn placement_controls_require_the_correct_active_request() {
    let mut router = config_shard();
    let ns = "shop.events";
    code(&mut router, doc! {"unshardCollection":ns}, 26);
    ok(&mut router, doc! {"shardCollection":ns,"key":{"x":1}});
    for name in [
        "commitReshardCollection",
        "abortReshardCollection",
        "abortMoveCollection",
        "abortUnshardCollection",
    ] {
        let mut cmd = Document::new();
        cmd.insert(name, ns);
        code(&mut router, cmd, 339);
    }
    ok(&mut router, doc! {"cleanupReshardCollection":ns});
    code(
        &mut router,
        doc! {"unshardCollection":ns,"toShard":"no"},
        70,
    );
    ok(&mut router, doc! {"addShardToZone":"config","zone":"west"});
    ok(
        &mut router,
        doc! {"updateZoneKeyRange":ns,"min":{"x":1},"max":{"x":2},"zone":"west"},
    );
    let before = version(&mut router, ns);
    code(&mut router, doc! {"unshardCollection":ns}, 16634);
    let after = version(&mut router, ns);
    assert_eq!(before["chunks"], after["chunks"]);
    assert_eq!(before["versionEpoch"], after["versionEpoch"]);
    assert_eq!(after.get_timestamp("version").unwrap().increment, 2);
    assert!(first_batch(&mut router, "config", "reshardingOperations", doc! {}).is_empty());
}
