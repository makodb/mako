#[path = "protocol_support/log_contract.rs"]
mod log_contract;
use sto_core::protocol::{contracts::CommitLog, journal::MemoryLog};

#[test]
fn memory_log_obeys_the_common_contract_without_restart_durability() {
    let log: Box<dyn CommitLog> = Box::new(MemoryLog::new(0));
    log_contract::check(&*log, false, &mut |_| Vec::new());
    drop(log);
    let fresh: Box<dyn CommitLog> = Box::new(MemoryLog::new(0));
    assert!(!fresh.durable());
    assert!(fresh.entries().unwrap().is_empty());
}

#[test]
fn an_unlogged_read_refreshes_idle_time_without_changing_the_book() {
    use sto_core::protocol::{
        journal::TransactionId,
        sessions::{issued_id, now_ms, Book, Command, EndSession, Kind, Running, Stamp},
        wire::ErrorCode,
    };
    let mut book = Book::for_database(true);
    let entries = Default::default();
    let token = [7, 8];
    let open = Command::Open {
        kind: Kind::Gateway,
        token,
    };
    let change = book.command(&entries, &open, Stamp::at(1), 1, 1).unwrap();
    book.publish(change, None);
    let logged = book.clone();
    let session = issued_id(1).unwrap();
    let idle = book.header.limits.idle_ms;
    let running = Running::default();
    let id = TransactionId {
        coordinator: 0,
        worker: 0,
        incarnation: session,
        attempt: 2,
        token,
    };
    let read = running
        .reserve(&book, &entries, id, 1, Kind::Gateway, 3)
        .unwrap();
    let at = now_ms().unwrap();
    assert!(book.due(&entries, session, at, false));
    read.finish_read().unwrap();
    let later = now_ms().unwrap() + idle;
    let expiry = |time| running.begin_expiry(&book, &entries, session, EndSession::Idle(time), 3);
    assert!(
        expiry(later).unwrap().is_none(),
        "a held number cannot expire"
    );
    drop(read);
    assert!(expiry(at).unwrap().is_none(), "the read refreshed activity");
    assert_eq!(
        running.check_read_prefix(session, 1).unwrap_err().code,
        ErrorCode::OldNumber
    );
    assert!(
        matches!(expiry(later).unwrap(), Some((Command::Expire { session: expired, .. }, _)) if expired == session)
    );
    assert!(book == logged);
}

#[test]
fn embedded_read_admission_checks_live_limits_and_leaves_idle_sessions_in_the_book() {
    use sto_core::protocol::{
        journal::TransactionId,
        sessions::{issued_id, now_ms, Book, Command, Kind, Limits, Running, Stamp},
        wire::ErrorCode,
    };
    let mut book = Book::for_database(true);
    let entries = Default::default();
    let running = Running::default();
    let token = [11, 12];
    let open = Command::Open {
        kind: Kind::Client,
        token,
    };
    let now = now_ms().unwrap();
    book.header.limits.max_sessions = 1;
    assert!(running
        .reserve_read(&book, &entries, None, 0, 1)
        .unwrap()
        .is_none());
    let change = book.command(&entries, &open, Stamp::at(now), 1, 1).unwrap();
    book.publish(change, None);
    let id = TransactionId {
        coordinator: 0,
        worker: 0,
        incarnation: issued_id(1).unwrap(),
        attempt: u64::from(Limits::MAX_WINDOW) + 1,
        token,
    };
    let logged = book.clone();
    let reserve = |id, ack| running.reserve_read(&book, &entries, id, ack, 1);
    assert_eq!(reserve(None, 0).err().unwrap().code, ErrorCode::SessionBusy);
    assert_eq!(
        reserve(Some(id), 0).err().unwrap().code,
        ErrorCode::SessionBusy
    );
    let wrong = TransactionId {
        token: [12, 11],
        ..id
    };
    assert_eq!(
        reserve(Some(wrong), id.attempt - 1).err().unwrap().code,
        ErrorCode::SessionExpired
    );
    let pin = reserve(Some(id), id.attempt - 1).unwrap().unwrap();
    assert!(pin.needs_prefix);
    pin.finish_read().unwrap();
    drop(pin);
    assert!(book == logged);

    let mut idle = Book::for_database(true);
    idle.header.limits.max_sessions = 1;
    let change = idle.command(&entries, &open, Stamp::at(1), 1, 1).unwrap();
    idle.publish(change, None);
    let saved = idle.clone();
    let fresh = Running::default();
    assert!(fresh
        .reserve_read(&idle, &entries, Some(id), id.attempt - 1, 2)
        .unwrap()
        .is_none());
    // A delayed read that passed the old leader check can reach the
    // book after a newer term. It must retry even when capacity is free.
    assert_eq!(
        fresh
            .reserve_read(&idle, &entries, None, 0, 1)
            .err()
            .unwrap()
            .code,
        ErrorCode::RouteChanged
    );
    assert!(fresh
        .reserve_read(&idle, &entries, None, 0, 2)
        .unwrap()
        .is_none());
    assert!(idle == saved);
}

