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
