// This module shares the writer journal fixtures and old-format decoder.
use super::*;

fn connection_record(empty: bool) -> Record {
    // Fixed appended tag 6. Decode first so this regression also fails against
    // the earlier implementation that cannot preserve connection exclusion.
    wire::decode(
        &wire::encode(&(
            6u32,
            transaction(),
            if empty { vec![] } else { rows() },
            claim(Mode::Reserved),
        ))
        .unwrap(),
    )
    .unwrap()
}
fn connection_entry(empty: bool) -> Entry {
    journal::transition(1, true, None, &connection_record(empty))
        .unwrap()
        .entry
}

#[test]
fn connection_prepare_and_checkpoint_tags_preserve_both_exclusion_domains() {
    for empty in [false, true] {
        let record = connection_record(empty);
        assert_eq!(record.writer(), Some(&claim(Mode::Reserved)));
        assert!(record.excludes_readers());
        let expected_rows = if empty { vec![] } else { rows() };
        assert_eq!(record.prepared_rows(), Some(expected_rows.as_slice()));
        let entry = connection_entry(empty);
        let bytes = wire::encode(&(
            transaction(),
            false,
            None::<Outcome>,
            4u8,
            LegacyParticipant {
                rows: Some(expected_rows),
                outcome: None,
                receipt: None,
            },
            claim(Mode::Reserved),
        ))
        .unwrap();
        assert_eq!(wire::encode(&entry).unwrap(), bytes);
        assert_eq!(wire::decode::<Entry>(&bytes).unwrap(), entry);
        let human = serde_json::to_value(&entry).unwrap();
        assert_eq!(human["participant"]["reader_exclusion"], true);
        assert_eq!(human["participant"]["connection_exclusion"], true);
        assert_eq!(serde_json::from_value::<Entry>(human).unwrap(), entry);
        let entries = vec![
            prepared(Mode::Shared, false),
            exclusive_entry(),
            entry,
            prepared(Mode::Reserved, true),
        ];
        let bytes = wire::encode(&(entries.clone(), 0xff007755u64)).unwrap();
        assert_eq!(
            wire::decode::<(Vec<Entry>, u64)>(&bytes).unwrap(),
            (entries.clone(), 0xff007755)
        );
        let map: BTreeMap<_, _> = entries.into_iter().enumerate().collect();
        assert_eq!(
            wire::decode::<BTreeMap<usize, Entry>>(&wire::encode(&map).unwrap()).unwrap(),
            map
        );
    }
}

