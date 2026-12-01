use super::*;

type Writer = (Claim, bool, bool);

fn writers() -> Vec<Writer> {
    vec![
        (claim(Mode::Shared), false, false),
        (
            Claim {
                scope: Scope::new(1, b"other/".to_vec()).unwrap(),
                mode: Mode::Reserved,
            },
            true,
            true,
        ),
        (
            Claim {
                scope: Scope::new(2, vec![255]).unwrap(),
                mode: Mode::Reserved,
            },
            true,
            false,
        ),
    ]
}

fn catalog_rows() -> Vec<Row> {
    let mut result = rows();
    let mut other = result[0].clone();
    other.key = b"other/b".to_vec();
    result.push(other.clone());
    other.table = 2;
    other.key = vec![255, 0];
    other.value = None;
    result.push(other);
    result
}

fn decode(writers: Vec<Writer>, rows: Vec<Row>) -> Result<Record, wire::Error> {
    // Independent encoded layout: append tag 7 after the existing single-scope
    // forms, then preserve each claim's own reader and connection exclusions.
    let bytes = wire::encode(&(7u32, transaction(), rows, writers)).unwrap();
    wire::decode(&bytes)
}

#[test]
fn one_prepare_retains_each_catalog_mode_and_exclusion() {
    let rows = catalog_rows();
    let record = decode(writers(), rows.clone()).expect("multi-catalog prepare must decode");
    assert_eq!(
        wire::encode(&record).unwrap(),
        wire::encode(&(7u32, transaction(), rows.clone(), writers())).unwrap()
    );
    let first = journal::transition(1, true, None, &record).unwrap();
    assert!(first.changed);
    assert!(first.rows.is_empty());
    assert_eq!(
        first.entry.participant.as_ref().unwrap().rows,
        Some(rows.clone())
    );
    let encoded = wire::encode(&first.entry).unwrap();
    let independent = (
        transaction(),
        false,
        None::<Outcome>,
        (
            5u8,
            (Some(rows), None::<Outcome>, None::<GatewayReceipt>),
            writers(),
        ),
    );
    assert_eq!(encoded, wire::encode(&independent).unwrap());
    let recovered: Entry = wire::decode(&encoded).unwrap();
    assert_eq!(first.entry, recovered);
    assert_eq!(
        recovered
            .participant
            .as_ref()
            .unwrap()
            .saved_writers()
            .unwrap()
            .as_ref(),
        record.writers()
    );
    assert!(
        !journal::transition(1, true, Some(&recovered), &record)
            .unwrap()
            .changed
    );
    journal::acknowledge(&record, &recovered).unwrap();
    let value = serde_json::to_value(&recovered).unwrap();
    assert_eq!(value["participant"]["writers"].as_array().unwrap().len(), 3);
}

#[test]
fn catalog_prepare_order_is_canonical_and_scope_sets_are_bounded() {
    let expected = decode(writers(), catalog_rows()).unwrap();
    let mut reversed = writers();
    reversed.reverse();
    let actual = decode(reversed, catalog_rows()).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(
        wire::encode(&actual).unwrap(),
        wire::encode(&expected).unwrap()
    );
    let mut duplicate = writers();
    duplicate.push(duplicate[0].clone());
    let mut overlap = writers();
    overlap[1].0.scope = Scope::new(1, b"db/nested/".to_vec()).unwrap();
    let mut whole_table = writers();
    whole_table[0].0.scope = Scope::new(1, vec![]).unwrap();
    let too_many = (0u16..129)
        .map(|n| {
            (
                Claim {
                    scope: Scope::new(1, n.to_be_bytes().to_vec()).unwrap(),
                    mode: Mode::Shared,
                },
                false,
                false,
            )
        })
        .collect();
    let too_large = b"ab"
        .iter()
        .map(|&byte| {
            (
                Claim {
                    scope: Scope::new(1, vec![byte; sto_core::limits::MAX_KEY / 2 + 1]).unwrap(),
                    mode: Mode::Shared,
                },
                false,
                false,
            )
        })
        .collect();
    for malformed in [vec![], duplicate, overlap, whole_table, too_many, too_large] {
        assert_eq!(
            decode(malformed, vec![]).unwrap_err().code,
            ErrorCode::Invalid
        );
    }
}

#[test]
fn each_catalog_exclusion_must_have_its_own_reserved_writer() {
    for (mode, reader, connection) in [
        (Mode::Shared, true, false),
        (Mode::Shared, true, true),
        (Mode::Shared, false, true),
        (Mode::Reserved, false, true),
    ] {
        let mut invalid = writers();
        invalid[0] = (claim(mode), reader, connection);
        assert_eq!(
            decode(invalid, vec![]).unwrap_err().code,
            ErrorCode::Invalid
        );
    }
}

