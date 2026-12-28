#[path = "protocol_support/log_contract.rs"]
mod log_contract;
use sto_core::protocol::{contracts::CommitLog, journal::MemoryLog};

#[test]
fn memory_log_obeys_the_common_contract_without_restart_durability() {
    let log: Box<dyn CommitLog> = Box::new(MemoryLog::new(0));
    log_contract::check(&*log, false);
    drop(log);
    let fresh: Box<dyn CommitLog> = Box::new(MemoryLog::new(0));
    assert!(!fresh.durable());
    assert!(fresh.entries().unwrap().is_empty());
}

#[test]
fn volatile_sessions_accept_reordered_numbers_but_never_skip_a_running_or_prepared_one() {
    use sto_core::{
        clock::{
            distributed::{CommitTime, DistributedTerm},
            MakoTimestamp,
        },
        protocol::{
            journal::{self, Journal, Member, Outcome, Record, Transaction, TransactionId},
            sessions::{Kind, Limits},
            wire::ErrorCode,
        },
    };

    let log = MemoryLog::for_database(0, true);
    let sessions = log.sessions().unwrap();
    for bad in [
        Limits {
            idle_ms: 0,
            ..Limits::default()
        },
        Limits {
            window: 0,
            ..Limits::default()
        },
        Limits {
            window: Limits::MAX_WINDOW + 1,
            ..Limits::default()
        },
        Limits {
            max_sessions: 0,
            ..Limits::default()
        },
    ] {
        assert_eq!(
            sessions.configure(bad).unwrap_err().code,
            ErrorCode::Invalid
        );
        assert_eq!(sessions.limits().unwrap(), Limits::default());
    }
    sessions
        .configure(Limits {
            window: 2,
            ..Limits::default()
        })
        .unwrap();
    let id = sessions.open(Kind::Client).unwrap();
    let tx = |n| Transaction {
        version: journal::VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: n as u32,
            incarnation: id,
            attempt: n,
        },
        commit_time: CommitTime::new(
            MakoTimestamp::new(n, 0, 1).unwrap(),
            DistributedTerm::new(0).unwrap(),
        ),
        durable: false,
        members: vec![Member {
            owner: 0,
            lease: 1,
            endpoints: vec!["local".into()],
        }],
    };
    let reserve = |n, ack| sessions.reserve(tx(n).id, ack, Kind::Client, 0);
    let first = reserve(1, 0).unwrap();
    let second = reserve(2, 0).unwrap();
    let begin = |n| log.apply(&Record::Begin(tx(n))).unwrap();
    let prepare = |n| {
        log.apply(&Record::Prepare {
            transaction: tx(n),
            rows: vec![],
            receipt: None,
        })
        .unwrap()
    };
    let finish = |n| {
        log.apply(&Record::Decide {
            transaction: tx(n),
            outcome: Outcome::Commit,
        })
        .unwrap();
        log.apply(&Record::Complete {
            transaction: tx(n),
            outcome: Outcome::Commit,
        })
        .unwrap()
    };
    begin(2);
    prepare(2);
    let saved = finish(2);
    drop(second);
    assert_eq!(reserve(3, 0).err().unwrap().code, ErrorCode::SessionBusy);
    assert_eq!(reserve(3, 2).err().unwrap().code, ErrorCode::SessionBusy);
    assert_eq!(begin(2), saved);
    let mut alias = tx(2);
    alias.id.worker = 17;
    assert!(log.apply(&Record::Begin(alias)).is_err());
    begin(1);
    prepare(1);
    drop(first);
    assert_eq!(reserve(3, 2).err().unwrap().code, ErrorCode::SessionBusy);
    finish(1);
    let third = reserve(3, 2).unwrap();
    // The prefix is on its way to the log. No late body may be admitted
    // underneath it, even if it could otherwise retrieve a saved result.
    assert_eq!(reserve(2, 0).err().unwrap().code, ErrorCode::SessionBusy);
    begin(3);
    assert_eq!(log.entries().unwrap().len(), 1);
    for n in [1, 2] {
        assert_eq!(log.lookup(tx(n).id).unwrap_err().code, ErrorCode::OldNumber);
        assert_eq!(reserve(n, 0).err().unwrap().code, ErrorCode::OldNumber);
        assert_eq!(
            log.apply(&Record::Complete {
                transaction: tx(n),
                outcome: Outcome::Commit
            })
            .unwrap_err()
            .code,
            ErrorCode::OldNumber
        );
    }
    prepare(3);
    finish(3);
    drop(third);
    let fifth = reserve(5, 4).unwrap();
    // Four was skipped. Its delayed first packet cannot acquire a body
    // while the next ordinary request is sealing this unused number.
    assert_eq!(reserve(4, 0).err().unwrap().code, ErrorCode::SessionBusy);
    assert!(log.lookup(tx(4).id).unwrap().is_none());
    begin(5);
    drop(fifth);
    assert_eq!(reserve(4, 0).err().unwrap().code, ErrorCode::OldNumber);
    prepare(5);
    finish(5);
    // Six took its number before the result for five arrived. Its smaller
    // acknowledgement travels more slowly than seven's and cannot regress it.
    let sixth = reserve(6, 4).unwrap();
    let seventh = reserve(7, 5).unwrap();
    begin(7);
    prepare(7);
    finish(7);
    drop(seventh);
    begin(6);
    prepare(6);
    finish(6);
    drop(sixth);
    assert_eq!(log.lookup(tx(5).id).unwrap_err().code, ErrorCode::OldNumber);
    assert_eq!(log.entries().unwrap().len(), 2);
}
