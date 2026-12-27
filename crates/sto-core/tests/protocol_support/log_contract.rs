//! The same contract assertions run with the isolated memory backend and the
//! native local/Raft adapters. This helper has no backend dependencies.
use sto_core::protocol::{
    contracts::CommitLog,
    journal::{self, Member, Outcome, Record, Transaction, TransactionId},
    write_reservations::{Claim, Mode, Scope},
};

pub fn check(log: &dyn CommitLog, durable: bool) {
    assert_eq!(log.durable(), durable);
    assert!(log.ready());
    assert!(log.entries().unwrap().is_empty());
    let transaction = Transaction {
        version: journal::VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: 17,
            attempt: 1,
        },
        commit_time: CommitTime::new(
            MakoTimestamp::new(50, 0, 1).unwrap(),
            DistributedTerm::new(0).unwrap(),
        ),
        durable,
        members: vec![Member {
            owner: 0,
            lease: 1,
            endpoints: vec!["owner-0".into()],
        }],
    };
    assert!(log.lookup(transaction.id).unwrap().is_none());
    log.apply(&Record::Begin(transaction.clone())).unwrap();
    let prepare = Record::Prepare {
        transaction: transaction.clone(),
        rows: vec![],
        receipt: None,
    };
    let prepared = log.apply(&prepare).unwrap();
    assert!(prepared.unresolved());
    assert_eq!(log.apply(&prepare).unwrap(), prepared);
    let mut changed = transaction.clone();
    changed.commit_time = CommitTime::new(
        changed.commit_time.timestamp(),
        DistributedTerm::new(changed.commit_time.term().get() + 1).unwrap(),
    );
    assert!(log.apply(&Record::Begin(changed)).is_err());
    let mut wrong_policy = transaction.clone();
    wrong_policy.id.attempt += 1;
    wrong_policy.durable = !durable;
    assert!(log.apply(&Record::Begin(wrong_policy)).is_err());
    let commit = Record::Decide {
        transaction: transaction.clone(),
        outcome: Outcome::Commit,
    };
    log.apply(&commit).unwrap();
    assert!(
        log.apply(&Record::Decide {
            transaction: transaction.clone(),
            outcome: Outcome::Abort
        })
        .is_err()
    );
    let complete = Record::Complete {
        transaction: transaction.clone(),
        outcome: Outcome::Commit,
    };
    let finished = log.apply(&complete).unwrap();
    assert!(!finished.unresolved());
    assert_eq!(log.apply(&complete).unwrap(), finished);
    assert!(
        log.apply(&Record::Complete {
            transaction: transaction.clone(),
            outcome: Outcome::Abort
        })
        .is_err()
    );
    assert_eq!(log.lookup(transaction.id).unwrap(), Some(finished.clone()));
    assert_eq!(log.entries().unwrap(), vec![finished]);

    // Claim-bearing empty prepares use the same production journal in all
    // three backends. No row mutation is needed to hold an explicit writer.
    let mut attempt = transaction.id.attempt;
    for (mode, exclusive, connections) in [
        (Mode::Shared, false, false),
        (Mode::Reserved, false, false),
        (Mode::Reserved, true, false),
        (Mode::Reserved, true, true),
    ] {
        for outcome in [Outcome::Commit, Outcome::Abort] {
            attempt += 1;
            let mut tx = transaction.clone();
            tx.id.attempt = attempt;
            log.apply(&Record::Begin(tx.clone())).unwrap();
            let writer = Claim {
                scope: Scope::new(1, b"db/".to_vec()).unwrap(),
                mode,
            };
            let prepare = if connections {
                Record::PrepareConnectionExclusive {
                    transaction: tx.clone(), rows: vec![], writer: writer.clone(),
                }
            } else if exclusive {
                Record::PrepareExclusive {
                    transaction: tx.clone(),
                    rows: vec![],
                    writer: writer.clone(),
                }
            } else {
                Record::PrepareWriter {
                    transaction: tx.clone(),
                    rows: vec![],
                    writer: writer.clone(),
                }
            };
            let saved = log.apply(&prepare).unwrap();
            assert!(saved.unresolved());
            assert_eq!(saved.participant.as_ref().unwrap().writer, Some(writer));
            assert_eq!(
                saved.participant.as_ref().unwrap().reader_exclusion,
                exclusive
            );
            assert_eq!(saved.participant.as_ref().unwrap().connection_exclusion, connections);
            assert_eq!(log.apply(&prepare).unwrap(), saved);
            assert!(
                log.apply(&Record::Prepare {
                    transaction: tx.clone(),
                    rows: vec![],
                    receipt: None
                })
                .is_err()
            );
            assert_eq!(log.lookup(tx.id).unwrap(), Some(saved));
            log.apply(&Record::Decide {
                transaction: tx.clone(),
                outcome,
            })
            .unwrap();
            let complete = Record::Complete {
                transaction: tx.clone(),
                outcome,
            };
            let finished = log.apply(&complete).unwrap();
            assert!(!finished.unresolved());
            assert_eq!(
                finished.participant.as_ref().unwrap().reader_exclusion,
                exclusive
            );
            assert_eq!(finished.participant.as_ref().unwrap().connection_exclusion, connections);
            assert_eq!(log.apply(&complete).unwrap(), finished);
            assert_eq!(log.lookup(tx.id).unwrap(), Some(finished));
        }
    }
    assert_eq!(log.entries().unwrap().len(), 9);
}

use sto_core::clock::distributed::CommitTime;

use sto_core::clock::MakoTimestamp;

use sto_core::clock::distributed::DistributedTerm;
