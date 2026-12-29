use super::*;
use crate::wire::ErrorCode;
use std::collections::BTreeMap;
use sto_core::protocol::sessions::{issued_id, Command, Kind, Limits, Live, SessionKey, Stamp, Token};

const TOKEN: Token = [7, 9];
fn open_session(kind: Kind) -> Command {
    Command::Open { kind, token: TOKEN }
}
fn key(id: u64) -> SessionKey {
    SessionKey { id, token: TOKEN }
}

#[derive(Default)]
struct Image {
    index: Index,
    data: BTreeMap<Vec<u8>, Vec<u8>>,
}
impl Image {
    fn save(&mut self, change: Change) {
        for (key, value) in change.metadata().unwrap() {
            if let Some(key) = key.strip_prefix(&[0xff]) {
                assert!(value.is_empty());
                self.data.remove(key);
            } else {
                self.data.insert(key, value);
            }
        }
        self.index.publish(change);
    }
    fn control(&mut self, op: Command, now_ms: u64) {
        let p = internal(position(self.index.position.index + 1));
        let bytes = crate::wire::encode(&(now_ms, &op)).unwrap();
        let digest = self
            .index
            .ordered_fingerprint(p, p.into(), raft_host::OrderedEntry::local(Some(&bytes)))
            .unwrap();
        self.save(
            self.index
                .session_command(p, digest, p.index, &op, Stamp::at(now_ms))
                .unwrap(),
        );
    }
    fn record(&mut self, record: &Record, ack: u64, now_ms: u64) -> usize {
        let p = internal(position(self.index.position.index + 1));
        let stamp = Stamp {
            now_ms,
            acknowledged: ack,
            admitted_window: 0,
        };
        let bytes = crate::wire::encode(&(stamp, record)).unwrap();
        let digest = self
            .index
            .ordered_fingerprint(p, p.into(), raft_host::OrderedEntry::local(Some(&bytes)))
            .unwrap();
        let change = self
            .index
            .journal(p, digest, 0, true, record, stamp)
            .unwrap();
        let count = change.rows.len();
        self.save(change);
        count
    }
    fn load(&self) -> Result<Index> {
        Index::from_metadata(
            self.data.clone().into_iter().collect(),
            self.index.position.into(),
            0,
            true,
            true,
        )
    }
    fn reopen(&mut self) {
        let restored = self.load().unwrap();
        assert_eq!(restored.transactions, self.index.transactions);
        assert_eq!(restored.sessions.live, self.index.sessions.live);
        assert_eq!(restored.sessions.replies, self.index.sessions.replies);
        assert_eq!(restored.sessions.header, self.index.sessions.header);
        assert_eq!(restored.clock_floor, self.index.clock_floor);
        self.index = restored;
    }
}

fn numbered(session: u64, n: u64) -> Transaction {
    let mut tx = transaction();
    tx.id.incarnation = session;
    tx.id.attempt = n;
    tx.id.token = TOKEN;
    tx.commit_time = commit(100 + n);
    tx
}

#[test]
fn a_zero_token_is_refused_at_open_on_live_and_restored_replicas() {
    for kind in [Kind::Client, Kind::Gateway] {
        let mut image = Image::default();
        image.control(
            Command::Open {
                kind,
                token: [0, 1],
            },
            1,
        );
        let before = image.data.clone();
        let p = internal(position(2));
        let bytes = crate::wire::encode(&Command::Open {
            kind,
            token: [0, 0],
        })
        .unwrap();
        let op = crate::wire::decode(&bytes).unwrap();
        for replica in [&image.index, &image.load().unwrap()] {
            let digest = replica
                .ordered_fingerprint(p, p.into(), raft_host::OrderedEntry::local(Some(&bytes)))
                .unwrap();
            let result = replica.session_command(p, digest, p.index, &op, Stamp::at(2));
            assert_eq!(
                result.err().expect("accepted a zero token").code,
                ErrorCode::Invalid
            );
            assert_eq!(replica.sessions.header.high, issued_id(1).unwrap());
            assert_eq!(replica.sessions.live.len(), 1);
        }
        assert_eq!(image.data, before);
        image.control(
            Command::Open {
                kind,
                token: [1, 0],
            },
            2,
        );
        image.reopen();
        assert_eq!(image.index.sessions.live.len(), 2);
        // The same invalid value must still be refused in a saved image.
        let id = issued_id(2).unwrap();
        let mut live = image.index.sessions.live[&id].clone();
        live.token = [0, 0];
        image.data.insert(
            super::super::metadata_key(4, &id).unwrap(),
            crate::wire::encode(&live).unwrap(),
        );
        assert!(image.load().is_err());
    }
}

