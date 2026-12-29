use super::*;
use sto_core::{
    clock::MakoTimestamp,
    protocol::{
        contracts::CommitLog,
        journal::{self, Journal, Member, Outcome, Record, Transaction, TransactionId},
        sessions::{Kind as SessionKind, Limits, SessionKey, Sessions},
    },
};

struct Cluster {
    replicas: Vec<Option<Replica>>,
    root: tempfile::TempDir,
    peers: Vec<Peer>,
}

impl Cluster {
    fn new() -> Self {
        let mut group = Self {
            replicas: Vec::new(),
            root: tempfile::tempdir().unwrap(),
            peers: peers(3),
        };
        for i in 0..3 {
            group.replicas.push(Some(group.open(i, true)));
        }
        group
    }
    fn open(&self, i: usize, create: bool) -> Replica {
        let id = (i + 1) as u16;
        Replica::start(
            &self.root.path().join(format!("rows-{id}")),
            config(self.root.path(), id, &self.peers, create),
        )
    }
    fn elected(&self) -> usize {
        let current = || {
            self.replicas.iter().position(|r| {
                r.as_ref()
                    .is_some_and(|r| r.log.host().unwrap().status().is_leader)
            })
        };
        wait(|| current().is_some());
        current().unwrap()
    }
    fn leader(&self) -> &ReplicatedLog {
        &self.replicas[self.elected()].as_ref().unwrap().log
    }
    fn sessions(&self) -> &dyn Sessions {
        self.leader().sessions().unwrap()
    }
    fn compare(&self) {
        let wanted = self.leader().host().unwrap().status().applied;
        wait(|| {
            self.replicas
                .iter()
                .flatten()
                .all(|r| r.log.host().unwrap().status().applied == wanted)
        });
        let mut snapshots = self.replicas.iter().flatten().map(|r| {
            r.log.flush().unwrap();
            r.backing.metadata().unwrap()
        });
        let expected = snapshots.next().unwrap();
        for image in snapshots {
            assert_eq!(image, expected);
        }
    }
    fn rotate(&mut self) {
        self.compare();
        let old = self.elected();
        drop(self.replicas[old].take());
        assert_ne!(old, self.elected());
        self.replicas[old] = Some(self.open(old, false));
        self.compare();
    }
}

/// A transaction which some coordinator registers directly.
fn foreign(session: SessionKey) -> Transaction {
    Transaction {
        version: journal::VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: session.id,
            attempt: 1,
            token: session.token,
        },
        commit_time: CommitTime::new(
            MakoTimestamp::new(1234, 0, 1).unwrap(),
            DistributedTerm::new(0).unwrap(),
        ),
        durable: true,
        members: vec![Member {
            owner: 0,
            endpoints: vec!["local".into()],
            lease: 1,
        }],
    }
}

