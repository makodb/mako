use sto_rocksdb::{replication_frames, Command, Database, Error, Position, RequestId};

const REQUEST: RequestId = RequestId {
    client: 24,
    sequence: 3,
};

fn at(index: u64) -> Position {
    Position { term: 2, index }
}

#[test]
fn auxiliary_rows_use_the_larger_budget_only_when_requested() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open(root.path().join("db"), 42, true).unwrap();
    db.apply(at(1), &bytes("documents")).unwrap();
    let table = db.lookup_table("documents").unwrap().unwrap().id;
    let mut worker = db.attach_worker().unwrap();
    let value = vec![7; sto_rocksdb::MAX_COMMAND_BYTES / 2];
    for replicated in [false, true] {
        let mut tx = worker.begin().unwrap();
        tx.insert(table, b"data", &value).unwrap();
        tx.insert(table, b"log", &value).unwrap();
        let mut prepared = tx
            .prepare(RequestId {
                client: 28,
                sequence: 1,
            })
            .unwrap();
        if !replicated {
            assert!(matches!(prepared.certify(), Err(Error::TooLarge)));
            continue;
        }
        prepared.certify_replicated().unwrap();
        let redo = prepared.take_bytes().unwrap();
        assert!(matches!(Command::decode(&redo), Err(Error::TooLarge)));
        prepared.mark_submitted().unwrap();
        prepared.mark_committed().unwrap();
        db.apply_replication_frame(at(2), &redo).unwrap();
        assert_eq!(prepared.complete_applied().unwrap(), at(2));
    }
    assert_eq!(db.count(table).unwrap(), 2);
}

fn bytes(name: &str) -> Vec<u8> {
    Command::create_table(42, REQUEST, name.to_owned())
        .unwrap()
        .encode()
        .unwrap()
}

#[test]
fn every_fragment_is_replayable_and_a_checkpoint_can_finish_an_incomplete_command() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let image = root.path().join("checkpoint");
    let name = "document".repeat(73);
    let command = bytes(&name);
    let frames = replication_frames(command.clone(), 253).unwrap();
    assert!(frames.len() >= 3 && frames.iter().all(|b| b.len() <= 253));
    assert_eq!(
        replication_frames(command.clone(), command.len()).unwrap(),
        vec![command.clone()]
    );
    assert!(matches!(
        replication_frames(command.clone(), 72),
        Err(Error::TooLarge)
    ));
    {
        let db = Database::open(&data, 42, true).unwrap();
        let first = db.apply_replication_frame(at(1), &frames[0]).unwrap();
        assert!(first.outcome.is_none());
        assert_eq!(db.applied().unwrap(), at(1));
        assert!(db.outcome(REQUEST).unwrap().is_none());
        assert!(db.lookup_table(&name).unwrap().is_none());
        db.create_checkpoint(&image, at(1)).unwrap();
    }
    let db = Database::open(&data, 42, true).unwrap();
    let copy = Database::open(root.path().join("copy"), 42, true).unwrap();
    copy.publish_checkpoint(&image, at(1)).unwrap();
    let last = at(frames.len() as u64);
    for node in [db, copy] {
        for (index, bytes) in frames.iter().enumerate() {
            let position = at(index as u64 + 1);
            let result = node.apply_replication_frame(position, bytes).unwrap();
            assert_eq!(result.duplicate, index == 0);
            assert_eq!(result.applied, position);
            let done = position == last;
            assert_eq!(result.outcome.is_some(), done);
            assert_eq!(node.outcome(REQUEST).unwrap().is_some(), done);
            assert_eq!(node.lookup_table(&name).unwrap().is_some(), done);
        }
        for (index, bytes) in frames.iter().enumerate() {
            let position = at(index as u64 + 1);
            let replay = node.apply_replication_frame(position, bytes).unwrap();
            assert!(replay.duplicate);
            assert_eq!(replay.applied, last);
            assert_eq!(replay.outcome.is_some(), position == last);
        }
        let duplicate = node.apply(at(last.index + 1), &command).unwrap();
        assert!(duplicate.duplicate);
        assert_eq!(duplicate.outcome.unwrap().position, last);
    }
}

#[test]
fn interruptions_cannot_join_fragments_or_publish_an_unverified_command() {
    let command = bytes(&"a".repeat(200));
    let frames = replication_frames(command.clone(), 200).unwrap();
    assert_eq!(frames.len(), 2);
    for test in 0..6 {
        let root = tempfile::tempdir().unwrap();
        let db = Database::open(root.path().join("db"), 42, true).unwrap();
        db.apply_replication_frame(at(1), &frames[0]).unwrap();
        let mut tail = frames[1].clone();
        let mut next = at(2);
        match test {
            0 => {
                *tail.last_mut().unwrap() ^= 1;
            }
            1 => {
                next.term = 3;
            }
            2 => {
                tail = replication_frames(bytes(&"b".repeat(200)), 200)
                    .unwrap()
                    .pop()
                    .unwrap();
            }
            3 => {
                db.advance_applied(at(2)).unwrap();
                next = at(3);
            }
            4 => {
                tail.truncate(14);
            }
            _ => {
                tail = frames[0].clone();
                tail[10] ^= 1;
                next = at(1);
            }
        }
        assert!(db.apply_replication_frame(next, &tail).is_err());
        drop(db);
        let db = Database::open(root.path().join("db"), 42, true).unwrap();
        assert!(db.outcome(REQUEST).unwrap().is_none());
        assert!(db.list_tables().unwrap().is_empty());
        let replacement = Position {
            term: 3,
            index: db.applied().unwrap().index + 1,
        };
        db.apply(replacement, &command).unwrap();
        assert_eq!(db.outcome(REQUEST).unwrap().unwrap().position, replacement);
    }
}

#[test]
fn local_replication_frames_cannot_bypass_external_decisions() {
    let root = tempfile::tempdir().unwrap();
    let db = Database::open_distributed(root.path().join("db"), 42, true).unwrap();
    let command = bytes(&"a".repeat(200));
    let frames = replication_frames(command.clone(), 200).unwrap();
    for bytes in [&command, &frames[0]] {
        assert!(matches!(
            db.apply_replication_frame(at(1), bytes),
            Err(Error::InvalidState(_))
        ));
    }
    assert_eq!(db.applied().unwrap(), Position::default());
    assert!(!db.is_fenced());
}