#[test]
fn a_logged_query_refreshes_idle_time_without_sealing_a_missing_number() {
    let mut image = Image::default();
    image.control(open_session(Kind::Client), 1);
    let session = issued_id(1).unwrap();
    let idle = Limits::default().idle_ms;
    let touch = Command::Touch {
        session: key(session),
        number: 1,
    };
    image.control(touch, idle);
    image.reopen();
    image.control(
        Command::Expire {
            session,
            revision: 1,
        },
        idle + 2,
    );
    image.control(
        Command::Expire {
            session,
            revision: 2,
        },
        idle + 2,
    );
    let saved = &image.index.sessions.live[&session];
    assert_eq!(saved.ack, 0);
    assert_eq!(saved.last_ms, idle);
    assert!(image.index.transactions.is_empty());
    image.control(
        Command::Expire {
            session,
            revision: 2,
        },
        2 * idle,
    );
    assert!(image.index.sessions.live.is_empty());
}

#[test]
fn multi_owner_journals_keep_the_full_legacy_incarnation_space() {
    let mut image = Image::default();
    image.index.sessions = sto_core::protocol::sessions::Book::for_database(false);
    let tx = numbered(u64::MAX, 1);
    let records = commit_records(&tx, row(1, b"k", Some(b"v"), tx.commit_time));
    for record in &records {
        image.record(record, 0, 1);
    }
    let restored = Index::from_metadata(
        image.data.clone().into_iter().collect(),
        image.index.position.into(),
        0,
        true,
        false,
    )
    .unwrap();
    assert_eq!(restored.transactions, image.index.transactions);
    assert!(restored.sessions.live.is_empty());
    assert!(restored.sessions.registered(u64::MAX, 1).is_none());
    restored.sessions.check_lookup(tx.id).unwrap();
    assert!(image.load().is_err());
}

#[test]
fn four_thousand_overwrites_keep_one_result_and_one_live_session() {
    let mut image = Image::default();
    image.control(open_session(Kind::Client), 1);
    let session = issued_id(1).unwrap();
    let mut size = None;
    for n in 1..=4096 {
        let tx = numbered(session, n);
        let write = row(1, b"overwritten", Some(&[n as u8; 1024]), tx.commit_time);
        let records = commit_records(&tx, write);
        for (i, record) in records.iter().enumerate() {
            assert_eq!(image.record(record, n - 1, n), usize::from(i == 3));
        }
        assert_eq!(image.index.transactions.len(), 1);
        assert_eq!(image.index.sessions.live.len(), 1);
        assert_eq!(image.index.sessions.live[&session].ack, n - 1);
        assert_eq!(image.index.sessions.registered(session, n), Some(tx.id));
        assert_eq!(image.index.sessions.registered(session, n - 1), None);
        let retained = image.data.range(vec![2]..).collect::<Vec<_>>();
        assert_eq!(retained.len(), 2);
        let bytes: usize = retained
            .iter()
            .map(|(key, val)| key.len() + val.len())
            .sum();
        assert_eq!(bytes, *size.get_or_insert(bytes));
        if n % 1024 == 0 {
            image.reopen();
        }
    }
    let last = numbered(session, 4096);
    let live = &image.index.sessions.live[&session];
    image.control(
        Command::Expire {
            session,
            revision: live.revision,
        },
        4096 + Limits::default().idle_ms,
    );
    image.reopen();
    assert!(image.data.range(vec![2]..).next().is_none());
    assert_eq!(image.index.clock_floor, Some(last.commit_time.timestamp()));
    assert_eq!(image.index.sessions.header.high, session);
    assert_eq!(
        image.index.sessions.check_lookup(last.id).unwrap_err().code,
        ErrorCode::SessionExpired
    );
}