#[test]
fn every_session_transition_survives_leader_loss_restart_and_checkpoint() {
    let mut cluster = Cluster::new();
    let limits = Limits {
        window: 2,
        max_sessions: 2,
        ..Limits::default()
    };
    cluster.sessions().configure(limits).unwrap();
    cluster.rotate();
    assert_eq!(cluster.sessions().limits().unwrap(), limits);
    let lost = cluster.sessions().open(SessionKind::Client).unwrap();
    cluster.rotate();
    let session = cluster.sessions().open(SessionKind::Client).unwrap();
    assert!(session.id > lost.id);
    cluster.rotate();
    assert_eq!(
        cluster
            .sessions()
            .open(SessionKind::Client)
            .unwrap_err()
            .code,
        ErrorCode::SessionBusy
    );

    let tx = foreign(session);
    let records = [
        Record::Begin(tx.clone()),
        Record::Prepare {
            transaction: tx.clone(),
            rows: Vec::new(),
            receipt: None,
        },
        Record::Decide {
            transaction: tx.clone(),
            outcome: Outcome::Commit,
        },
        Record::Complete {
            transaction: tx.clone(),
            outcome: Outcome::Commit,
        },
    ];
    for (index, record) in records.iter().enumerate() {
        let saved = cluster.leader().apply(record).unwrap();
        if index == 1 {
            cluster.leader().checkpoint().unwrap();
        }
        cluster.rotate();
        assert_eq!(
            cluster.leader().lookup(tx.id).unwrap().as_ref(),
            Some(&saved)
        );
        assert_eq!(cluster.leader().apply(record).unwrap(), saved);
    }
    cluster.sessions().touch(session, 1).unwrap();
    cluster.rotate();
    assert_eq!(
        cluster.leader().lookup(tx.id).unwrap().unwrap().decision,
        Some(Outcome::Commit)
    );
    let mut next = tx.clone();
    next.id.attempt = 2;
    {
        let permit = cluster.leader().admit().unwrap();
        let _pin = cluster
            .sessions()
            .reserve(next.id, 1, SessionKind::Client, permit.authority().unwrap())
            .unwrap();
        cluster
            .leader()
            .apply(&Record::Begin(next.clone()))
            .unwrap();
    }
    cluster.rotate();
    for record in &records {
        assert_eq!(
            cluster.leader().apply(record).unwrap_err().code,
            ErrorCode::OldNumber
        );
    }
    assert_eq!(
        cluster.leader().lookup(tx.id).unwrap_err().code,
        ErrorCode::OldNumber
    );
    assert!(cluster.leader().lookup(next.id).unwrap().is_some());
    for record in [
        Record::Decide {
            transaction: next.clone(),
            outcome: Outcome::Abort,
        },
        Record::Complete {
            transaction: next.clone(),
            outcome: Outcome::Abort,
        },
    ] {
        cluster.leader().apply(&record).unwrap();
    }
    cluster
        .sessions()
        .configure(Limits {
            idle_ms: 1,
            ..limits
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(5));
    cluster.sessions().expire_idle().unwrap();
    cluster.rotate();
    assert_eq!(
        cluster.leader().lookup(next.id).unwrap_err().code,
        ErrorCode::SessionExpired
    );
    assert_eq!(
        cluster.leader().lookup(tx.id).unwrap_err().code,
        ErrorCode::SessionExpired
    );
    assert!(cluster.leader().entries().unwrap().is_empty());
    cluster.sessions().configure(limits).unwrap();
    assert!(cluster.sessions().open(SessionKind::Client).unwrap().id > session.id);
    cluster.compare();
}

/// Opening, expiring and answering hold nothing in memory that a new leader
/// could contradict. Only a transaction does.
#[cfg(feature = "test-hooks")]
#[test]
fn a_leader_which_is_replaced_during_session_work_stays_usable() {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Stop<'a>(&'a AtomicBool);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let cluster = Cluster::new();
    let session = cluster.sessions().open(SessionKind::Client).unwrap();
    // The order between the end of the old work and the first record of the
    // new leader is up to the scheduler, so try it several times.
    for attempt in 1..=5 {
        let old = cluster.elected();
        let log = &cluster.replicas[old].as_ref().unwrap().log;
        let host = log.host().unwrap();
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let stop = Stop(&done);
            // Many of these wait for a majority when the leader loses it.
            for _ in 0..64 {
                scope.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        if log.sessions().unwrap().touch(session, 1).is_err() {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    }
                });
            }
            std::thread::sleep(Duration::from_millis(100));
            host.set_isolated(true);
            let next = || {
                cluster.replicas.iter().enumerate().position(|(i, r)| {
                    let status = r.as_ref().unwrap().log.host().unwrap().status();
                    i != old && status.is_leader
                })
            };
            wait(|| next().is_some());
            let new = &cluster.replicas[next().unwrap()].as_ref().unwrap().log;
            let mut tx = foreign(session);
            tx.id.attempt = attempt;
            wait(|| new.apply(&Record::Begin(tx.clone())).is_ok());
            host.set_isolated(false);
            let applied = |log: &ReplicatedLog| log.host().unwrap().status().applied.index;
            wait(|| {
                log.health().unwrap();
                applied(log) >= applied(new)
            });
            drop(stop);
        });
        log.health().unwrap();
        cluster.compare();
    }
}
