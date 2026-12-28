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

#[test]
fn timestamp_is_authenticated_across_fragments_and_persisted_across_leaders() {
    use sto_core::clock::distributed::DistributedTerm;
    use sto_rocksdb::{CommandBody, CommitTime, MakoTimestamp, Mutation};
    let root = tempfile::tempdir().unwrap();
    let time = CommitTime::new(
        MakoTimestamp::new(1 << 62, u32::MAX, 9).unwrap(),
        DistributedTerm::new(u32::MAX).unwrap(),
    );
    let key = b"gone".repeat(20);
    let command = |time| {
        Command {
            group: 42,
            request: RequestId {
                client: 25,
                sequence: 4,
            },
            body: CommandBody::Transaction {
                commit_time: time,
                mutations: vec![Mutation {
                    table: 1,
                    key: key.clone(),
                    value: None,
                    generation: 1,
                    was_present: false,
                }],
                count_deltas: Default::default(),
            },
        }
        .encode()
        .unwrap()
    };
    // First payload is 40 bytes, so the time straddles the frames.
    let frames = replication_frames(command(time), 112).unwrap();
    assert!(frames.len() >= 3);
    let altered = CommitTime::new(time.timestamp().with_origin(8).unwrap(), time.term());
    let different = replication_frames(command(altered), 112).unwrap();
    for altered in [false, true] {
        let path = root.path().join(if altered { "bad" } else { "good" });
        let db = Database::open(&path, 42, false).unwrap();
        db.apply(at(1), &bytes("docs")).unwrap();
        db.apply_replication_frame(at(2), &frames[0]).unwrap();
        if altered {
            assert!(db.apply_replication_frame(at(3), &different[1]).is_err());
            assert!(db.is_fenced());
            drop(db);
            let db = Database::open(&path, 42, false).unwrap();
            assert_eq!(db.applied().unwrap(), at(2));
            assert_eq!(db.count(1).unwrap(), 0);
            continue;
        }
        for (index, frame) in frames.iter().enumerate().skip(1) {
            let pos = at(index as u64 + 2);
            db.apply_replication_frame(pos, frame).unwrap();
            assert!(db.apply_replication_frame(pos, frame).unwrap().duplicate);
        }
        drop(db);
        let db = Database::open(&path, 42, false).unwrap();
        let mut worker = db.attach_worker().unwrap();
        let mut tx = worker.begin().unwrap();
        tx.put(1, &key, b"restored").unwrap();
        let mut p = tx
            .prepare(RequestId {
                client: 25,
                sequence: 5,
            })
            .unwrap();
        p.certify_replicated().unwrap();
        let redo = p.take_bytes().unwrap();
        let CommandBody::Transaction {
            commit_time,
            mutations,
            ..
        } = Command::decode(&redo).unwrap().body
        else {
            unreachable!()
        };
        assert!(commit_time.timestamp() > time.timestamp());
        assert!(commit_time.timestamp().physical_us() > time.timestamp().physical_us());
        assert_eq!(mutations[0].generation, 2);
        assert!(!mutations[0].was_present);
        p.mark_submitted().unwrap();
        p.mark_committed().unwrap();
        let new_leader = Position {
            term: 3,
            index: frames.len() as u64 + 2,
        };
        db.apply_replication_frame(new_leader, &redo).unwrap();
        assert_eq!(p.complete_applied().unwrap(), new_leader);
        assert_eq!(db.count(1).unwrap(), 1);
    }
}