#[test]
fn replay_stutters_on_stale_expiry_or_late_commands_across_a_cut() {
    let mut image = Image::default();
    image.control(open_session(Kind::Client), 10);
    let session = issued_id(1).unwrap();
    let tx = numbered(session, 2);
    let records = commit_records(&tx, row(1, b"k", Some(b"v"), tx.commit_time));
    let delayed = Command::Expire {
        session,
        revision: 1,
    };
    let mut emitted = 0;
    for record in &records {
        emitted += image.record(record, 0, 12);
        image.reopen();
        image.control(delayed.clone(), u64::MAX);
        assert!(image.index.sessions.live.contains_key(&session));
    }
    assert_eq!(emitted, 1);
    // An old leader's competing registration on another physical lane may
    // still reach apply. It cannot own the number or fence the journal.
    let mut alias = tx.clone();
    alias.id.worker += 1;
    assert_eq!(image.record(&Record::Begin(alias.clone()), 0, 13), 0);
    image.reopen();
    assert_eq!(
        image
            .index
            .sessions
            .check_lookup(alias.id)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert_eq!(image.index.sessions.registered(session, 2), Some(tx.id));
    for record in &records {
        assert_eq!(image.record(record, 0, 13), 0);
    }
    let next = numbered(session, 3);
    assert_eq!(image.record(&Record::Begin(next.clone()), 2, 14), 0);
    image.reopen();
    assert_eq!(
        image.index.sessions.check_lookup(tx.id).unwrap_err().code,
        ErrorCode::OldNumber
    );
    for record in &records {
        assert_eq!(image.record(record, 0, 15), 0);
    }
    assert_eq!(
        image.index.transactions.keys().copied().collect::<Vec<_>>(),
        [next.id]
    );
    assert_eq!(image.index.sessions.live[&session].ack, 2);
    let revision = image.index.sessions.live[&session].revision;
    image.control(Command::Expire { session, revision }, u64::MAX);
    image.reopen();
    assert_eq!(image.index.sessions.live[&session].revision, revision);

    // A checkpoint must not lose the session, cross an unfinished number,
    // or claim a lower clock than a surviving transaction.
    let key = super::super::metadata_key(4, &session).unwrap();
    let saved = image.data.remove(&key).unwrap();
    assert!(image.load().is_err());
    let mut live: Live = crate::wire::decode(&saved).unwrap();
    live.ack = 3;
    image
        .data
        .insert(key.clone(), crate::wire::encode(&live).unwrap());
    assert!(image.load().is_err());
    image.data.insert(key, saved);
    let header = (
        super::super::JOURNAL_LAYOUT,
        image.index.position,
        image.index.sessions.header,
        Some(commit(1).timestamp()),
    );
    image
        .data
        .insert(vec![0], crate::wire::encode(&header).unwrap());
    assert!(image.load().is_err());
}

#[cfg(feature = "test-hooks")]
#[test]
fn gateway_receipt_result_and_session_move_atomically_across_each_batch_fault() {
    use crate::wire::{Access, GatewayReceipt, GatewayRequest, GatewayResponse, TableKey, Target};
    use sto_rocksdb::ApplyFault;
    let root = tempfile::tempdir().unwrap();
    let open = || {
        let db = mako_storage_rocksdb::database(root.path().join("gateway"), 0, true).unwrap();
        let native = mako_storage_rocksdb::native_database(&db).unwrap();
        let application = db.persistent().unwrap();
        let identity = b"atomic sessions".to_vec();
        application.bind_identity(&identity).unwrap();
        (
            Fixture {
                application,
                identity,
            },
            native,
        )
    };
    let session = issued_id(1).unwrap();
    let mut records = Vec::new();
    for n in 1..=2 {
        let tx = numbered(session, n);
        let write = row(1, b"k", Some(&[n as u8]), tx.commit_time);
        let mut ops = commit_records(&tx, write);
        let Record::Prepare { receipt, .. } = &mut ops[1] else {
            unreachable!()
        };
        *receipt = Some(GatewayReceipt {
            request: GatewayRequest {
                client: session,
                sequence: n,
                session: 0,
                kind: 23,
                target: Some(Target {
                    owner: 0,
                    access: Access {
                        table: TableKey {
                            table: 1,
                            warehouse: 0,
                        },
                        route: None,
                    },
                    log_id: 1,
                }),
                key: vec![b'k'],
                value: vec![n as u8],
                forwarded: false,
            },
            response: GatewayResponse {
                client: session,
                sequence: n,
                snapshot_version: u64::MAX,
                status: 0,
                outcome: 1,
                op_result: true,
                value: Vec::new(),
            },
        });
        records.extend(ops);
    }
    for step in 1..=10 {
        let p = internal(position(step));
        let stage = |index: &Index| {
            let source = step.to_be_bytes();
            let digest = index
                .ordered_fingerprint(p, p.into(), raft_host::OrderedEntry::local(Some(&source)))
                .unwrap();
            match step {
                1 => index.session_command(
                    p,
                    digest,
                    step,
                    &open_session(Kind::Gateway),
                    Stamp::at(step),
                ),
                10 => index.session_command(
                    p,
                    digest,
                    step,
                    &Command::Expire {
                        session,
                        revision: 9,
                    },
                    Stamp::at(u64::MAX),
                ),
                _ => index.journal(
                    p,
                    digest,
                    0,
                    true,
                    &records[step as usize - 2],
                    Stamp {
                        now_ms: step,
                        acknowledged: u64::from(step >= 6),
                        admitted_window: 0,
                    },
                ),
            }
            .unwrap()
        };
        let (db, native) = open();
        let before = db.application.metadata().unwrap();
        let before_rows = all(&db);
        let mut expected = db.index().unwrap();
        native.inject_apply_fault(ApplyFault::BeforeBatch);
        assert!(db.save(stage(&expected)).is_err());
        assert!(native.is_fenced());
        drop((db, native));

        let (db, native) = open();
        assert_eq!(db.application.metadata().unwrap(), before);
        assert_eq!(all(&db), before_rows);
        native.inject_apply_fault(ApplyFault::AfterBatch);
        assert!(db.save(stage(&db.index().unwrap())).is_err());
        assert!(native.is_fenced());
        drop((db, native));

        let (db, _native) = open();
        expected.publish(stage(&expected));
        let restored = db.index().unwrap();
        assert_eq!(restored.position, p);
        assert_eq!(restored.transactions, expected.transactions);
        assert_eq!(restored.receipts, expected.receipts);
        assert_eq!(restored.sessions.live, expected.sessions.live);
        assert_eq!(restored.sessions.replies, expected.sessions.replies);
        assert_eq!(restored.sessions.header, expected.sessions.header);
        assert_eq!(restored.receipts.len(), usize::from(matches!(step, 5 | 9)));
        assert_eq!(
            restored.transactions.len(),
            usize::from((2..=9).contains(&step))
        );
        assert_eq!(restored.sessions.live.len(), usize::from(step < 10));
        assert!(db.save(stage(&restored)).unwrap().is_empty());
        let rows = all(&db);
        if step < 5 {
            assert!(rows.is_empty());
        } else {
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].value, Some(vec![if step < 9 { 1 } else { 2 }]));
        }
    }
}
