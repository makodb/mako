use super::*;
use crate::{
    document::{Context, Engine},
    startup::Startup,
};
use std::sync::Arc;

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
    router.routed = true;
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
fn separate_listener_identity_and_catalog_visibility() {
    let mut router = context(Store::in_memory_config().unwrap(), true);
    router.routed = false;
    assert_eq!(
        ok(&mut router, doc! {"hello":1}).get_i32("configsvr"),
        Ok(2)
    );
    code(&mut router, doc! {"listShards":1}, 59);
    router.routed = true;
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
        ctx.routed = routed;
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
    ] {
        let args = format!("mako-mongodb --dbpath test {flags}");
        assert!(Startup::parse(args.split_whitespace().map(String::from).collect()).is_err());
    }
}