#[test]
fn catalog_redo_cannot_use_an_unclaimed_table_or_gap() {
    for (table, key) in [
        (1, b"gap/a".to_vec()),
        (2, vec![254, 255]),
        (3, b"db/a".to_vec()),
    ] {
        let mut rows = catalog_rows();
        rows[0].table = table;
        rows[0].key = key;
        let record = decode(writers(), rows).unwrap();
        assert_eq!(
            journal::transition(1, true, None, &record)
                .err()
                .unwrap()
                .code,
            ErrorCode::Invalid
        );
    }
}

#[test]
fn saved_prepare_cannot_drop_or_change_any_catalog_protection() {
    let original = decode(writers(), vec![]).unwrap();
    let entry = journal::transition(1, true, None, &original).unwrap().entry;
    let mut missing = writers();
    missing.pop();
    let mut mode = writers();
    mode[0].0.mode = Mode::Reserved;
    let mut reader = writers();
    reader[2].1 = false;
    let mut connection = writers();
    connection[1].2 = false;
    let mut scope = writers();
    scope[0].0.scope = Scope::new(1, b"db".to_vec()).unwrap();
    for changed in [missing, mode, reader, connection, scope] {
        let changed = decode(changed, vec![]).unwrap();
        assert_eq!(
            journal::transition(1, true, Some(&entry), &changed)
                .err()
                .unwrap()
                .code,
            ErrorCode::Conflict
        );
        assert_eq!(
            journal::acknowledge(&changed, &entry).unwrap_err().code,
            ErrorCode::Conflict
        );
    }
    let unscoped = Record::Prepare {
        transaction: transaction(),
        rows: vec![],
        receipt: None,
    };
    assert!(journal::transition(1, true, Some(&entry), &unscoped).is_err());
    assert!(journal::acknowledge(&unscoped, &entry).is_err());
    journal::acknowledge(&original, &entry).unwrap();
}

#[test]
fn one_decision_publishes_all_catalog_rows_exactly_once() {
    for outcome in [Outcome::Commit, Outcome::Abort] {
        let prepare = decode(writers(), catalog_rows()).unwrap();
        let entry = journal::transition(1, true, None, &prepare).unwrap().entry;
        let complete = Record::Complete {
            transaction: transaction(),
            outcome,
        };
        let finished = journal::transition(1, true, Some(&entry), &complete).unwrap();
        assert_eq!(
            finished.rows,
            if outcome == Outcome::Commit {
                catalog_rows()
            } else {
                vec![]
            }
        );
        assert_eq!(
            finished.entry.participant.as_ref().unwrap().writers,
            entry.participant.as_ref().unwrap().writers
        );
        let repeated = journal::transition(1, true, Some(&finished.entry), &complete).unwrap();
        assert!(!repeated.changed);
        assert!(repeated.rows.is_empty());
        journal::acknowledge(&complete, &repeated.entry).unwrap();
        let opposite = Record::Complete {
            transaction: transaction(),
            outcome: if outcome == Outcome::Commit {
                Outcome::Abort
            } else {
                Outcome::Commit
            },
        };
        assert!(journal::transition(1, true, Some(&finished.entry), &opposite).is_err());
    }
}

#[test]
fn checkpoint_collections_preserve_catalog_claims_and_old_readers_reject_them() {
    let record = decode(writers(), catalog_rows()).unwrap();
    let multi = journal::transition(1, true, None, &record).unwrap().entry;
    let single = prepared(Mode::Shared, false);
    let entries = vec![single.clone(), multi.clone(), single];
    let bytes = wire::encode(&entries).unwrap();
    assert_eq!(wire::decode::<Vec<Entry>>(&bytes).unwrap(), entries);
    assert!(wire::decode::<Vec<prior_writer_format::Entry>>(&bytes).is_err());
    let bytes = wire::encode(&multi).unwrap();
    for length in 0..bytes.len() {
        assert!(wire::decode::<Entry>(&bytes[..length]).is_err());
    }
    let checkpoint = BTreeMap::from([(1u64, multi)]);
    assert_eq!(
        wire::decode::<BTreeMap<u64, Entry>>(&wire::encode(&checkpoint).unwrap()).unwrap(),
        checkpoint
    );
}

#[test]
fn human_readable_entries_reject_ambiguous_or_unowned_catalog_metadata() {
    let record = decode(writers(), catalog_rows()).unwrap();
    let entry = journal::transition(1, true, None, &record).unwrap().entry;
    let value = serde_json::to_value(&entry).unwrap();
    assert_eq!(
        serde_json::from_value::<Entry>(value.clone()).unwrap(),
        entry
    );
    let mut mixed = value.clone();
    mixed["participant"]["writer"] = serde_json::to_value(claim(Mode::Shared)).unwrap();
    let mut flag = value.clone();
    flag["participant"]["reader_exclusion"] = serde_json::json!(true);
    let mut missing_rows = value.clone();
    missing_rows["participant"]["rows"] = serde_json::Value::Null;
    let mut receipt = value.clone();
    receipt["participant"]["receipt"] = serde_json::to_value(super::receipt()).unwrap();
    let mut unowned = value.clone();
    unowned["participant"]["rows"][0]["table"] = serde_json::json!(7);
    let mut omitted = value;
    omitted["participant"]["writers"] = serde_json::json!([]);
    for malformed in [mixed, flag, missing_rows, receipt, unowned, omitted] {
        assert!(serde_json::from_value::<Entry>(malformed).is_err());
    }
}