#[test]
fn every_client_reservation_is_sealable_even_when_the_prefix_moves_one_place_at_a_time() {
    use sto_core::protocol::{
        journal::TransactionId,
        sessions::{Kind, Limits},
        wire::ErrorCode,
    };
    let log = MemoryLog::for_database(0, true);
    let sessions = log.sessions().unwrap();
    sessions
        .configure(Limits {
            window: Limits::MAX_WINDOW,
            ..Limits::default()
        })
        .unwrap();
    let session = sessions.open(Kind::Client).unwrap();
    let id = |attempt| TransactionId {
        coordinator: 0,
        worker: 0,
        incarnation: session.id,
        attempt,
        token: session.token,
    };
    let limit = u64::from(Limits::MAX_WINDOW);
    assert_eq!(
        sessions
            .reserve(id(limit + 1), 0, Kind::Client, 0)
            .err()
            .unwrap()
            .code,
        ErrorCode::SessionBusy
    );
    for prefix in 0..=2 {
        let issued = id(limit + prefix);
        drop(sessions.reserve(issued, prefix, Kind::Client, 0).unwrap());
        assert!(sessions.never_began(issued, true).unwrap());
        assert!(sessions.never_began(issued, false).unwrap());
    }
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
        Limits {
            result_bytes: 0,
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
            incarnation: id.id,
            attempt: n,
            token: id.token,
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
    let worker = sessions.retain_participant(tx(1).id).unwrap();
    drop(first);
    assert_eq!(reserve(3, 2).err().unwrap().code, ErrorCode::SessionBusy);
    finish(1);
    // Complete is durable in the journal, but the worker still owns the rows.
    assert_eq!(reserve(3, 2).err().unwrap().code, ErrorCode::SessionBusy);
    assert_eq!(sessions.close(id).unwrap_err().code, ErrorCode::SessionBusy);
    drop(reserve(1, 0).unwrap());
    drop(worker);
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

#[test]
fn volatile_sessions_are_told_apart_closed_and_bounded_in_bytes() {
    use sto_core::protocol::{
        journal::{Journal, TransactionId},
        sessions::{Kind, Limits, SessionKey},
        wire::{ErrorCode, GatewayReceipt, GatewayRequest, GatewayResponse},
    };
    let id = |session: SessionKey, attempt| TransactionId {
        coordinator: 0,
        worker: 0,
        incarnation: session.id,
        attempt,
        token: session.token,
    };
    // Nothing remains of the first process, so the second one repeats its IDs.
    let old = MemoryLog::for_database(0, true)
        .sessions()
        .unwrap()
        .open(Kind::Gateway)
        .unwrap();
    let log = MemoryLog::for_database(0, true);
    let sessions = log.sessions().unwrap();
    let new = sessions.open(Kind::Gateway).unwrap();
    assert_eq!(old.id, new.id);
    assert_ne!(old.token, new.token);
    for foreign in [old, SessionKey::from(new.id)] {
        let errors = [
            sessions
                .reserve(id(foreign, 1), 0, Kind::Gateway, 0)
                .err()
                .unwrap(),
            sessions.never_began(id(foreign, 1), true).unwrap_err(),
            sessions.touch(foreign, 1).unwrap_err(),
            sessions.gateway_group(foreign, 1).unwrap_err(),
            sessions.close(foreign).unwrap_err(),
            sessions.check_packet(id(foreign, 1), true).unwrap_err(),
            log.lookup(id(foreign, 1)).unwrap_err(),
        ];
        for error in errors {
            assert_eq!(error.code, ErrorCode::SessionExpired, "{error}");
        }
    }

    sessions
        .configure(Limits {
            result_bytes: 1000,
            ..Limits::default()
        })
        .unwrap();
    let answer = |sequence| {
        let pin = sessions
            .reserve(id(new, sequence), 0, Kind::Gateway, 0)
            .unwrap();
        let receipt = GatewayReceipt {
            request: GatewayRequest {
                client: new.id,
                sequence,
                session: 0,
                kind: 4,
                target: None,
                key: Vec::new(),
                value: vec![0; 600],
                forwarded: false,
            },
            response: GatewayResponse {
                client: new.id,
                sequence,
                snapshot_version: 0,
                status: 4,
                outcome: 3,
                op_result: false,
                value: Vec::new(),
            },
        };
        sessions.respond(new.token, receipt, 0, 0).unwrap();
        drop(pin);
    };
    answer(1);
    answer(2);
    let full = |ack| sessions.reserve(id(new, 3), ack, Kind::Gateway, 0);
    assert_eq!(full(0).err().unwrap().code, ErrorCode::SessionBusy);
    // A retry finds its answer, and an acknowledgement makes room.
    let retry = sessions.reserve(id(new, 2), 0, Kind::Gateway, 0).unwrap();
    assert!(retry.reply.is_some());
    drop(retry);
    let running = full(1).unwrap();
    assert_eq!(
        sessions.close(new).unwrap_err().code,
        ErrorCode::SessionBusy
    );
    drop(running);
    sessions.close(new).unwrap();
    assert_eq!(
        sessions.close(new).unwrap_err().code,
        ErrorCode::SessionExpired
    );
    let last = sessions.open(Kind::Client).unwrap();
    assert!(last.id > new.id);
    // This number ran but never registered. Once sealed it cannot start.
    let start = || sessions.reserve(id(last, 1), 0, Kind::Client, 0);
    let running = start().unwrap();
    assert_eq!(
        sessions.never_began(id(last, 1), true).unwrap_err().code,
        ErrorCode::SessionBusy
    );
    drop(running);
    assert!(!sessions.never_began(id(last, 1), false).unwrap());
    assert!(sessions.never_began(id(last, 1), true).unwrap());
    assert!(sessions.never_began(id(last, 1), false).unwrap());
    assert!(sessions.check_packet(id(last, 1), true).is_err());
}
