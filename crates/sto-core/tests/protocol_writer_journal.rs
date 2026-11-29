#![cfg(feature = "protocol")]
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use sto_core::protocol::{
    journal::{self, Entry, Member, Outcome, Record, Transaction, TransactionId},
    read_lease::Origin,
    redo::Row,
    wire::{self, ErrorCode, GatewayReceipt},
    write_reservations::{Acquisition, Claim, Mode, Registry, Scope},
};

fn transaction() -> Transaction {
    Transaction {
        version: journal::VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: 1,
            incarnation: 7,
            attempt: 1,
        },
        time_term: 500,
        durable: true,
        members: (0..2)
            .map(|owner| Member {
                owner,
                endpoints: vec![format!("owner-{owner}")],
                lease: 20 + u64::from(owner),
            })
            .collect(),
    }
}
fn claim(mode: Mode) -> Claim {
    Claim {
        scope: Scope::new(1, b"db/".to_vec()).unwrap(),
        mode,
    }
}
fn receipt() -> GatewayReceipt {
    GatewayReceipt {
        request: wire::GatewayRequest {
            client: 9,
            sequence: 11,
            session: 0,
            kind: 1,
            target: None,
            key: vec![0, 0xff, 9],
            value: b"old gateway".to_vec(),
            forwarded: false,
        },
        response: wire::GatewayResponse {
            client: 9,
            sequence: 11,
            snapshot_version: 8,
            status: 0,
            outcome: 1,
            op_result: true,
            value: vec![0xff, 0, 8],
        },
    }
}
fn rows() -> Vec<Row> {
    vec![Row {
        table: 1,
        key: b"db/a".to_vec(),
        value: Some(b"v".to_vec()),
        time_term: 500,
    }]
}
fn prepared(mode: Mode, empty: bool) -> Entry {
    journal::transition(
        1,
        true,
        None,
        &Record::PrepareWriter {
            transaction: transaction(),
            rows: if empty { vec![] } else { rows() },
            writer: claim(mode),
        },
    )
    .unwrap()
    .entry
}

// Independent copies of the pre-extension format. Keep these unchanged when
// adding new fields or tags to production; existing checkpoint bytes matter.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct LegacyParticipant {
    rows: Option<Vec<Row>>,
    outcome: Option<Outcome>,
    receipt: Option<GatewayReceipt>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct LegacyEntry {
    transaction: Transaction,
    begun: bool,
    decision: Option<Outcome>,
    participant: Option<LegacyParticipant>,
}
#[expect(
    clippy::large_enum_variant,
    reason = "Independent fixture preserves the original journal format"
)]
#[derive(Serialize, Deserialize)]
enum LegacyRecord {
    Begin(Transaction),
    Prepare {
        transaction: Transaction,
        rows: Vec<Row>,
        receipt: Option<GatewayReceipt>,
    },
    Decide {
        transaction: Transaction,
        outcome: Outcome,
    },
    Complete {
        transaction: Transaction,
        outcome: Outcome,
    },
}

#[test]
fn existing_journal_records_keep_their_exact_encodings() {
    let tx = transaction();
    for (tag, record) in [
        LegacyRecord::Begin(tx.clone()),
        LegacyRecord::Prepare {
            transaction: tx.clone(),
            rows: rows(),
            receipt: None,
        },
        LegacyRecord::Decide {
            transaction: tx.clone(),
            outcome: Outcome::Commit,
        },
        LegacyRecord::Complete {
            transaction: tx,
            outcome: Outcome::Abort,
        },
    ]
    .into_iter()
    .enumerate()
    {
        let old = wire::encode(&record).unwrap();
        assert_eq!(&old[4..8], &(tag as u32).to_le_bytes());
        let decoded: Record = wire::decode(&old).unwrap();
        assert_eq!(wire::encode(&decoded).unwrap(), old);
        assert!(decoded.writer().is_none());
    }
    let new = Record::PrepareWriter {
        transaction: transaction(),
        rows: rows(),
        writer: claim(Mode::Reserved),
    };
    let bytes = wire::encode(&new).unwrap();
    assert_eq!(&bytes[4..8], &4u32.to_le_bytes());
    assert_eq!(wire::decode::<Record>(&bytes).unwrap(), new);
    assert!(wire::decode::<LegacyRecord>(&bytes).is_err());
}

