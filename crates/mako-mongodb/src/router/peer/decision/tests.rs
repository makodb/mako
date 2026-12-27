use super::*;
use crate::{
    document::{Context, Engine},
    session::Id,
    startup::Startup,
};
use std::sync::Arc;

fn coordinator(store: &Arc<Store>, fresh: bool) -> Result<Arc<Engine>> {
    let startup = Startup::parse(
        "server --dbpath unused --replSet cfg --makoRouter 127.0.0.1:27018 --makoShard data/localhost:27019"
        .split_whitespace().map(String::from).collect()
    ).unwrap().unwrap();
    let engine = Engine::for_listener(store.clone(), startup, "127.0.0.1:27017".parse().unwrap())?;
    if fresh {
        let mut ctx = Context::new(engine.clone())?;
        let reply = ctx.execute(
            &doc! {"replSetInitiate":{"_id":"cfg", "configsvr":true,
            "members":[{"_id":0,"host":"localhost:27017"}]}, "$db":"admin"},
            1,
        );
        assert_eq!(reply.get_f64("ok"), Ok(1.0), "{reply:?}");
    }
    Ok(engine)
}

#[test]
fn coordinator_restart_distinguishes_a_lost_vote_from_a_durable_commit() -> Result<()> {
    for committed in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let ticket = Ticket::new(
            Attempt {
                id: &Id::new(),
                number: 91,
                term: 1,
            },
            "cfg/localhost:27017".into(),
            "data/localhost:27019".into(),
        );
        {
            let store = Store::open_config_server(directory.path(), "cfg")?;
            let _engine = coordinator(&store, true)?;
            let mut worker = store.attach_worker()?;
            let node = store.replica.get().unwrap();
            let peer = node.shard_peer.as_ref().unwrap();
            let mut member = Member {
                node,
                peer,
                store: &store,
                worker: &mut worker,
            };
            store.transaction(member.worker, |tx| tx.begin_decision(&ticket))?;
            *peer.decisions.active.lock().unwrap() = Some(ticket.clone());
            assert_eq!(member.status(&ticket)?, "preparing");
            if committed {
                store.transaction(member.worker, |tx| tx.commit_decision(&ticket))?;
                assert_eq!(member.status(&ticket)?, "committed");
            }
            store.sync_decision()?;
        }
        let store = Store::open_config_server(directory.path(), "cfg")?;
        let _engine = coordinator(&store, false)?;
        let node = store.replica.get().unwrap();
        let mut worker = store.attach_worker()?;
        let peer = node.shard_peer.as_ref().unwrap();
        let mut member = Member {
            node,
            peer,
            store: &store,
            worker: &mut worker,
        };
        assert_eq!(member.status(&ticket)?, decision(committed));
        let mut stale = ticket.clone();
        stale.number -= 1;
        assert!(member.status(&stale).is_err());
        stale.data = "data/localhost:27020".into();
        assert!(member.validate(&stale).is_err());
        store.transaction(member.worker, |tx| tx.forget_decision(&ticket, committed))?;
        assert!(member.status(&ticket).is_err());
    }
    Ok(())
}

#[test]
fn coordination_messages_reject_extra_data_or_a_claimed_outcome() {
    let ticket = Ticket::new(
        Attempt {
            id: &Id::new(),
            number: 4,
            term: 1,
        },
        "cfg/localhost:27017".into(),
        "data/localhost:27019".into(),
    );
    assert_eq!(Ticket::parse(&ticket.document()).unwrap(), ticket);
    for field in ["commit", "phase", "writes", "recoveryToken"] {
        let mut body = ticket.document();
        body.insert(field, true);
        assert!(Ticket::parse(&body).is_err());
    }
}
