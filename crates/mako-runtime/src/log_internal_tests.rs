//! Exercise the native participant and the real log. The fault is between
//! application of a particular record and delivery to the waiting coordinator.
use super::*;
use crate::{
    migration::{CONTROL_LOG_ID, CONTROL_TABLE},
    migration_storage::commit_participant,
};
use journal::Outcome;
use std::{cell::RefCell, thread};

type Reply = Box<dyn FnMut(&Record) -> Result<()>>;
thread_local! {
    static REPLY: RefCell<Option<Reply>> = const { RefCell::new(None) };
}

pub(super) fn reply(record: &Record) -> Result<()> {
    REPLY.with_borrow_mut(|hook| hook.as_mut().map_or(Ok(()), |hook| hook(record)))
}

fn wait(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "internal transaction did not settle"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

struct Replica {
    log: Arc<ReplicatedLog>,
    store: Arc<Store>,
}

impl Drop for Replica {
    fn drop(&mut self) {
        self.store.shutdown();
        self.log.shutdown();
    }
}

fn replicas(root: &Path, count: u16) -> Vec<Replica> {
    let peers: Vec<_> = (1..=count)
        .map(|id| raft_host::Peer {
            id,
            address: mako_test_ports::address(),
            endpoint: mako_test_ports::address(),
        })
        .collect();
    peers
        .iter()
        .map(|peer| {
            let log = ReplicatedLog::new(Duration::from_secs(10)).unwrap();
            let rows = root.join(format!("rows-{}", peer.id));
            #[cfg(feature = "masstree-engine")]
            let db = mako_storage_masstree::database().unwrap();
            #[cfg(not(feature = "masstree-engine"))]
            let db = mako_storage_rocksdb::database(&rows, 0, true).unwrap();
            let backing = db
                .persistent()
                .unwrap_or_else(|| mako_storage_rocksdb::backing(&rows, 0, true).unwrap());
            let store = Store::with_engine(0, true, log.clone(), db).unwrap();
            *store.endpoint.write() = Some(peer.endpoint.clone());
            {
                let mut worker = store.database.worker().unwrap();
                store
                    .open(&mut worker, CONTROL_TABLE, CONTROL_LOG_ID)
                    .unwrap();
            }
            let config = raft_host::Config {
                node: peer.id,
                listen: peer.address.clone(),
                endpoint: peer.endpoint.clone(),
                group: 79,
                directory: root.join(format!("journal-{}", peer.id)),
                create: true,
                peers: peers.clone(),
                ..Default::default()
            };
            log.start_materialized(
                config,
                &store,
                startup::schema(),
                b"internal".to_vec(),
                backing,
                Default::default(),
            )
            .unwrap();
            Replica { log, store }
        })
        .collect()
}

fn id(attempt: u64) -> TransactionId {
    TransactionId {
        coordinator: 0,
        worker: u32::MAX - 1,
        incarnation: 7,
        attempt,
        token: [0; 2],
    }
}

fn write(
    store: &Arc<Store>,
    attempt: u64,
    hook: impl FnMut(&Record) -> Result<()> + 'static,
) -> Result<CommitTime> {
    let mut permit = store.log.admit()?;
    let mut worker = store.database.worker().unwrap();
    let mut participant = worker.begin_participant(0).unwrap();
    let table = store.table(CONTROL_TABLE).unwrap();
    participant
        .mutate(
            &table.tree,
            CONTROL_LOG_ID,
            mako_storage_api::Mutation::Put,
            b"head",
            &attempt.to_be_bytes(),
            false,
        )
        .unwrap();
    REPLY.set(Some(Box::new(hook)));
    let result = commit_participant(participant, store, 0, id(attempt), &mut *permit);
    REPLY.take();
    result
}

fn read(store: &Store) -> Option<Vec<u8>> {
    let mut worker = store.database.worker().unwrap();
    let mut tx = worker.begin_participant(0).unwrap();
    let value = tx
        .get(&store.table(CONTROL_TABLE).unwrap().tree, b"head")
        .unwrap();
    tx.lock().unwrap();
    tx.validate().unwrap();
    tx.finish(true).unwrap();
    value.value
}

#[test]
fn lost_decision_and_completion_replies_publish_once() {
    let root = tempfile::tempdir().unwrap();
    let group = replicas(root.path(), 1);
    let me = &group[0];
    wait(|| me.log.ready());
    for attempt in 1..=2 {
        let before = me.log.status().unwrap().applied.index;
        let time = write(&me.store, attempt, move |record| {
            if matches!(
                (attempt, record),
                (1, Record::Decide { .. }) | (2, Record::Complete { .. })
            ) {
                return Err(Error::new(ErrorCode::Unknown, "lost log reply"));
            }
            Ok(())
        })
        .unwrap();
        me.store.health().unwrap();
        let saved = me.log.lookup(id(attempt)).unwrap().unwrap();
        assert_eq!(saved.transaction.commit_time, time);
        assert_eq!(saved.decision, Some(Outcome::Commit));
        assert_eq!(saved.participant.unwrap().outcome, Some(Outcome::Commit));
        assert_eq!(me.log.status().unwrap().applied.index, before + 4);
        assert_eq!(read(&me.store), Some(attempt.to_be_bytes().to_vec()));
    }
}

#[test]
fn uncertain_registration_and_vote_get_definite_abort() {
    let root = tempfile::tempdir().unwrap();
    let group = replicas(root.path(), 1);
    let me = &group[0];
    wait(|| me.log.ready());
    for attempt in 1..=2 {
        let before = me.log.status().unwrap().applied.index;
        let failure = write(&me.store, attempt, move |record| {
            if matches!(
                (attempt, record),
                (1, Record::Begin(_) | Record::Decide { .. })
                    | (2, Record::Prepare { .. } | Record::Complete { .. })
            ) {
                return Err(Error::new(ErrorCode::Unknown, "lost log reply"));
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(failure.code, ErrorCode::Conflict);
        let saved = me.log.lookup(id(attempt)).unwrap().unwrap();
        assert_eq!(saved.decision, Some(Outcome::Abort));
        assert!(!saved.unresolved());
        // Registration alone needs just Decide. An actual vote also needs
        // Complete. Losing the reply to the resolution must not append it twice.
        let records = if attempt == 1 { 2 } else { 4 };
        assert_eq!(me.log.status().unwrap().applied.index, before + records);
        assert_eq!(read(&me.store), None);
    }
    write(&me.store, 3, |_| Ok(())).unwrap();
    assert_eq!(read(&me.store), Some(3_u64.to_be_bytes().to_vec()));
}

fn transfer(old: &Replica, new: &Replica) {
    let old_term = old.log.status().unwrap().term;
    old.store
        .raft
        .get()
        .unwrap()
        .step_down(old_term, Instant::now() + Duration::from_secs(60))
        .unwrap();
    let successor = new.store.raft.get().unwrap();
    successor.defer_election(Instant::now(), false).unwrap();
    successor.campaign().unwrap();
    wait(|| successor.leader_term().is_some_and(|term| term > old_term) && new.log.admit().is_ok());
}

fn voters(group: &[Replica]) -> (&Replica, &Replica) {
    wait(|| {
        group
            .iter()
            .any(|r| r.log.status().unwrap().is_leader && r.log.ready())
    });
    let (leader, old) = group
        .iter()
        .enumerate()
        .find(|(_, r)| r.log.status().unwrap().is_leader)
        .unwrap();
    let new = &group[(leader + 1) % 3];
    for (index, replica) in group.iter().enumerate() {
        if index != leader {
            replica
                .store
                .raft
                .get()
                .unwrap()
                .defer_election(Instant::now() + Duration::from_secs(60), false)
                .unwrap();
        }
    }
    (old, new)
}

// Hold the old worker between a real log effect and delivery of its reply.
// The successor must recover and replicate the terminal record while that
// worker still owns the native locks. The old worker alone publishes locally.
fn lost_authority(commit: bool, successor_write: bool) {
    let root = tempfile::tempdir().unwrap();
    let group = replicas(root.path(), 3);
    let (old, new) = voters(&group);
    let (send, reached) = mpsc::sync_channel(1);
    let (resume, reply) = mpsc::sync_channel(1);
    let store = old.store.clone();
    let writer = thread::spawn(move || {
        write(&store, 1, move |record| {
            if matches!(
                (commit, record),
                (false, Record::Prepare { .. }) | (true, Record::Decide { .. })
            ) {
                send.send(()).unwrap();
                reply.recv_timeout(Duration::from_secs(30)).unwrap();
                return Err(Error::new(ErrorCode::Unknown, "lost log reply"));
            }
            Ok(())
        })
    });
    reached.recv_timeout(Duration::from_secs(20)).unwrap();
    let cut = old.log.status().unwrap().applied;
    wait(|| {
        group
            .iter()
            .all(|r| r.log.status().unwrap().applied.index >= cut.index)
    });
    transfer(old, new);
    crate::receiver::ParticipantService::for_store(
        &new.store,
        Arc::new(crate::rpc::Network::default()),
    )
    .unwrap()
    .recover()
    .unwrap();
    let expected = if commit {
        Outcome::Commit
    } else {
        Outcome::Abort
    };
    let state = &old.log.binding.get().unwrap().state;
    wait(|| {
        state
            .transaction(id(1))
            .unwrap()
            .and_then(|e| e.participant)
            .and_then(|p| p.outcome)
            == Some(expected)
    });
    assert!(!old.log.ready());
    old.store.health().unwrap();
    let saved = new.log.lookup(id(1)).unwrap().unwrap();
    assert_eq!(saved.decision, Some(expected));

    // The successor can commit a later change to the very same key before
    // our worker has heard about the first. Replay must not overtake it.
    if successor_write {
        let time = write(&new.store, 2, |_| Ok(())).unwrap();
        let cut = new.log.status().unwrap().applied;
        wait(|| {
            old.log.status().unwrap().committed.index >= cut.index
                && state
                    .transaction(id(2))
                    .unwrap()
                    .is_some_and(|e| e.decision == Some(Outcome::Commit))
        });
        let later = state.transaction(id(2)).unwrap().unwrap();
        assert_eq!(later.transaction.commit_time, time);
        assert!(later.unresolved());
        assert!(!old.log.ready());
    }
    let through = new.log.status().unwrap().applied;
    resume.send(()).unwrap();
    wait(|| writer.is_finished());
    let result = writer.join().unwrap();
    if commit {
        assert_eq!(result.unwrap(), saved.transaction.commit_time);
    } else {
        assert_eq!(result.unwrap_err().code, ErrorCode::Conflict);
    }
    wait(|| old.log.ready() && old.log.status().unwrap().applied.index >= through.index);
    let last = if successor_write { 2_u64 } else { 1 };
    assert_eq!(
        read(&old.store),
        commit.then(|| last.to_be_bytes().to_vec())
    );
    transfer(new, old);
    write(&old.store, last + 1, |_| Ok(())).unwrap();
    assert_eq!(read(&old.store), Some((last + 1).to_be_bytes().to_vec()));
}

#[test]
fn successor_aborts_undecided_internal_vote() {
    lost_authority(false, false);
}

#[test]
fn successor_completes_saved_internal_commit() {
    lost_authority(true, false);
}

#[test]
fn successor_update_cannot_overtake_the_retained_workers_install() {
    lost_authority(true, true);
}

// Leader confirmation checks readiness after a quorum barrier. A disk
// operation holding the application gate must not consume its RPC budget.
fn ready_during_flush(replica: &Replica) -> bool {
    let gate = replica.log.binding.get().unwrap().state.gate.lock();
    thread::scope(|scope| {
        let (send, receive) = mpsc::channel();
        scope.spawn(move || send.send(replica.log.ready()).unwrap());
        let result = receive.recv_timeout(Duration::from_secs(1));
        drop(gate);
        result.expect("readiness waited for application I/O")
    })
}

#[test]
fn committed_completion_waits_for_application_before_admitting_reads() {
    let root = tempfile::tempdir().unwrap();
    let group = replicas(root.path(), 1);
    let me = &group[0];
    wait(|| me.log.ready());
    assert!(ready_during_flush(me));
    let reader = me.log.admit().unwrap();
    reader.check().unwrap();
    let binding = me.log.binding.get().unwrap();
    let host = me.store.raft.get().unwrap().clone();
    let before = host.status().applied.index;
    let (send, paused) = mpsc::sync_channel(1);
    let store = me.store.clone();
    let writer = thread::spawn(move || {
        write(&store, 1, move |record| {
            if matches!(record, Record::Decide { .. }) {
                send.send(host.pause_application(Duration::from_secs(10)).unwrap())
                    .unwrap();
            }
            Ok(())
        })
    });
    // Pause the application worker, not the leader's quorum or clock. Hold
    // through the real proposal timeout regardless of the machine's speed.
    let pause = paused.recv_timeout(Duration::from_secs(20)).unwrap();
    wait(|| {
        binding
            .state
            .internal
            .lock()
            .get(&id(1))
            .is_some_and(|w| w.resolving)
    });
    let status = me.log.status().unwrap();
    assert_eq!(status.committed.index, before + 4);
    assert_eq!(status.applied.index, before + 3);
    assert!(binding
        .state
        .transaction(id(1))
        .unwrap()
        .unwrap()
        .unresolved());
    assert!(!writer.is_finished());
    assert!(!me.log.ready());
    assert!(!ready_during_flush(me));
    assert_eq!(reader.check().unwrap_err().code, ErrorCode::Busy);
    drop(reader);
    assert!(matches!(
        binding.permit(status.term, None),
        Err(Error {
            code: ErrorCode::Busy,
            ..
        })
    ));
    me.store.health().unwrap();
    drop(pause);
    wait(|| writer.is_finished());
    let time = writer.join().unwrap().unwrap();
    assert_eq!(
        me.log
            .lookup(id(1))
            .unwrap()
            .unwrap()
            .transaction
            .commit_time,
        time
    );
    assert_eq!(me.log.status().unwrap().applied.index, before + 4);
    assert_eq!(read(&me.store), Some(1_u64.to_be_bytes().to_vec()));
}

#[cfg(feature = "test-hooks")]
#[test]
fn absent_begin_is_not_an_answer_until_its_proposal_is_displaced() {
    let root = tempfile::tempdir().unwrap();
    let group = replicas(root.path(), 3);
    let (old, new) = voters(&group);
    let state = &old.log.binding.get().unwrap().state;
    let first = old.log.status().unwrap().term;
    old.log.isolate_next_proposal();
    let store = old.store.clone();
    let writer =
        thread::spawn(move || write(&store, 1, |_| panic!("uncommitted Begin acknowledged")));
    wait(|| {
        state
            .internal
            .lock()
            .get(&id(1))
            .is_some_and(|w| w.resolving)
    });
    assert!(old.log.pending_bytes() > 0);
    assert!(state.transaction(id(1)).unwrap().is_none());
    assert!(!writer.is_finished());
    assert!(!old.log.ready());
    old.store.health().unwrap();

    let successor = new.store.raft.get().unwrap();
    successor.defer_election(Instant::now(), false).unwrap();
    successor.campaign().unwrap();
    wait(|| successor.leader_term().is_some_and(|term| term > first) && new.log.admit().is_ok());
    assert!(new.log.lookup(id(1)).unwrap().is_none());
    assert!(!writer.is_finished());
    old.store.raft.get().unwrap().set_isolated(false);
    wait(|| writer.is_finished());
    assert_eq!(
        writer.join().unwrap().unwrap_err().code,
        ErrorCode::Conflict
    );
    wait(|| old.log.ready());
    assert_eq!(old.log.pending_bytes(), 0);
    assert!(state.transaction(id(1)).unwrap().is_none());
    assert_eq!(read(&old.store), None);
    old.store.health().unwrap();
}

#[test]
fn reelected_owner_finishes_without_a_second_restore() {
    let root = tempfile::tempdir().unwrap();
    let group = replicas(root.path(), 1);
    let me = &group[0];
    wait(|| me.log.ready());
    let log = me.log.clone();
    let host = me.store.raft.get().unwrap().clone();
    let before = host.status();
    let time = write(&me.store, 1, move |record| {
        if matches!(record, Record::Decide { .. }) {
            host.step_down(before.term, Instant::now()).unwrap();
            host.campaign().unwrap();
            wait(|| {
                host.leader_term()
                    .is_some_and(|t| t > before.term && host.status().applied.term == t)
            });
            assert!(matches!(
                log.entries(),
                Err(Error {
                    code: ErrorCode::Busy,
                    ..
                })
            ));
            return Err(Error::new(ErrorCode::Unknown, "lost decision reply"));
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(
        me.log
            .lookup(id(1))
            .unwrap()
            .unwrap()
            .transaction
            .commit_time,
        time
    );
    assert_eq!(
        me.log.status().unwrap().applied.index,
        before.applied.index + 5
    );
    assert_eq!(read(&me.store), Some(1_u64.to_be_bytes().to_vec()));
}

#[test]
fn different_descriptor_in_the_journal_still_fences_the_shard() {
    let root = tempfile::tempdir().unwrap();
    let group = replicas(root.path(), 1);
    let me = &group[0];
    wait(|| me.log.ready());
    let state = me.log.binding.get().unwrap().state.clone();
    let error = write(&me.store, 1, move |record| {
        if matches!(record, Record::Decide { .. }) {
            // A coincident ID alone is insufficient evidence to install.
            state
                .index
                .lock()
                .transactions
                .get_mut(&id(1))
                .unwrap()
                .transaction
                .members[0]
                .lease += 1;
            return Err(Error::new(ErrorCode::Unknown, "lost decision reply"));
        }
        Ok(())
    })
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::Unknown);
    assert!(error.message.contains("descriptor"));
    assert!(me
        .store
        .health()
        .unwrap_err()
        .message
        .contains("requires recovery"));
    assert!(me.store.protect().is_err());
}