#[test]
fn legacy_entries_keep_bytes_including_nested_checkpoint_collections() {
    let mut entries = vec![LegacyEntry {
        transaction: transaction(),
        begun: true,
        decision: None,
        participant: None,
    }];
    for rows in [None, Some(vec![]), Some(rows())] {
        for outcome in [None, Some(Outcome::Commit), Some(Outcome::Abort)] {
            for receipt in [None, Some(receipt())] {
                entries.push(LegacyEntry {
                    transaction: transaction(),
                    begun: false,
                    decision: outcome,
                    participant: Some(LegacyParticipant {
                        rows: rows.clone(),
                        outcome,
                        receipt,
                    }),
                });
            }
        }
    }
    let bytes = wire::encode(&(entries.clone(), 0x1122334455667788u64)).unwrap();
    let (decoded, sentinel): (Vec<Entry>, u64) = wire::decode(&bytes).unwrap();
    assert_eq!(sentinel, 0x1122334455667788);
    assert!(decoded
        .iter()
        .all(|e| e.participant.as_ref().is_none_or(|p| p.writer.is_none())));
    assert_eq!(wire::encode(&(decoded, sentinel)).unwrap(), bytes);
    let old_map: BTreeMap<_, _> = entries.into_iter().enumerate().collect();
    let bytes = wire::encode(&old_map).unwrap();
    let decoded: BTreeMap<usize, Entry> = wire::decode(&bytes).unwrap();
    assert_eq!(wire::encode(&decoded).unwrap(), bytes);
}

#[test]
fn writer_claims_roundtrip_in_mixed_entries_and_old_readers_refuse_them() {
    for mode in [Mode::Shared, Mode::Reserved] {
        for empty in [false, true] {
            let new = prepared(mode, empty);
            let bytes = wire::encode(&new).unwrap();
            assert!(wire::decode::<LegacyEntry>(&bytes).is_err());
            assert_eq!(wire::decode::<Entry>(&bytes).unwrap(), new);
            let mut legacy = new.clone();
            legacy.participant.as_mut().unwrap().writer = None;
            let entries = vec![legacy.clone(), new.clone(), legacy, new];
            let bytes = wire::encode(&(entries.clone(), vec![9u8, 7, 5])).unwrap();
            assert_eq!(
                wire::decode::<(Vec<Entry>, Vec<u8>)>(&bytes).unwrap(),
                (entries, vec![9, 7, 5])
            );
        }
    }
}

#[test]
fn invalid_claim_modes_and_prefixes_fail_closed() {
    for mode in 0..=255u8 {
        let bytes = wire::encode(&(1u64, b"db/".to_vec(), mode)).unwrap();
        let decoded = wire::decode::<Claim>(&bytes);
        assert_eq!(decoded.is_ok(), mode < 2);
    }
    let too_long = wire::encode(&(1u64, vec![0u8; wire::MAX_KEY + 1], 1u8)).unwrap();
    assert!(wire::decode::<Claim>(&too_long).is_err());
    for prefix in [vec![], vec![0xff; wire::MAX_KEY]] {
        let claim = Claim {
            scope: Scope::new(1, prefix).unwrap(),
            mode: Mode::Reserved,
        };
        assert_eq!(
            wire::decode::<Claim>(&wire::encode(&claim).unwrap()).unwrap(),
            claim
        );
    }
}

