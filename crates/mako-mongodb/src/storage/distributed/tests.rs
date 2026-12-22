use super::*;
use crate::{
    document::{Context, Engine},
    startup::Startup,
};

fn ticket() -> Ticket {
    Ticket::new(
        Attempt {
            id: &Id::new(),
            number: 1,
            term: 1,
        },
        "cfg/localhost:27017".into(),
        "data/localhost:27019".into(),
    )
}

fn data(store: &Arc<Store>, initiate: bool) -> Result<Arc<Engine>> {
    let startup = Startup::parse(
        "server --dbpath unused --replSet data --shardsvr --makoConfig cfg/localhost:27017"
            .split_whitespace()
            .map(String::from)
            .collect(),
    )
    .unwrap()
    .unwrap();
    let engine = Engine::for_listener(store.clone(), startup, "127.0.0.1:27019".parse().unwrap())?;
    if initiate {
        let mut ctx = Context::new(engine.clone())?;
        let reply = ctx.execute(&doc! {"replSetInitiate":1,"$db":"admin"}, 1);
        assert_eq!(reply.get_f64("ok"), Ok(1.0), "{reply:?}");
    }
    Ok(engine)
}

fn pending(store: &Store, worker: &mut Worker) -> Result<Box<batch::Pending>> {
    store.transaction(worker, |tx| tx.insert("app", "c", &doc! {"_id":1}))?;
    let mut pending = store.begin_batch(worker)?;
    pending.number = Some(1);
    worker.attach_batch(pending);
    store.transaction(worker, |tx| {
        tx.insert("app", "c", &doc! {"_id":2,"v":"held"})
    })?;
    let mut pending = worker.take_batch();
    store.validate_batch(worker, &mut pending)?;
    Ok(pending)
}

fn visible(store: &Store, worker: &mut Worker) -> Result<bool> {
    store.read_transaction(worker, |tx| Ok(tx.get("app", "c", &2.into())?.is_some()))
}

#[test]
fn private_data_survives_restart_and_the_receipt_survives_a_lost_reply() -> Result<()> {
    for commit in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let key = ticket();
        {
            let store = Store::open(dir.path())?;
            let _engine = data(&store, true)?;
            let mut w = store.attach_worker()?;
            let p = pending(&store, &mut w)?;
            store.prepare_participant(&mut w, &key, &p)?;
            drop(p);
            assert!(!visible(&store, &mut w)?);
            assert!(store.document_claims.lock().unwrap().is_empty());
            assert_eq!(
                store
                    .transaction(&mut w, |tx| tx.insert("app", "c", &doc! {"_id":3}))
                    .unwrap_err()
                    .code,
                117
            );
        }
        {
            let store = Store::open(dir.path())?;
            let _engine = data(&store, false)?;
            let mut w = store.attach_worker()?;
            assert!(!visible(&store, &mut w)?);
            assert_eq!(
                store.read_transaction(&mut w, |tx| tx.prepared_transaction())?,
                Some(key.clone())
            );
            assert!(store
                .transaction(&mut w, |tx| tx.finish_participant(&ticket(), commit, 1))
                .is_err());
            let rollback: Result<()> = store.transaction(&mut w, |tx| {
                tx.finish_participant(&key, commit, 1)?;
                Err(busy())
            });
            assert!(rollback.is_err());
            assert!(!visible(&store, &mut w)?);
            store.transaction(&mut w, |tx| tx.finish_participant(&key, commit, 1))?;
            store.sync_decision()?;
        }
        let store = Store::open(dir.path())?;
        let _engine = data(&store, false)?;
        let mut w = store.attach_worker()?;
        store.transaction(&mut w, |tx| tx.finish_participant(&key, commit, 1))?;
        assert!(store
            .transaction(&mut w, |tx| tx.finish_participant(&key, !commit, 1))
            .is_err());
        assert_eq!(visible(&store, &mut w)?, commit);
        store.read_transaction(&mut w, |tx| {
            assert!(tx.prepared_transaction()?.is_none());
            assert_eq!(tx.last_transaction(&key.id)?, commit.then_some((1, true)));
            assert!(tx.get("app", "c", &3.into())?.is_none());
            Ok(())
        })?;
        store.transaction(&mut w, |tx| tx.insert("app", "c", &doc! {"_id":3}))?;
    }
    Ok(())
}

#[test]
fn local_publication_and_decision_share_a_storage_boundary() -> Result<()> {
    for commit in [true, false] {
        let key = ticket();
        let dir = tempfile::tempdir().unwrap();
        {
            let store = Store::open(dir.path())?;
            let mut w = store.attach_worker()?;
            let batch = pending(&store, &mut w)?;
            store.transaction(&mut w, |tx| tx.begin_decision(&key))?;
            assert!(store
                .transaction(&mut w, |tx| tx.begin_decision(&ticket()))
                .is_err());
            let result = store.commit_batch(&mut w, batch, |tx| {
                tx.commit_decision(&key)?;
                if commit {
                    Ok(())
                } else {
                    Err(busy())
                }
            });
            assert_eq!(result.is_ok(), commit);
            store.sync_decision()?;
        }
        let store = Store::open(dir.path())?;
        let mut w = store.attach_worker()?;
        assert_eq!(visible(&store, &mut w)?, commit);
        assert_eq!(
            store.read_transaction(&mut w, |tx| tx.coordinator())?,
            Some((key.clone(), commit))
        );
        assert!(store
            .transaction(&mut w, |tx| tx.forget_decision(&key, !commit))
            .is_err());
        assert!(store
            .transaction(&mut w, |tx| tx.forget_decision(&ticket(), commit))
            .is_err());
        store.transaction(&mut w, |tx| tx.forget_decision(&key, commit))?;
        assert_eq!(store.read_transaction(&mut w, |tx| tx.coordinator())?, None);
    }
    Ok(())
}

#[test]
fn a_missing_or_stale_prepare_cannot_publish_any_delta() -> Result<()> {
    let store = Store::in_memory()?;
    let _engine = data(&store, true)?;
    let mut w = store.attach_worker()?;
    let key = ticket();
    assert!(store
        .transaction(&mut w, |tx| tx.finish_participant(&key, true, 1))
        .is_err());
    let mut p = pending(&store, &mut w)?;
    p.number = Some(2);
    assert!(store.prepare_participant(&mut w, &key, &p).is_err());
    p.number = Some(key.number);
    store.transaction(&mut w, |tx| tx.drop_collection("app", "c"))?;
    assert!(store.prepare_participant(&mut w, &key, &p).is_err());
    assert!(store
        .read_transaction(&mut w, |tx| tx.prepared_transaction())?
        .is_none());
    Ok(())
}
