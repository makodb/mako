//! The same contract assertions run with the isolated memory backend and the
//! native local/Raft adapters. This helper has no backend dependencies.
use sto_core::protocol::{
    contracts::CommitLog,
    journal::{self, Member, Outcome, Record, Transaction, TransactionId},
    redo::Row,
    wire::ErrorCode,
};

/// `vote` supplies the rows of a participant that stays locked during the
/// check. Persistent logs accept a first Prepare from such a participant only.
pub fn check(log: &dyn CommitLog, durable: bool, vote: &mut dyn FnMut(&Transaction) -> Vec<Row>) {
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
            token: [0; 2],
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
        rows: vote(&transaction),
        receipt: None,
    };
    let prepared = log.apply(&prepare).unwrap();
    assert!(prepared.unresolved());
    let p = prepared.participant.as_ref().unwrap();
    assert_eq!(p.rows.as_deref(), Some([].as_slice()));
    assert!(p.rows_digest.is_none());
    assert_eq!(log.apply(&prepare).unwrap(), prepared);
    let conflicting = Record::Prepare {
        transaction: transaction.clone(),
        rows: vec![Row {
            table: 1,
            key: vec![1],
            value: None,
            commit_time: transaction.commit_time,
        }],
        receipt: None,
    };
    assert_eq!(
        log.apply(&conflicting).unwrap_err().code,
        ErrorCode::Conflict
    );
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
    assert!(log
        .apply(&Record::Decide {
            transaction: transaction.clone(),
            outcome: Outcome::Abort
        })
        .is_err());
    let complete = Record::Complete {
        transaction: transaction.clone(),
        outcome: Outcome::Commit,
    };
    let finished = log.apply(&complete).unwrap();
    assert!(!finished.unresolved());
    let p = finished.participant.as_ref().unwrap();
    assert!(p.rows.is_none() && p.rows_digest.is_some());
    assert_eq!(log.apply(&prepare).unwrap(), finished);
    assert_eq!(
        log.apply(&conflicting).unwrap_err().code,
        ErrorCode::Conflict
    );
    assert_eq!(log.apply(&complete).unwrap(), finished);
    assert!(log
        .apply(&Record::Complete {
            transaction: transaction.clone(),
            outcome: Outcome::Abort
        })
        .is_err());
    assert_eq!(log.lookup(transaction.id).unwrap(), Some(finished.clone()));
    assert_eq!(log.entries().unwrap(), vec![finished]);
}

use sto_core::clock::distributed::CommitTime;

use sto_core::clock::MakoTimestamp;

use sto_core::clock::distributed::DistributedTerm;