#[test]
fn connection_prepare_cannot_be_downgraded_or_added_to_a_saved_transaction() {
    let connection = connection_record(false);
    let reader = exclusive_record();
    let writer = Record::PrepareWriter {
        transaction: transaction(),
        rows: rows(),
        writer: claim(Mode::Reserved),
    };
    let plain = Record::Prepare {
        transaction: transaction(),
        rows: rows(),
        receipt: None,
    };
    for other in [&reader, &writer, &plain] {
        for (first, changed) in [(&connection, other), (other, &connection)] {
            let entry = journal::transition(1, true, None, first).unwrap().entry;
            assert!(journal::transition(1, true, Some(&entry), changed).is_err());
            assert!(journal::acknowledge(changed, &entry).is_err());
            assert!(
                !journal::transition(1, true, Some(&entry), first)
                    .unwrap()
                    .changed
            );
            journal::acknowledge(first, &entry).unwrap();
        }
    }
    let aborted = journal::transition(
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
    assert!(journal::transition(1, true, Some(&aborted), &connection).is_err());
    assert!(journal::acknowledge(&connection, &aborted).is_err());
}

#[test]
fn connection_exclusion_requires_reader_exclusion_and_reserved_writer_in_all_encodings() {
    let bad: Record =
        wire::decode(&wire::encode(&(6u32, transaction(), rows(), claim(Mode::Shared))).unwrap())
            .unwrap();
    assert_eq!(
        journal::transition(1, true, None, &bad).err().unwrap().code,
        ErrorCode::Invalid
    );
    for (rows, receipt, mode) in [
        (Some(rows()), None, Mode::Shared),
        (None, None, Mode::Reserved),
        (Some(rows()), Some(receipt()), Mode::Reserved),
    ] {
        let malformed = wire::encode(&(
            transaction(),
            false,
            None::<Outcome>,
            4u8,
            LegacyParticipant {
                rows,
                outcome: None,
                receipt,
            },
            claim(mode),
        ))
        .unwrap();
        assert!(wire::decode::<Entry>(&malformed).is_err());
    }
    for invalid in 0..5 {
        let mut human = serde_json::to_value(connection_entry(false)).unwrap();
        let p = &mut human["participant"];
        match invalid {
            0 => p["writer"] = serde_json::Value::Null,
            1 => p["writer"] = serde_json::to_value(claim(Mode::Shared)).unwrap(),
            2 => p["rows"] = serde_json::Value::Null,
            3 => p["receipt"] = serde_json::to_value(receipt()).unwrap(),
            _ => p["reader_exclusion"] = false.into(),
        }
        assert!(serde_json::from_value::<Entry>(human).is_err());
    }
}

#[test]
fn completed_connection_exclusion_keeps_ownership_metadata_and_publishes_once() {
    for empty in [false, true] {
        for outcome in [Outcome::Commit, Outcome::Abort] {
            let record = connection_record(empty);
            let completion = Record::Complete {
                transaction: transaction(),
                outcome,
            };
            let done =
                journal::transition(1, true, Some(&connection_entry(empty)), &completion).unwrap();
            assert_eq!(
                done.rows,
                if outcome == Outcome::Commit && !empty {
                    rows()
                } else {
                    vec![]
                }
            );
            let human = serde_json::to_value(&done.entry).unwrap();
            assert_eq!(human["participant"]["reader_exclusion"], true);
            assert_eq!(human["participant"]["connection_exclusion"], true);
            let repeated = journal::transition(1, true, Some(&done.entry), &completion).unwrap();
            assert!(!repeated.changed);
            assert!(repeated.rows.is_empty());
            assert_eq!(
                journal::acknowledge(&record, &done.entry).is_ok(),
                outcome == Outcome::Commit
            );
            let bytes = wire::encode(&done.entry).unwrap();
            assert_eq!(wire::decode::<Entry>(&bytes).unwrap(), done.entry);
        }
    }
}

#[path = "prior_reader_format.rs"]
mod prior_reader_format;

#[test]
fn previous_reader_exclusion_format_rejects_connection_ownership() {
    for record in [
        exclusive_record(),
        Record::PrepareWriter {
            transaction: transaction(),
            rows: rows(),
            writer: claim(Mode::Reserved),
        },
    ] {
        let bytes = wire::encode(&record).unwrap();
        let prior: prior_reader_format::Record = wire::decode(&bytes).unwrap();
        assert_eq!(wire::encode(&prior).unwrap(), bytes);
        let entry = journal::transition(1, true, None, &record).unwrap().entry;
        let bytes = wire::encode(&entry).unwrap();
        let prior: prior_reader_format::Entry = wire::decode(&bytes).unwrap();
        assert_eq!(wire::encode(&prior).unwrap(), bytes);
    }
    assert!(
        wire::decode::<prior_reader_format::Record>(
            &wire::encode(&connection_record(false)).unwrap()
        )
        .is_err()
    );
    assert!(
        wire::decode::<prior_reader_format::Entry>(
            &wire::encode(&connection_entry(false)).unwrap()
        )
        .is_err()
    );
    let entry = connection_entry(false);
    let bytes = wire::encode(&entry).unwrap();
    for cut in 0..bytes.len() {
        assert!(
            wire::decode::<Entry>(&bytes[..cut]).is_err(),
            "accepted truncation at {cut}"
        );
    }
}

#[test]
fn in_memory_invalid_connection_metadata_cannot_encode_transition_or_acknowledge() {
    for invalid in 0..5 {
        let mut entry = connection_entry(false);
        let p = entry.participant.as_mut().unwrap();
        match invalid {
            0 => p.reader_exclusion = false,
            1 => p.writer = None,
            2 => p.writer = Some(claim(Mode::Shared)),
            3 => p.rows = None,
            _ => p.receipt = Some(receipt()),
        }
        assert!(wire::encode(&entry).is_err());
        assert!(serde_json::to_vec(&entry).is_err());
        assert!(journal::acknowledge(&connection_record(false), &entry).is_err());
        assert!(
            journal::transition(
                1,
                true,
                Some(&entry),
                &Record::Complete {
                    transaction: transaction(),
                    outcome: Outcome::Commit
                }
            )
            .is_err()
        );
    }
}