#[test]
fn recovered_catalog_claims_remain_independent_until_physical_completion() {
    let record = decode(writers(), vec![]).unwrap();
    let entry = journal::transition(1, true, None, &record).unwrap().entry;
    let recovered: Entry = wire::decode(&wire::encode(&entry).unwrap()).unwrap();
    let saved = recovered.participant.unwrap().writers.unwrap();
    let origin = Origin {
        transaction: recovered.transaction.id,
        participant_lease: recovered.transaction.member(1).unwrap().lease,
        term: recovered.transaction.commit_time.term().get(),
    };
    let mut registry = Registry::new(1, 99, 8).unwrap();
    let mut ids = vec![];
    for writer in saved.as_slice() {
        ids.push(
            registry
                .restore(origin, writer.claim().scope.clone(), writer.claim().mode)
                .unwrap(),
        );
    }
    registry.finish_recovery().unwrap();
    let mut peer = origin;
    peer.transaction.attempt += 1;
    for writer in saved.as_slice() {
        assert_eq!(
            registry
                .acquire(
                    peer,
                    writer.claim().scope.clone(),
                    Mode::Reserved,
                    1,
                    100,
                    true
                )
                .unwrap(),
            Acquisition::Conflict
        );
    }
    for &id in &ids {
        assert!(!registry.finish(id, origin, false).unwrap());
        assert!(!registry.expire(id, origin, 1000, true).unwrap());
    }
    assert!(registry.finish(ids[0], origin, true).unwrap());
    assert_eq!(registry.len(), 2);
    assert!(matches!(
        registry
            .acquire(
                peer,
                saved.as_slice()[0].claim().scope.clone(),
                Mode::Reserved,
                1000,
                100,
                true
            )
            .unwrap(),
        Acquisition::Granted(_)
    ));
    for writer in &saved.as_slice()[1..] {
        assert_eq!(
            registry
                .acquire(
                    peer,
                    writer.claim().scope.clone(),
                    Mode::Shared,
                    1000,
                    100,
                    true
                )
                .unwrap(),
            Acquisition::Conflict
        );
    }
    for &id in &ids[1..] {
        assert!(registry.finish(id, origin, true).unwrap());
    }
}

#[test]
fn partial_catalog_restore_cannot_reopen_admission() {
    let record = decode(writers(), vec![]).unwrap();
    let entry = journal::transition(1, true, None, &record).unwrap().entry;
    let saved = entry.participant.unwrap().writers.unwrap();
    let origin = Origin {
        transaction: entry.transaction.id,
        participant_lease: entry.transaction.member(1).unwrap().lease,
        term: entry.transaction.commit_time.term().get(),
    };
    let mut registry = Registry::new(1, 99, 2).unwrap();
    for writer in &saved.as_slice()[..2] {
        registry
            .restore(origin, writer.claim().scope.clone(), writer.claim().mode)
            .unwrap();
    }
    let third = saved.as_slice()[2].claim();
    assert_eq!(
        registry
            .restore(origin, third.scope.clone(), third.mode)
            .unwrap_err()
            .code,
        ErrorCode::Capacity
    );
    assert!(registry.finish_recovery().is_err());
    assert!(!registry.is_ready());
    assert_eq!(registry.len(), 2);
    let mut peer = origin;
    peer.transaction.attempt += 1;
    assert_eq!(
        registry
            .acquire(
                peer,
                Scope::new(8, b"unrelated/".to_vec()).unwrap(),
                Mode::Shared,
                1,
                100,
                true
            )
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
}

#[test]
fn prior_single_catalog_records_normalize_without_losing_exclusions() {
    for (tag, mode, readers, connections) in [
        (4u32, Mode::Shared, false, false),
        (4, Mode::Reserved, false, false),
        (5, Mode::Reserved, true, false),
        (6, Mode::Reserved, true, true),
    ] {
        let record: Record =
            wire::decode(&wire::encode(&(tag, transaction(), rows(), claim(mode))).unwrap())
                .unwrap();
        let entry = journal::transition(1, true, None, &record).unwrap().entry;
        let normalized = entry.participant.unwrap().saved_writers().unwrap().unwrap();
        assert_eq!(normalized.as_slice().len(), 1);
        let writer = normalized.get(&claim(mode).scope).unwrap();
        assert_eq!(writer.claim(), &claim(mode));
        assert_eq!(writer.excludes_readers(), readers);
        assert_eq!(writer.excludes_connections(), connections);
    }
}