#[test]
fn prepared_writer_metadata_cannot_be_changed_or_removed() {
    for mode in [Mode::Shared, Mode::Reserved] {
        let entry = prepared(mode, false);
        let request = Record::PrepareWriter {
            transaction: transaction(),
            rows: rows(),
            writer: claim(mode),
        };
        assert!(
            !journal::transition(1, true, Some(&entry), &request)
                .unwrap()
                .changed
        );
        journal::acknowledge(&request, &entry).unwrap();
        let legacy = Record::Prepare {
            transaction: transaction(),
            rows: rows(),
            receipt: None,
        };
        assert_eq!(
            journal::transition(1, true, Some(&entry), &legacy)
                .err()
                .unwrap()
                .code,
            ErrorCode::Conflict
        );
        assert!(journal::acknowledge(&legacy, &entry).is_err());
        for writer in [
            claim(if mode == Mode::Shared {
                Mode::Reserved
            } else {
                Mode::Shared
            }),
            Claim {
                scope: Scope::new(1, b"db/other".to_vec()).unwrap(),
                mode,
            },
            Claim {
                scope: Scope::new(2, b"db/".to_vec()).unwrap(),
                mode,
            },
        ] {
            let changed = Record::PrepareWriter {
                transaction: transaction(),
                rows: rows(),
                writer,
            };
            assert_eq!(
                journal::transition(1, true, Some(&entry), &changed)
                    .err()
                    .unwrap()
                    .code,
                ErrorCode::Conflict
            );
            assert!(journal::acknowledge(&changed, &entry).is_err());
        }
        let old = journal::transition(1, true, None, &legacy).unwrap().entry;
        assert!(journal::transition(1, true, Some(&old), &request).is_err());
        assert!(journal::acknowledge(&request, &old).is_err());
    }
}

#[test]
fn completed_writer_keeps_metadata_but_never_republishes_rows() {
    for mode in [Mode::Shared, Mode::Reserved] {
        for outcome in [Outcome::Commit, Outcome::Abort] {
            for empty in [false, true] {
                let entry = prepared(mode, empty);
                assert!(entry.unresolved());
                let complete = Record::Complete {
                    transaction: transaction(),
                    outcome,
                };
                let finished = journal::transition(1, true, Some(&entry), &complete).unwrap();
                assert_eq!(
                    finished.rows,
                    if outcome == Outcome::Commit && !empty {
                        rows()
                    } else {
                        vec![]
                    }
                );
                assert!(!finished.entry.unresolved());
                assert_eq!(
                    finished.entry.participant.as_ref().unwrap().writer,
                    Some(claim(mode))
                );
                let saved: Entry = wire::decode(&wire::encode(&finished.entry).unwrap()).unwrap();
                let repeated = journal::transition(1, true, Some(&saved), &complete).unwrap();
                assert!(!repeated.changed && repeated.rows.is_empty());
                assert_eq!(repeated.entry, saved);
                let prepare = Record::PrepareWriter {
                    transaction: transaction(),
                    rows: if empty { vec![] } else { rows() },
                    writer: claim(mode),
                };
                assert_eq!(
                    journal::acknowledge(&prepare, &saved).is_ok(),
                    outcome == Outcome::Commit
                );
            }
        }
    }
}

#[test]
fn writer_prepare_budget_includes_claim_metadata_and_preserves_row_validation() {
    use sto_core::limits::{MAX_TRANSACTION_BYTES, MAX_VALUE};
    for mode in [Mode::Shared, Mode::Reserved] {
        let mut record = Record::PrepareWriter {
            transaction: transaction(),
            rows: vec![
                Row {
                    value: Some(vec![]),
                    ..rows()[0].clone()
                },
                Row {
                    key: b"db/b".to_vec(),
                    value: Some(vec![]),
                    ..rows()[0].clone()
                },
            ],
            writer: Claim {
                scope: Scope::new(1, vec![0; wire::MAX_KEY]).unwrap(),
                mode,
            },
        };
        let overhead = wire::encoded_size(&record).unwrap();
        let Record::PrepareWriter { rows: writes, .. } = &mut record else {
            unreachable!()
        };
        writes[0].value = Some(vec![3; MAX_VALUE]);
        writes[1].value = Some(vec![4; MAX_TRANSACTION_BYTES - overhead - MAX_VALUE]);
        assert_eq!(wire::encoded_size(&record).unwrap(), MAX_TRANSACTION_BYTES);
        assert!(journal::transition(1, true, None, &record)
            .unwrap()
            .rows
            .is_empty());
        let Record::PrepareWriter { rows: writes, .. } = &mut record else {
            unreachable!()
        };
        writes[1].value.as_mut().unwrap().push(5);
        assert_eq!(
            journal::transition(1, true, None, &record)
                .err()
                .unwrap()
                .code,
            ErrorCode::Capacity
        );

        for duplicate in [false, true] {
            let mut invalid = rows()[0].clone();
            if !duplicate {
                invalid.time_term += 10;
            }
            let record = Record::PrepareWriter {
                transaction: transaction(),
                rows: vec![rows()[0].clone(), invalid],
                writer: claim(mode),
            };
            assert_eq!(
                journal::transition(1, true, None, &record)
                    .err()
                    .unwrap()
                    .code,
                ErrorCode::Invalid
            );
        }
    }
}

#[test]
fn cancelled_attempts_cannot_add_claims_with_late_prepare() {
    let tombstone = journal::transition(
        1,
        true,
        None,
        &Record::Complete {
            transaction: transaction(),
            outcome: Outcome::Abort,
        },
    )
    .unwrap()
    .entry;
    for mode in [Mode::Shared, Mode::Reserved] {
        let request = Record::PrepareWriter {
            transaction: transaction(),
            rows: vec![],
            writer: claim(mode),
        };
        assert!(journal::transition(1, true, Some(&tombstone), &request).is_err());
        assert!(journal::acknowledge(&request, &tombstone).is_err());
    }
    assert!(tombstone.participant.unwrap().writer.is_none());
}

#[test]
fn saved_claim_restores_original_identity_and_blocks_until_physical_confirmation() {
    for empty in [false, true] {
        let entry: Entry =
            wire::decode(&wire::encode(&prepared(Mode::Reserved, empty)).unwrap()).unwrap();
        let mut registry = Registry::new(1, 99, 8).unwrap();
        let origin = Origin {
            transaction: entry.transaction.id,
            participant_lease: entry.transaction.member(1).unwrap().lease,
            term: entry.transaction.time_term % 10,
        };
        let saved = entry.participant.unwrap().writer.unwrap();
        let id = registry.restore(origin, saved.scope, saved.mode).unwrap();
        registry.finish_recovery().unwrap();
        let mut competing = origin;
        competing.transaction.attempt += 1;
        assert_eq!(
            registry
                .acquire(
                    competing,
                    claim(Mode::Shared).scope,
                    Mode::Shared,
                    1,
                    100,
                    true
                )
                .unwrap(),
            Acquisition::Conflict
        );
        assert!(!registry.finish(id, origin, false).unwrap());
        assert!(!registry.expire(id, origin, 1000, true).unwrap());
        assert!(registry.finish(id, origin, true).unwrap());
        assert!(matches!(
            registry
                .acquire(
                    competing,
                    claim(Mode::Shared).scope,
                    Mode::Shared,
                    1000,
                    100,
                    true
                )
                .unwrap(),
            Acquisition::Granted(_)
        ));
    }
}

#[test]
fn truncated_or_unknown_extended_metadata_is_never_accepted() {
    let entry = prepared(Mode::Reserved, false);
    let bytes = wire::encode(&entry).unwrap();
    for cut in 0..bytes.len() {
        assert!(
            wire::decode::<Entry>(&bytes[..cut]).is_err(),
            "accepted truncation at {cut}"
        );
    }
    let prefix = wire::encode(&(&entry.transaction, entry.begun, entry.decision)).unwrap();
    for tag in 3..=255u8 {
        let mut bad = bytes.clone();
        bad[prefix.len()] = tag;
        assert!(wire::decode::<Entry>(&bad).is_err());
    }
    let mut invalid = entry;
    invalid.participant.as_mut().unwrap().rows = None;
    assert!(wire::encode(&invalid).is_err());
    let malformed = wire::encode(&(
        transaction(),
        false,
        None::<Outcome>,
        2u8,
        LegacyParticipant {
            rows: None,
            outcome: Some(Outcome::Abort),
            receipt: None,
        },
        claim(Mode::Reserved),
    ))
    .unwrap();
    assert!(wire::decode::<Entry>(&malformed).is_err());
    let mut invalid = prepared(Mode::Reserved, false);
    invalid.participant.as_mut().unwrap().receipt = Some(receipt());
    assert!(wire::encode(&invalid).is_err());
    let malformed = wire::encode(&(
        transaction(),
        false,
        None::<Outcome>,
        2u8,
        LegacyParticipant {
            rows: Some(rows()),
            outcome: None,
            receipt: Some(receipt()),
        },
        claim(Mode::Reserved),
    ))
    .unwrap();
    assert!(wire::decode::<Entry>(&malformed).is_err());
}
